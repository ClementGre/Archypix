//! Corrections through tags (feature 40 §10): removability, removals recorded as rejections, and
//! group renames / merges riding the tag-rename cascade.

use super::{Tree, trees};
use crate::domain::grouping::concepts::ConceptData;
use crate::domain::grouping::{GroupNode, GroupingConfig, Groups, Removability};
use crate::domain::tag::{TagPath, TagSource};
use crate::repository::grouping::{GroupPatch, GroupingRepository};
use crate::repository::tag::TagRepository;
use archypix_common::error::AppError;
use sqlx::{Executor, PgConnection, Postgres};
use uuid::Uuid;

/// Removable rows for a user (§10.3). A WebDAV transition also adding under a tree's root
/// (`adding`) may remove that tree's `unmatched` bucket.
pub fn removability(trees: &[Tree], adding: &[String]) -> Removability {
    let mut r = Removability::default();
    for t in trees.iter().filter(|t| t.config.is_primary()) {
        r.primary_services.push(t.service.id);
        let root = t.config.root_path();
        let adds_under = adding
            .iter()
            .any(|a| root.is_ancestor_or_self(&TagPath::from_ltree(a.as_str())));
        if let Some(bucket) = t.config.unmatched_path().filter(|_| !adds_under) {
            r.locked_paths.push(bucket.as_ltree().to_string());
        }
    }
    r
}

pub async fn removability_for<'e, E>(ex: E, user_id: Uuid) -> Result<Removability, AppError>
where
    E: Executor<'e, Database = Postgres>,
{
    Ok(removability(&trees(ex, user_id).await?, &[]))
}

async fn groups_of<'e, E>(ex: E, model_id: Uuid) -> Result<Groups, AppError>
where
    E: Executor<'e, Database = Postgres>,
{
    let rows = GroupingRepository::list_groups(ex, model_id).await?;
    Ok(Groups::new(rows.iter().map(GroupNode::from).collect()))
}

/// Record the removal of `paths` from `picture_ids` under primary trees (§10.3), in the caller's
/// transaction and before its `batch_remove`: a rejection for every group projected or asserted at
/// or under a path, and the matching grouping rows deleted at once. The `unmatched` bucket and
/// read-only trees are left alone (their rows are locked).
pub async fn reject_under(
    conn: &mut PgConnection,
    user_id: Uuid,
    picture_ids: &[Uuid],
    paths: &[String],
) -> Result<(), AppError> {
    if picture_ids.is_empty() || paths.is_empty() {
        return Ok(());
    }
    let targets: Vec<TagPath> = paths.iter().map(TagPath::from_ltree).collect();
    let primaries: Vec<Tree> = trees(&mut *conn, user_id)
        .await?
        .into_iter()
        .filter(|t| t.config.is_primary())
        .filter(|t| targets.iter().any(|p| p.overlaps(&t.config.root_path())))
        .collect();
    if primaries.is_empty() {
        return Ok(());
    }
    let tags = TagRepository::list_for_pictures(&mut *conn, picture_ids).await?;
    for tree in primaries {
        let cfg = &tree.config;
        let groups = groups_of(&mut *conn, cfg.model_id).await?;
        let bucket = cfg.unmatched_path();
        let applying: Vec<&TagPath> = targets
            .iter()
            .filter(|t| t.overlaps(&cfg.root_path()))
            .filter(|t| !bucket.as_ref().is_some_and(|b| b.is_ancestor_or_self(t)))
            .collect();
        let mut pairs = Vec::new();
        for tag in &tags {
            let own = tag.source == TagSource::Manual
                || (tag.source == TagSource::Grouping && tag.source_id == Some(tree.service.id));
            let path = TagPath::from_ltree(tag.tag_path.as_str());
            if !own {
                continue;
            }
            for t in applying.iter().filter(|t| t.is_ancestor_or_self(&path)) {
                pairs.extend(
                    rejected_groups(cfg, &groups, &path, t)
                        .into_iter()
                        .map(|g| (tag.picture_id, g)),
                );
            }
        }
        pairs.sort();
        pairs.dedup();
        GroupingRepository::insert_rejections(&mut *conn, cfg.model_id, &pairs).await?;
        let removed: Vec<String> = applying.iter().map(|t| t.as_ltree().to_string()).collect();
        let keep: Vec<String> = bucket.iter().map(|b| b.as_ltree().to_string()).collect();
        TagRepository::remove_service_tags_under(
            &mut *conn,
            tree.service.id,
            picture_ids,
            &removed,
            &keep,
        )
        .await?;
    }
    Ok(())
}

/// The groups a row at `path` stands for whose tree path lies at or under the removed `t`. A path
/// strictly below its group is a free subtag: removing it rejects nothing (§10.3, invariant 5).
fn rejected_groups(
    cfg: &GroupingConfig,
    groups: &Groups,
    path: &TagPath,
    t: &TagPath,
) -> Vec<Uuid> {
    let Some(g) = cfg.resolve(groups, path).and_then(|r| r.group) else {
        return Vec::new();
    };
    groups
        .chain(g)
        .into_iter()
        .filter_map(|n| {
            let p = cfg.group_path(groups, n.id)?;
            // A stale manual path (the group moved since) still names its group.
            let stale = n.id == g && !p.is_ancestor_or_self(path);
            (t.is_ancestor_or_self(&p) || stale).then_some(n.id)
        })
        .collect()
}

/// The group whose tree path is exactly `path`.
fn exact(cfg: &GroupingConfig, groups: &Groups, path: &TagPath) -> Option<Uuid> {
    if *path == cfg.root_path() {
        return None;
    }
    let g = cfg.resolve(groups, path)?.group?;
    (cfg.group_path(groups, g)? == *path).then_some(g)
}

/// The parent group a path's parent names in the tree (`Some(None)`: the top level).
fn parent_of(cfg: &GroupingConfig, groups: &Groups, path: &TagPath) -> Option<Option<Uuid>> {
    let parent = path.ancestors().pop()?;
    if parent == cfg.root_path() {
        return Some(cfg.select.subtree);
    }
    exact(cfg, groups, &parent).map(Some)
}

/// Check a tag rename against the grouping trees (§10.3 hardcoding inventory): `409` when it
/// renames under a read-only root, leaves a primary root, renames the `unmatched` bucket, or moves
/// a group under a path that is not a group.
pub async fn validate_rename<'e, E>(
    ex: E,
    user_id: Uuid,
    old: &TagPath,
    new: &TagPath,
) -> Result<(), AppError>
where
    E: Executor<'e, Database = Postgres> + Copy,
{
    let conflict = |m: &str| Err(AppError::Conflict(m.to_string()));
    for tree in trees(ex, user_id).await? {
        let cfg = &tree.config;
        let root = cfg.root_path();
        if !root.is_ancestor_of(old) {
            continue;
        }
        if !cfg.is_primary() {
            return conflict("a read-only grouping tree cannot be renamed into");
        }
        if !root.is_ancestor_of(new) {
            return conflict("a group cannot leave its grouping root");
        }
        if cfg
            .unmatched_path()
            .is_some_and(|b| b.is_ancestor_or_self(old))
        {
            return conflict("the unmatched bucket is not a group");
        }
        let groups = groups_of(ex, cfg.model_id).await?;
        if exact(cfg, &groups, old).is_some() && parent_of(cfg, &groups, new).is_none() {
            return conflict("a group can only move under another group or the root");
        }
    }
    Ok(())
}

/// The group side of a tag rename (§10.4), in the cascade's transaction: a free target label is a
/// slug rename (or a move), an existing sibling is a merge. Root renames ride the config rename.
/// Returns the models touched.
pub async fn rename(
    conn: &mut PgConnection,
    user_id: Uuid,
    old: &TagPath,
    new: &TagPath,
) -> Result<Vec<Uuid>, AppError> {
    let mut touched = Vec::new();
    for tree in trees(&mut *conn, user_id).await? {
        let cfg = &tree.config;
        if !cfg.is_primary() || !cfg.root_path().is_ancestor_of(old) {
            continue;
        }
        let groups = groups_of(&mut *conn, cfg.model_id).await?;
        let (Some(g), Some(parent)) = (exact(cfg, &groups, old), parent_of(cfg, &groups, new))
        else {
            continue;
        };
        let label = new.as_ltree().rsplit('.').next().unwrap_or_default();
        match groups.child(parent, label).filter(|t| t.id != g) {
            Some(target) => merge(&mut *conn, cfg.model_id, g, target.id).await?,
            None => {
                let patch = GroupPatch {
                    slug: Some(label),
                    parent_id: Some(parent),
                    ..Default::default()
                };
                GroupingRepository::update_group(&mut *conn, cfg.model_id, g, &patch).await?;
            }
        }
        touched.push(cfg.model_id);
    }
    Ok(touched)
}

/// Merge `from` into `into` (§10.4): decisions and cache move, children follow (merging into
/// same-named children), prompts are united, and `from` keeps a `merged_into` tombstone.
pub async fn merge(
    conn: &mut PgConnection,
    model_id: Uuid,
    from: Uuid,
    into: Uuid,
) -> Result<(), AppError> {
    let rows = GroupingRepository::list_groups(&mut *conn, model_id).await?;
    let groups = Groups::new(rows.iter().map(GroupNode::from).collect());
    GroupingRepository::move_group_rows(&mut *conn, model_id, from, into).await?;
    for child in groups.children(Some(from)).cloned().collect::<Vec<_>>() {
        match groups.child(Some(into), &child.slug) {
            Some(twin) => Box::pin(merge(&mut *conn, model_id, child.id, twin.id)).await?,
            None => {
                let patch = GroupPatch {
                    parent_id: Some(Some(into)),
                    ..Default::default()
                };
                GroupingRepository::update_group(&mut *conn, model_id, child.id, &patch).await?;
            }
        }
    }
    let data = |id: Uuid| {
        rows.iter()
            .find(|g| g.id == id)
            .map(ConceptData::from_group)
            .unwrap_or_default()
    };
    let mut target = data(into);
    for p in data(from).prompts {
        if !target.prompts.contains(&p) {
            target.prompts.push(p);
        }
    }
    let target = serde_json::to_value(target).expect("concept data serializes");
    let patch = GroupPatch {
        data: Some(&target),
        ..Default::default()
    };
    GroupingRepository::update_group(&mut *conn, model_id, into, &patch).await?;
    // The tombstone frees its slug, so the label can name a group again.
    let freed = format!("{from}");
    let tomb = GroupPatch {
        slug: Some(&freed),
        merged_into: Some(into),
        ..Default::default()
    };
    GroupingRepository::update_group(&mut *conn, model_id, from, &tomb).await?;
    Ok(())
}
