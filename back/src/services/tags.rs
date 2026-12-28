use crate::domain::tag::{TagPath, TagSource};
use crate::domain::tagging::ServiceType;
use crate::infra::redis::Cache;
use archypix_common::routine::RoutineHandle;
use crate::repository::grouping::{GroupingRepository, ModelPatch};
use crate::repository::hierarchy::HierarchyRepository;
use crate::repository::picture::{PictureRepository, ResolvedSelection};
use crate::repository::pipeline::PipelineRepository;
use crate::repository::share::OutgoingShareRepository;
use crate::repository::tag::TagRepository;
use crate::repository::tag_metadata::TagMetadataRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::services::aggregate::DryRun;
use crate::services::grouping;
use archypix_common::error::{AppError, map_sqlx_error};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use std::collections::{BTreeMap, HashSet};
use uuid::Uuid;

/// Result of a batch tag edit: either the dry-run breakdown or the applied count.
pub enum TagBatchOutcome {
    DryRun(DryRun),
    Applied { affected: i64, changes: TagChanges },
}

/// One tag and the pictures that gained or lost it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagPictures {
    pub tag: String,
    pub picture_ids: Vec<Uuid>,
}

/// The rows a tag edit added and removed: what undoing it takes (feature 47 §5).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TagChanges {
    #[serde(default)]
    pub added: Vec<TagPictures>,
    #[serde(default)]
    pub removed: Vec<TagPictures>,
}

type TagRow = (String, Uuid);

/// The pictures' manual rows, and their smart group rows at or under `removing`.
async fn editable_rows(
    conn: &mut PgConnection,
    ids: &[Uuid],
    removing: &[String],
) -> Result<(HashSet<TagRow>, HashSet<TagRow>), AppError> {
    let removing: Vec<TagPath> = removing.iter().map(TagPath::from_ltree).collect();
    let (mut manual, mut grouping) = (HashSet::new(), HashSet::new());
    for tag in TagRepository::list_for_pictures(conn, ids).await? {
        match tag.source {
            TagSource::Manual => {
                manual.insert((tag.tag_path, tag.picture_id));
            }
            TagSource::Grouping => {
                let path = TagPath::from_ltree(tag.tag_path.as_str());
                if removing.iter().any(|r| r.is_ancestor_or_self(&path)) {
                    grouping.insert((tag.tag_path, tag.picture_id));
                }
            }
            _ => {}
        }
    }
    Ok((manual, grouping))
}

fn by_tag(rows: impl IntoIterator<Item = TagRow>) -> Vec<TagPictures> {
    let mut map: BTreeMap<String, Vec<Uuid>> = BTreeMap::new();
    for (tag, id) in rows {
        map.entry(tag).or_default().push(id);
    }
    map.into_iter()
        .map(|(tag, picture_ids)| TagPictures { tag, picture_ids })
        .collect()
}

/// Run `edit` in the transaction and report the rows it changed on `ids`.
async fn tracking_changes<F>(
    conn: &mut PgConnection,
    ids: &[Uuid],
    removing: &[String],
    edit: F,
) -> Result<TagChanges, AppError>
where
    F: AsyncFnOnce(&mut PgConnection) -> Result<(), AppError>,
{
    let (manual, grouping) = editable_rows(&mut *conn, ids, removing).await?;
    edit(&mut *conn).await?;
    let (manual_after, grouping_after) = editable_rows(&mut *conn, ids, removing).await?;
    let mut removed: HashSet<TagRow> = manual.difference(&manual_after).cloned().collect();
    removed.extend(grouping.difference(&grouping_after).cloned());
    Ok(TagChanges {
        added: by_tag(manual_after.difference(&manual).cloned()),
        removed: by_tag(removed),
    })
}

/// Add/remove tags across a [`ResolvedSelection`] (feature 14 §6.4). Removal affects `manual` rows
/// and primary grouping rows, recorded as rejections (feature 40 §10.3). With `dry_run` the call
/// computes the §6.1 breakdown without mutating; otherwise it resolves the set inside the
/// transaction, applies remove-then-add atomically, invalidates the pipeline, and wakes it.
#[tracing::instrument(skip(db, cache, waker, sel, add_tags, remove_tags), fields(user_id = %user_id, dry_run))]
pub async fn batch_edit_tags(
    db: &PgPool,
    cache: &dyn Cache,
    waker: &RoutineHandle<Uuid>,
    user_id: Uuid,
    sel: &ResolvedSelection,
    add_tags: &[String],
    remove_tags: &[String],
    dry_run: bool,
) -> Result<TagBatchOutcome, AppError> {
    if add_tags.is_empty() && remove_tags.is_empty() {
        return Err(AppError::BadRequest(
            "at least one of add_tags or remove_tags must be non-empty".to_string(),
        ));
    }
    // A selection that names neither a query nor an explicit picture can never match anything; reject
    // it like the legacy empty-`picture_ids` guard. (A query that *resolves* to zero rows is still a
    // valid no-op — its `filter` is `Some`, so `is_empty()` is false.)
    if sel.is_empty() {
        return Err(AppError::BadRequest(
            "selection is empty: provide a query or at least one picture".to_string(),
        ));
    }

    if dry_run {
        let affected = PictureRepository::count_selection(db, user_id, sel).await?;
        let removed = if remove_tags.is_empty() {
            None
        } else {
            let removable = grouping::corrections::removability_for(db, user_id).await?;
            Some(
                TagRepository::count_selection_with_removable_under(
                    db,
                    user_id,
                    sel,
                    remove_tags,
                    &removable,
                )
                .await?,
            )
        };
        let added = if add_tags.is_empty() {
            None
        } else {
            Some(TagRepository::count_selection_gaining(db, user_id, sel, add_tags).await?)
        };
        return Ok(TagBatchOutcome::DryRun(DryRun {
            affected,
            added,
            removed,
            ..Default::default()
        }));
    }

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let ids = PictureRepository::resolve_selection_ids(&mut *tx, user_id, sel).await?;
    if ids.is_empty() {
        tx.commit().await.map_err(map_sqlx_error)?;
        return Ok(TagBatchOutcome::Applied {
            affected: 0,
            changes: TagChanges::default(),
        });
    }
    let changes = tracking_changes(&mut tx, &ids, remove_tags, async |conn| {
        // batch_remove/batch_assign re-dirty the affected pictures intrinsically
        grouping::corrections::reject_under(&mut *conn, user_id, &ids, remove_tags).await?;
        TagRepository::batch_remove(&mut *conn, user_id, &ids, remove_tags).await?;
        TagRepository::batch_assign(&mut *conn, user_id, &ids, add_tags).await?;
        Ok(())
    })
    .await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    crate::services::tag_metadata::bust_cache(cache, user_id).await;
    waker.trigger(user_id);
    Ok(TagBatchOutcome::Applied {
        affected: ids.len() as i64,
        changes,
    })
}

/// Apply exactly `wanted` as manual rows and return what it changed (feature 47 §5): the undo of an
/// earlier edit, or its redo. Removing a tag leaves its subtags and records no rejection.
#[tracing::instrument(skip(db, cache, waker, wanted), fields(user_id = %user_id))]
pub async fn apply_changes(
    db: &PgPool,
    cache: &dyn Cache,
    waker: &RoutineHandle<Uuid>,
    user_id: Uuid,
    wanted: &TagChanges,
) -> Result<TagChanges, AppError> {
    let asked = wanted.added.iter().chain(&wanted.removed);
    let ids: HashSet<Uuid> = asked.flat_map(|t| t.picture_ids.iter().copied()).collect();
    let sel = ResolvedSelection::explicit(ids.into_iter().collect());
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let ids = PictureRepository::resolve_selection_ids(&mut *tx, user_id, &sel).await?;
    let changes = tracking_changes(&mut tx, &ids, &[], async |conn| {
        for t in &wanted.removed {
            TagRepository::remove_manual_exact(&mut *conn, user_id, &t.picture_ids, &t.tag).await?;
        }
        for t in &wanted.added {
            let tag = std::slice::from_ref(&t.tag);
            TagRepository::batch_assign(&mut *conn, user_id, &t.picture_ids, tag).await?;
        }
        Ok(())
    })
    .await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    crate::services::tag_metadata::bust_cache(cache, user_id).await;
    waker.trigger(user_id);
    Ok(changes)
}

/// What a tag-rename cascade touched. `needs_pipeline_wake` gates the pipeline trigger.
#[derive(Debug, Default, Clone)]
pub struct RenameOutcome {
    pub tags_renamed: u64,
    pub services_changed: usize,
    pub shares_renamed: u64,
    pub hierarchies_changed: usize,
    pub pictures_invalidated: u64,
    /// Grouping models whose groups or scope changed: wake them once committed.
    pub models: Vec<Uuid>,
}

impl RenameOutcome {
    /// Wake the pipeline when anything the pipeline acts on changed: dirty pictures (re-tag +
    /// re-announce), a changed service (re-derive), or a renamed share (re-announce).
    pub fn needs_pipeline_wake(&self) -> bool {
        self.pictures_invalidated > 0 || self.services_changed > 0 || self.shares_renamed > 0
    }
}

/// Rename a tag subtree across everything a user owns (edge case §7, "Tag rename cascade").
///
/// A real search-and-replace: manual tags, outgoing-share tags, tagging-service gates + config
/// (including SharedTagMapping), and hierarchy configs all have their `old` prefix swapped for
/// `new`. Changed services are invalidated; every picture carrying a tag under `old`/`new` is marked
/// dirty so the pipeline re-derives service tags and re-announces shares under the renamed tag. The
/// share tracking table is left untouched — re-announcement rides the picture `updated_at` bump, so
/// any pending announce/unannounce delta survives. Runs in one transaction.
#[tracing::instrument(skip(db, cache), fields(user_id = %user_id, old = %old, new = %new))]
pub async fn cascade_rename(
    db: &PgPool,
    cache: &dyn Cache,
    user_id: Uuid,
    old: &TagPath,
    new: &TagPath,
) -> Result<RenameOutcome, AppError> {
    let old_ltree = old.as_ltree();
    let new_ltree = new.as_ltree();
    if old == new {
        return Ok(RenameOutcome::default());
    }
    // A rename into the subtree being renamed (or vice-versa) would fold a path onto itself — reject.
    if old.is_ancestor_of(new) || new.is_ancestor_of(old) {
        return Err(AppError::BadRequest(
            "cannot rename a tag into its own ancestor or descendant".to_string(),
        ));
    }

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let mut outcome = RenameOutcome::default();

    // ── Grouping models: a group path renamed or merged, scope gates (feature 40 §10.4) ──
    outcome.models = grouping::corrections::rename(&mut tx, user_id, old, new).await?;
    for m in GroupingRepository::list_models(&mut *tx, user_id).await? {
        let (requires, req_changed) = rename_paths(&m.requires, old, new);
        let (excludes, exc_changed) = rename_paths(&m.excludes, old, new);
        if req_changed || exc_changed {
            let patch = ModelPatch {
                requires: Some(&requires),
                excludes: Some(&excludes),
                ..Default::default()
            };
            GroupingRepository::update_model(&mut *tx, user_id, m.id, &patch).await?;
            outcome.models.push(m.id);
        }
    }

    // ── Manual picture tags ────────────────────────────────────────────────────
    outcome.tags_renamed =
        TagRepository::rename_manual_subtree(&mut *tx, user_id, old_ltree, new_ltree).await?;

    // ── Tag metadata (feature 34 §12): the same prefix swap, root row excluded ──
    TagMetadataRepository::rename_subtree(&mut *tx, user_id, old_ltree, new_ltree).await?;

    // ── Outgoing shares ────────────────────────────────────────────────────────
    outcome.shares_renamed =
        OutgoingShareRepository::rename_tag_subtree(&mut *tx, user_id, old_ltree, new_ltree)
            .await?;

    // ── Public shares (feature 27 §14): rewrite the anchored coverage tag too ───
    crate::repository::public_share::PublicShareRepository::rename_tag_subtree(
        &mut *tx, user_id, old_ltree, new_ltree,
    )
    .await?;

    // ── Tagging services: gates (requires/excludes) + type-specific config ──────
    for svc in TaggingServiceRepository::list_by_owner(&mut *tx, user_id).await? {
        let (requires, req_changed) = rename_paths(&svc.requires, old, new);
        let (excludes, exc_changed) = rename_paths(&svc.excludes, old, new);
        let cfg_changed = rename_service_config(svc.service_type, &svc.config, old, new);
        if !req_changed && !exc_changed && cfg_changed.is_none() {
            continue;
        }
        let config = cfg_changed.unwrap_or(svc.config);
        TaggingServiceRepository::replace_gating_and_config(
            &mut *tx, svc.id, &requires, &excludes, &config,
        )
        .await?;
        outcome.services_changed += 1;
    }

    // ── Hierarchy configs (read-time WebDAV views; no pipeline work) ────────────
    for h in HierarchyRepository::list_by_owner(&mut *tx, user_id).await? {
        let mut config = h.config.clone();
        if rename_hierarchy_config(&mut config, old, new) {
            HierarchyRepository::update(&mut *tx, user_id, h.id, None, None, Some(&config)).await?;
            outcome.hierarchies_changed += 1;
        }
    }

    // ── Re-derive + re-announce: dirty every picture under the old or new subtree ─
    // `old` catches not-yet-renamed service-derived tags; `new` catches the renamed manual tags.
    // Marking dirty bumps `updated_at` (trigger), which re-announces covered shared pictures.
    outcome.pictures_invalidated = PipelineRepository::invalidate_under_tags(
        &mut *tx,
        user_id,
        &[old_ltree.to_string(), new_ltree.to_string()],
    )
    .await?;

    tx.commit().await.map_err(map_sqlx_error)?;
    // Busting here rather than at the endpoint: the cascade is async, so a trigger-time bust would
    // repopulate from pre-rename state and hold it for the TTL (§4).
    crate::services::tag_metadata::bust_cache(cache, user_id).await;
    Ok(outcome)
}

/// Rename each ltree path in `paths` that sits under `old`; returns the new list and whether any
/// element changed. Order is preserved.
fn rename_paths(paths: &[String], old: &TagPath, new: &TagPath) -> (Vec<String>, bool) {
    let mut changed = false;
    let out = paths
        .iter()
        .map(
            |p| match TagPath::from_ltree(p.clone()).rename_under(old, new) {
                Some(renamed) => {
                    changed = true;
                    renamed.as_ltree().to_string()
                }
                None => p.clone(),
            },
        )
        .collect();
    (out, changed)
}

/// Rename the tag references inside a service's type-specific config. Returns the rewritten config
/// only when something changed. Rule → `rules[].assign_tag`; SharedTagMapping → `assign_tags[]`;
/// Segmentation → `root_tag`; Grouping → `root`.
fn rename_service_config(
    service_type: ServiceType,
    config: &Value,
    old: &TagPath,
    new: &TagPath,
) -> Option<Value> {
    let mut cfg = config.clone();
    let changed = match service_type {
        ServiceType::Rule => {
            let mut any = false;
            if let Some(rules) = cfg.get_mut("rules").and_then(Value::as_array_mut) {
                for rule in rules {
                    if let Some(t) = rule.get_mut("assign_tag") {
                        any |= rename_json_str(t, old, new);
                    }
                }
            }
            any
        }
        ServiceType::SharedTagMapping => {
            let mut any = false;
            if let Some(tags) = cfg.get_mut("assign_tags").and_then(Value::as_array_mut) {
                for t in tags {
                    any |= rename_json_str(t, old, new);
                }
            }
            any
        }
        ServiceType::Segmentation => cfg
            .get_mut("root_tag")
            .map(|t| rename_json_str(t, old, new))
            .unwrap_or(false),
        ServiceType::Grouping => cfg
            .get_mut("root")
            .map(|t| rename_json_str(t, old, new))
            .unwrap_or(false),
    };
    changed.then_some(cfg)
}

/// Rename every tag reference in a hierarchy config (feature 05/18). Walks the node tree and
/// rewrites the tag-bearing fields — `tagRoot`, `collapsed`/`exclude`/`include` lists, and the
/// `path` of each `on_add`/`on_remove` [`TagOp`]. Returns whether anything changed.
fn rename_hierarchy_config(config: &mut Value, old: &TagPath, new: &TagPath) -> bool {
    match config {
        Value::Object(map) => {
            let mut changed = false;
            if let Some(t) = map.get_mut("tagRoot") {
                changed |= rename_json_str(t, old, new);
            }
            for key in ["collapsed", "exclude", "include"] {
                if let Some(arr) = map.get_mut(key).and_then(Value::as_array_mut) {
                    for elem in arr {
                        changed |= rename_json_str(elem, old, new);
                    }
                }
            }
            // A `TagOp` is `{ op, path }`; only rename `path` when the sibling `op` marks it as one.
            if map.contains_key("op") {
                if let Some(t) = map.get_mut("path") {
                    changed |= rename_json_str(t, old, new);
                }
            }
            for child in map.values_mut() {
                changed |= rename_hierarchy_config(child, old, new);
            }
            changed
        }
        Value::Array(arr) => {
            let mut changed = false;
            for elem in arr {
                changed |= rename_hierarchy_config(elem, old, new);
            }
            changed
        }
        _ => false,
    }
}

/// Rename a JSON string value in place if it holds a tag path under `old`. Returns whether it changed.
fn rename_json_str(value: &mut Value, old: &TagPath, new: &TagPath) -> bool {
    let Some(s) = value.as_str() else {
        return false;
    };
    match TagPath::from_ltree(s.to_string()).rename_under(old, new) {
        Some(renamed) => {
            *value = Value::String(renamed.as_ltree().to_string());
            true
        }
        None => false,
    }
}

