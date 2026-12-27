//! Tag metadata (feature 34): the enriched tag-tree read path with its cache, and the partial
//! upsert / delete writes.
//!
//! The metadata is decorative — nothing in the engine reads it (§2). WebDAV is the one deliberate
//! exception ([`crate::services::vfs`], §8).

use crate::domain::tag::{TagPath, TagSource};
use crate::domain::tag_metadata::{
    LevelName, SharedTagMeta, TagMetadata, TagMetadataPatch, validate_display_name,
    validate_metadata_path,
};
use crate::infra::redis::{Cache, RedisKey, cache_get_json, cache_set_json_ex};
use crate::repository::picture::{PictureDisplay, PictureRepository};
use crate::repository::tag::{TagCounts, TagRepository};
use crate::repository::tag_metadata::TagMetadataRepository;
use archypix_common::error::{AppError, map_sqlx_error};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use uuid::Uuid;

/// The tag tree is *already* eventually consistent — the pipeline is async, so users experience
/// convergence rather than immediacy. A row-level trigger on `tags` would fire per row during bulk
/// pipeline runs; a TTL plus the explicit busts in [`bust_cache`]'s callers is the cheaper trade.
const TREE_TTL_SECS: u64 = 60;

/// One entry of `GET /tags` (§11). The root (`path = ""`) carries only its `meta`; its counts are
/// zero and meaningless.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagListItem {
    pub path: String,
    #[serde(flatten)]
    pub live: TagCounts,
    /// Omitted when the tag has no trashed pictures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed: Option<TagCounts>,
    /// Only with `with_sources=true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<SourceCount>>,
    pub meta: Option<TagMetadata>,
    /// The resolved cover (feature 40 §12); `None` for an ancestor with no direct picture, whose
    /// cover the client takes from its first child.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<TagCover>,
    /// The path is an auto-named people group (feature 40): the client sorts it last.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unnamed: bool,
    /// A view tree's group path: the display name at the group's primary path (feature 40 §10.4),
    /// shown when the path has none of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagCover {
    pub picture_id: Uuid,
    /// `[x, y, w, h]` normalised, raw-pixel frame.
    pub focus: Option<Vec<f32>>,
    pub source: CoverSource,
    /// The picture's display fields, so a cover draws without a picture query (34 §3.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blurhash: Option<String>,
    #[serde(default)]
    pub sensitive: bool,
}

impl TagCover {
    fn new(picture_id: Uuid, focus: Option<Vec<f32>>, source: CoverSource) -> Self {
        Self {
            picture_id,
            focus,
            source,
            width: None,
            height: None,
            orientation: None,
            blurhash: None,
            sensitive: false,
        }
    }
}

/// Where a cover comes from, in resolution order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverSource {
    /// `tag_metadata.cover_picture_id`.
    Explicit,
    /// The group's derived cover (a grouping tree's path).
    Group,
    /// The most recent capture carrying the tag directly.
    Recent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCount {
    pub source: TagSource,
    pub count: i64,
}

// ── Read path ─────────────────────────────────────────────────────────────────

/// The whole browse read path (§4): every path the user has, ancestor-expanded, with live and
/// trashed counts, derived date ranges and the metadata row. Served from `tags:tree:{user_id}`.
///
/// `with_sources` adds the path×source provenance — too heavy for the app-start payload, so it is
/// computed outside the cache and never stored in it.
#[tracing::instrument(skip(db, cache), fields(user_id = %user_id, with_sources))]
pub async fn list_tree(
    db: &PgPool,
    cache: &dyn Cache,
    user_id: Uuid,
    with_sources: bool,
) -> Result<Vec<TagListItem>, AppError> {
    let key = RedisKey::TagTree(user_id);
    let mut items = match cache_get_json::<Vec<TagListItem>>(cache, key).await {
        Ok(Some(hit)) => hit,
        // A cache failure must not fail a browse — fall through to the query.
        Ok(None) | Err(_) => {
            let fresh = build_tree(db, user_id).await?;
            let _ = cache_set_json_ex(cache, key, &fresh, TREE_TTL_SECS).await;
            fresh
        }
    };

    if with_sources {
        let mut by_path: HashMap<String, Vec<SourceCount>> = HashMap::new();
        for (path, source, count) in TagRepository::list_sources_by_user(db, user_id).await? {
            by_path
                .entry(path)
                .or_default()
                .push(SourceCount { source, count });
        }
        for item in &mut items {
            item.sources = Some(by_path.remove(&item.path).unwrap_or_default());
        }
    }
    Ok(items)
}

/// Join the enriched aggregates to the metadata rows, adding the paths that exist only because of
/// metadata (`show_when_empty`, §2) and the root row (§3.3).
async fn build_tree(db: &PgPool, user_id: Uuid) -> Result<Vec<TagListItem>, AppError> {
    let aggregates = TagRepository::list_tags_enriched(db, user_id).await?;
    let mut meta: HashMap<String, TagMetadata> = TagMetadataRepository::list_for_user(db, user_id)
        .await?
        .into_iter()
        .map(|m| (m.tag_path.clone(), m))
        .collect();

    let mut seen: HashSet<String> = aggregates.iter().map(|a| a.path.clone()).collect();
    let mut items: Vec<TagListItem> = aggregates
        .into_iter()
        .map(|a| TagListItem {
            path: a.path.clone(),
            live: a.live,
            trashed: (!a.trashed.is_zero()).then_some(a.trashed),
            sources: None,
            cover: None,
            unnamed: false,
            group_name: None,
            meta: meta.remove(&a.path),
        })
        .collect();

    // A deliberately-created empty tag has no `tags` row at all, so it (and any ancestor that is
    // itself empty) must be synthesized or the node would be unreachable in the tree.
    let empty_paths: Vec<String> = meta
        .values()
        .filter(|m| m.show_when_empty && !m.tag_path.is_empty())
        .map(|m| m.tag_path.clone())
        .collect();
    for path in empty_paths {
        for node in crate::domain::tag::TagPath::from_ltree(path.clone())
            .ancestors()
            .into_iter()
            .map(|a| a.as_ltree().to_string())
            .chain(std::iter::once(path))
        {
            if seen.insert(node.clone()) {
                let meta_row = meta.remove(&node);
                items.push(TagListItem {
                    path: node,
                    live: TagCounts::default(),
                    trashed: None,
                    sources: None,
                    cover: None,
                    unnamed: false,
                    group_name: None,
                    meta: meta_row,
                });
            }
        }
    }

    // The root is always returned so the client never has to invent it (§13.10 — nothing depends
    // on the row existing).
    items.push(TagListItem {
        path: String::new(),
        live: TagCounts::default(),
        trashed: None,
        sources: None,
        cover: None,
        unnamed: false,
        group_name: None,
        meta: meta.remove(""),
    });
    items.sort_by(|a, b| a.path.cmp(&b.path));
    resolve_groups(db, user_id, &mut items).await?;
    Ok(items)
}

/// Cover resolution (feature 40 §12): explicit → the group's derived cover → most recent capture,
/// a non-sensitive candidate before a sensitive one (feature 38); plus a group path's `unnamed`
/// flag and primary-path name.
async fn resolve_groups(
    db: &PgPool,
    user_id: Uuid,
    items: &mut [TagListItem],
) -> Result<(), AppError> {
    let mut conn = db.acquire().await.map_err(map_sqlx_error)?;
    let mut groups = crate::services::grouping::groups_at_paths(&mut conn, user_id).await?;
    let group_ids: Vec<Uuid> = groups.values().filter_map(|g| Some(g.cover.as_ref()?.0)).collect();
    let mut shown = display_by_id(&mut conn, &group_ids).await?;
    // The recent fallback is only needed where neither an explicit nor a safe group cover exists.
    let except: Vec<String> = items
        .iter()
        .filter(|i| {
            i.meta.as_ref().is_some_and(|m| m.cover_picture_id.is_some())
                || groups.get(&i.path).and_then(|g| g.cover.as_ref()).is_some_and(|(id, _)| {
                    shown.get(id).is_some_and(|d| !d.sensitive)
                })
        })
        .map(|i| i.path.clone())
        .collect();
    let mut recent: HashMap<String, Uuid> =
        TagRepository::latest_picture_by_path(&mut *conn, user_id, &except)
            .await?
            .into_iter()
            .collect();
    let names: HashMap<String, String> = items
        .iter()
        .filter_map(|i| Some((i.path.clone(), i.meta.as_ref()?.display_name.clone()?)))
        .collect();

    let mut candidates: Vec<(usize, Vec<TagCover>)> = Vec::new();
    for (idx, item) in items.iter_mut().enumerate().filter(|(_, i)| !i.path.is_empty()) {
        let path = &item.path;
        let at = groups.remove(path);
        item.group_name = at
            .as_ref()
            .and_then(|g| g.primary_path.as_ref())
            .filter(|p| *p != path)
            .and_then(|p| names.get(p).cloned());
        // A display name is a name: only a metadata row says so, not the group data.
        let named = item.group_name.is_some()
            || item.meta.as_ref().is_some_and(|m| m.display_name.is_some());
        item.unnamed = !named && at.as_ref().is_some_and(|g| g.unnamed);

        let explicit = item.meta.as_ref().and_then(|m| {
            Some(TagCover::new(m.cover_picture_id?, m.cover_focus.clone(), CoverSource::Explicit))
        });
        let derived = [
            at.and_then(|g| g.cover)
                .map(|(id, focus)| TagCover::new(id, focus, CoverSource::Group)),
            recent
                .remove(path)
                .map(|id| TagCover::new(id, None, CoverSource::Recent)),
        ];
        // The user's own pick stands, veiled if sensitive.
        let list: Vec<TagCover> = match explicit {
            Some(c) => vec![c],
            None => derived.into_iter().flatten().collect(),
        };
        if !list.is_empty() {
            candidates.push((idx, list));
        }
    }

    let missing: Vec<Uuid> = candidates
        .iter()
        .flat_map(|(_, l)| l.iter().map(|c| c.picture_id))
        .filter(|id| !shown.contains_key(id))
        .collect();
    shown.extend(display_by_id(&mut conn, &missing).await?);
    for (idx, list) in candidates {
        let mut list: Vec<TagCover> = list
            .into_iter()
            .map(|mut c| {
                if let Some(d) = shown.get(&c.picture_id) {
                    c.width = d.width;
                    c.height = d.height;
                    c.orientation = d.orientation;
                    c.blurhash = d.blurhash.clone();
                    c.sensitive = d.sensitive;
                }
                c
            })
            .collect();
        let pick = list.iter().position(|c| !c.sensitive).unwrap_or(0);
        items[idx].cover = Some(list.swap_remove(pick));
    }
    Ok(())
}

async fn display_by_id(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<HashMap<Uuid, PictureDisplay>, AppError> {
    Ok(PictureRepository::display_info(conn, ids)
        .await?
        .into_iter()
        .map(|d| (d.id, d))
        .collect())
}

/// Drop the cached tree. Called at the end of a pipeline run and by every synchronous writer that
/// changes the tag set, a capture date or a metadata row (§4). Best-effort: a cache failure is not
/// worth failing the write over, the TTL covers it.
pub async fn bust_cache(cache: &dyn Cache, user_id: Uuid) {
    let _ = cache.del(RedisKey::TagTree(user_id)).await;
}

// ── Write path ────────────────────────────────────────────────────────────────

/// Apply a coalesced batch of partial upserts (§4.1). Each item is merged onto the stored row (or a
/// fresh default one) and validated as a whole; a merged row that is all-default is **deleted**
/// instead of written, so browsing with default view settings never litters the table (§2).
///
/// Returns the rows that survived the prune, so the caller can echo the resulting state.
#[tracing::instrument(skip(db, cache, patches), fields(user_id = %user_id, count = patches.len()))]
pub async fn upsert(
    db: &PgPool,
    cache: &dyn Cache,
    user_id: Uuid,
    patches: Vec<TagMetadataPatch>,
) -> Result<Vec<TagMetadata>, AppError> {
    if patches.is_empty() {
        return Ok(vec![]);
    }
    let mut normalized = Vec::with_capacity(patches.len());
    for mut p in patches {
        p.tag_path = validate_metadata_path(&p.tag_path).map_err(AppError::BadRequest)?;
        normalized.push(p);
    }
    let mut paths: Vec<String> = normalized.iter().map(|p| p.tag_path.clone()).collect();
    paths.sort();
    paths.dedup();

    let covers: Vec<Uuid> = normalized
        .iter()
        .filter_map(|p| p.cover_picture_id.flatten())
        .collect();
    let owned = PictureRepository::filter_owned_ids(db, user_id, &covers).await?;
    if let Some(bad) = covers.iter().find(|c| !owned.contains(c)) {
        return Err(AppError::BadRequest(format!(
            "cover_picture_id {bad} does not belong to you"
        )));
    }

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    TagMetadataRepository::lock_paths(&mut *tx, user_id, &paths).await?;
    let mut stored: HashMap<String, TagMetadata> =
        TagMetadataRepository::find_many(&mut *tx, user_id, &paths)
            .await?
            .into_iter()
            .map(|m| (m.tag_path.clone(), m))
            .collect();

    // A coalesced flush should not carry the same tag twice, but a client bug must not turn into a
    // duplicate-key upsert: fold repeats onto each other, last value wins per field.
    let mut merged: BTreeMap<String, TagMetadata> = BTreeMap::new();
    // Set as thumbnail with no focus given: focus on the group's face there, if any (40 §12).
    let mut focus_from_face: HashSet<String> = HashSet::new();
    for patch in normalized {
        let path = patch.tag_path.clone();
        if matches!(patch.cover_picture_id, Some(Some(_))) && patch.cover_focus.is_none() {
            focus_from_face.insert(path.clone());
        }
        let base = merged
            .remove(&path)
            .or_else(|| stored.remove(&path))
            .unwrap_or_else(|| TagMetadata::new(path.clone()));
        merged.insert(path, patch.apply(base).map_err(AppError::BadRequest)?);
    }
    for path in focus_from_face {
        let Some(row) = merged.get_mut(&path) else {
            continue;
        };
        if let (Some(picture), None) = (row.cover_picture_id, &row.cover_focus) {
            let tag = TagPath::from_ltree(path.as_str());
            row.cover_focus =
                crate::services::grouping::face_focus(&mut *tx, user_id, &tag, picture).await?;
        }
    }
    let writes = store(&mut tx, user_id, merged.into_values()).await?;
    tx.commit().await.map_err(map_sqlx_error)?;

    bust_cache(cache, user_id).await;
    Ok(writes)
}

/// Write whole rows, deleting the all-default ones; the written ones are returned.
async fn store(
    conn: &mut PgConnection,
    user_id: Uuid,
    rows: impl IntoIterator<Item = TagMetadata>,
) -> Result<Vec<TagMetadata>, AppError> {
    let (writes, pruned): (Vec<_>, Vec<_>) =
        rows.into_iter().partition(|m| !m.is_all_default());
    let prunes: Vec<String> = pruned.into_iter().map(|m| m.tag_path).collect();
    TagMetadataRepository::delete_many(&mut *conn, user_id, &prunes).await?;
    TagMetadataRepository::upsert_many(&mut *conn, user_id, &writes).await?;
    Ok(writes)
}

/// Set (or clear) one path's display name inside the caller's transaction, keeping its other
/// fields; an all-default row is deleted. The caller busts the cache once committed.
pub async fn set_display_name(
    conn: &mut PgConnection,
    user_id: Uuid,
    path: &str,
    name: Option<String>,
) -> Result<(), AppError> {
    let name = name
        .as_deref()
        .map(validate_display_name)
        .transpose()
        .map_err(AppError::BadRequest)?;
    modify(conn, user_id, path, |row| row.display_name = name).await
}

/// Read-modify-write one path's row inside the caller's transaction (locked against a concurrent
/// flush, §4.1); an all-default result is deleted. The caller busts the cache once committed.
pub async fn modify(
    conn: &mut PgConnection,
    user_id: Uuid,
    path: &str,
    f: impl FnOnce(&mut TagMetadata),
) -> Result<(), AppError> {
    TagMetadataRepository::lock_paths(&mut *conn, user_id, &[path.to_string()]).await?;
    let mut row = TagMetadataRepository::find_many(&mut *conn, user_id, &[path.to_string()])
        .await?
        .pop()
        .unwrap_or_else(|| TagMetadata::new(path.to_string()));
    f(&mut row);
    row.forget_unused_name();
    store(conn, user_id, [row]).await?;
    Ok(())
}

/// Name the tags calendars assign (§5.1); `at` as in [`TagMetadata::name_level`]. One read, and no
/// write when nothing changes. The caller busts the cache.
#[tracing::instrument(skip(db, levels), fields(user_id = %user_id, count = levels.len()))]
pub async fn name_levels(
    db: &PgPool,
    user_id: Uuid,
    levels: &BTreeSet<LevelName>,
    at: NaiveDateTime,
) -> Result<(), AppError> {
    let changed = |stored: Vec<TagMetadata>| -> Vec<TagMetadata> {
        let stored: HashMap<String, TagMetadata> =
            stored.into_iter().map(|m| (m.tag_path.clone(), m)).collect();
        let or_new = |path: &str| {
            let row = stored.get(path).cloned();
            row.unwrap_or_else(|| TagMetadata::new(path.to_string()))
        };
        let mut named: BTreeMap<&str, TagMetadata> = BTreeMap::new();
        for level in levels {
            named
                .entry(&level.path)
                .or_insert_with(|| or_new(&level.path))
                .name_level(level, at);
        }
        named
            .into_values()
            .filter(|m| *m != or_new(&m.tag_path))
            .collect()
    };
    let mut paths: Vec<String> = levels.iter().map(|l| l.path.clone()).collect();
    paths.dedup();
    if changed(TagMetadataRepository::find_many(db, user_id, &paths).await?).is_empty() {
        return Ok(());
    }
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    TagMetadataRepository::lock_paths(&mut *tx, user_id, &paths).await?;
    let stored = TagMetadataRepository::find_many(&mut *tx, user_id, &paths).await?;
    store(&mut tx, user_id, changed(stored)).await?;
    tx.commit().await.map_err(map_sqlx_error)
}

/// Move a path's metadata (subtree) to `new`, which no tag owns yet: a row already there is stale
/// and gives way, unlike the rename cascade's merge rule.
pub async fn move_metadata(
    conn: &mut PgConnection,
    user_id: Uuid,
    old: &str,
    new: &str,
) -> Result<(), AppError> {
    if old == new {
        return Ok(());
    }
    TagMetadataRepository::delete_many(&mut *conn, user_id, &[new.to_string()]).await?;
    TagMetadataRepository::rename_subtree(&mut *conn, user_id, old, new).await?;
    Ok(())
}

/// *Reset metadata* (§6): drop the rows, keep the tags.
#[tracing::instrument(skip(db, cache, paths), fields(user_id = %user_id, count = paths.len()))]
pub async fn delete(
    db: &PgPool,
    cache: &dyn Cache,
    user_id: Uuid,
    paths: &[String],
) -> Result<u64, AppError> {
    let paths: Vec<String> = paths
        .iter()
        .map(|p| validate_metadata_path(p).map_err(AppError::BadRequest))
        .collect::<Result<_, _>>()?;
    let deleted = TagMetadataRepository::delete_many(db, user_id, &paths).await?;
    bust_cache(cache, user_id).await;
    Ok(deleted)
}

/// Read an owner's decoration for one tag so it can be announced or rendered on a landing page
/// (§10.1) — [`TagMetadata::shared`] picks the travelling subset.
#[tracing::instrument(skip(db), fields(user_id = %user_id, tag_path))]
pub async fn shared_meta_for(
    db: &PgPool,
    user_id: Uuid,
    tag_path: &str,
) -> Result<Option<SharedTagMeta>, AppError> {
    let meta = TagMetadataRepository::find_many(db, user_id, &[tag_path.to_string()])
        .await?
        .first()
        .map(TagMetadata::shared);
    Ok(meta.filter(|m| !m.is_empty()))
}

/// Seed a recipient's `SharedToMe.<sender>.<subpath>` row from the sender's announced decoration
/// (§10.1). **Seed once, never overwrite**: without this rule a sender tidying their own label
/// would silently clobber a recipient who had renamed it, and a recipient who reset their metadata
/// would get it back.
///
/// The cover travels as the owner's picture id and is resolved through `pictures.remote_picture_id`;
/// if the picture is not (or not yet) in the share it is dropped and the frontend's
/// first-loaded-photo fallback applies.
#[tracing::instrument(skip(db, cache, meta), fields(user_id = %user_id, tag_path))]
pub async fn seed_once(
    db: &PgPool,
    cache: &dyn Cache,
    user_id: Uuid,
    tag_path: &str,
    meta: &SharedTagMeta,
) -> Result<bool, AppError> {
    if meta.is_empty() || tag_path.is_empty() {
        return Ok(false);
    }
    if !TagMetadataRepository::find_many(db, user_id, &[tag_path.to_string()])
        .await?
        .is_empty()
    {
        return Ok(false);
    }
    let cover = match meta.cover_remote_picture_id {
        Some(remote) => PictureRepository::find_ids_by_remote_ids(db, user_id, &[remote.to_string()])
            .await?
            .into_iter()
            .next(),
        None => None,
    };
    let row = TagMetadata {
        display_name: meta.display_name.clone(),
        description: meta.description.clone(),
        color: meta.color.clone(),
        cover_focus: meta.cover_focus.clone().filter(|_| cover.is_some()),
        cover_picture_id: cover,
        ..TagMetadata::new(tag_path.to_string())
    };
    if row.is_all_default() {
        return Ok(false);
    }
    TagMetadataRepository::upsert_many(db, user_id, &[row]).await?;
    bust_cache(cache, user_id).await;
    Ok(true)
}
