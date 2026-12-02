//! Corrections through tags (feature 40 §10): removability, removals recorded as rejections, and
//! group renames / merges riding the tag-rename cascade.

use super::{Tree, model_groups, scope_overlaps, trees};
use crate::domain::grouping::concepts::ConceptData;
use crate::domain::grouping::people::{AfterRemoval, PeopleSettings};
use crate::domain::grouping::timeline::{Kind, SeriesRemoval, TimelineData, TimelineSettings};
use crate::domain::grouping::{GroupingConfig, GroupingKind, Groups, Removability};
use crate::domain::tag::{TagPath, TagSource};
use crate::repository::grouping::{GroupPatch, GroupingRepository, ModelPatch};
use crate::repository::tag::TagRepository;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_ml::MODEL_SET;
use serde_json::json;
use sqlx::{Executor, PgConnection, PgPool, Postgres};
use uuid::Uuid;

/// Removable rows for a user (§10.3). A WebDAV transition also adding under a tree's root
/// (`adding`) may remove that tree's `unmatched` bucket.
pub fn removability(trees: &[Tree], adding: &[String]) -> Removability {
    let mut r = Removability::default();
    for t in trees.iter().filter(|t| t.is_primary()) {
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

/// Record removals under primary trees as rejections, drop the removed people's pins (holding
/// their faces under `after_removal: hold`) and the grouping rows at once (§10.3); call in the
/// caller's transaction, before its `batch_remove`. Locked rows are left alone.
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
        .filter(Tree::is_primary)
        .filter(|t| targets.iter().any(|p| p.overlaps(&t.config.root_path())))
        .collect();
    if primaries.is_empty() {
        return Ok(());
    }
    let tags = TagRepository::list_for_pictures(&mut *conn, picture_ids).await?;
    for tree in primaries {
        let cfg = &tree.config;
        let (model, rows, groups) = model_groups(&mut *conn, cfg.model_id).await?;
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
        if model.kind == GroupingKind::Timeline {
            let series: Vec<Uuid> = applying
                .iter()
                .filter_map(|t| exact(cfg, &groups, t))
                .filter(|g| {
                    groups
                        .get(*g)
                        .and_then(|n| n.timeline.as_ref())
                        .is_some_and(|t| t.kind == Kind::Series)
                })
                .collect();
            if !series.is_empty() {
                remove_series_level(&mut *conn, &model, &rows, &series, &mut pairs).await?;
            }
        }
        GroupingRepository::insert_rejections(&mut *conn, cfg.model_id, &pairs).await?;
        if model.kind == GroupingKind::People && !pairs.is_empty() {
            let hold = PeopleSettings::read(&model.settings).after_removal == AfterRemoval::Hold;
            GroupingRepository::unpin_removed(&mut *conn, model.id, MODEL_SET, &pairs, hold)
                .await?;
        }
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

/// T3 (§7.3): a series-level removal under `series_removal: event | series` detaches the
/// pictures' events or splits the series instead of rejecting them (`picture`: rejections).
async fn remove_series_level(
    conn: &mut PgConnection,
    model: &crate::domain::grouping::GroupingModel,
    rows: &[crate::domain::grouping::ModelGroup],
    series: &[Uuid],
    pairs: &mut Vec<(Uuid, Uuid)>,
) -> Result<(), AppError> {
    let mut settings = TimelineSettings::read(&model.settings);
    let in_series = |g: &Uuid| {
        series.contains(g)
            || rows
                .iter()
                .any(|r| r.id == *g && r.parent_id.is_some_and(|p| series.contains(&p)))
    };
    match settings.series_removal {
        SeriesRemoval::Picture => return Ok(()),
        SeriesRemoval::Event => {
            for r in rows
                .iter()
                .filter(|r| !series.contains(&r.id) && in_series(&r.id))
            {
                if pairs.iter().any(|(_, g)| *g == r.id) {
                    let yes = json!(true);
                    GroupingRepository::set_group_data_key(
                        &mut *conn,
                        model.id,
                        r.id,
                        "detached",
                        Some(&yes),
                    )
                    .await?;
                }
            }
        }
        SeriesRemoval::Series => {
            let places = rows
                .iter()
                .filter(|r| series.contains(&r.id))
                .filter_map(|r| TimelineData::read(&r.data)?.place.map(|p| p.point()));
            settings.no_series.extend(places);
            let v = serde_json::to_value(settings).expect("settings serialize");
            let patch = ModelPatch {
                settings: Some(&v),
                ..Default::default()
            };
            GroupingRepository::update_model(&mut *conn, model.user_id, model.id, &patch).await?;
        }
    }
    pairs.retain(|(_, g)| !in_series(g));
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

/// The parent group a path's parent names in the tree (`Some(None)`: the top level, also below a
/// layout level).
fn parent_of(cfg: &GroupingConfig, groups: &Groups, path: &TagPath) -> Option<Option<Uuid>> {
    let parent = path.ancestors().pop()?;
    if parent == cfg.root_path() || cfg.is_level_path(groups, &parent) {
        return Some(cfg.select.subtree);
    }
    exact(cfg, groups, &parent).map(Some)
}

/// Check a tag rename against the grouping trees (§10.3 inventory, §10.4); `409` on a violation.
pub async fn validate_rename(
    db: &PgPool,
    user_id: Uuid,
    old: &TagPath,
    new: &TagPath,
) -> Result<(), AppError> {
    let conflict = |m: &str| Err(AppError::Conflict(m.to_string()));
    let mut conn = db.acquire().await.map_err(map_sqlx_error)?;
    let trees = trees(&mut *conn, user_id).await?;
    // A renamed root may not land on another root (inv. 6) nor on its model's scope.
    let models = GroupingRepository::list_models(&mut *conn, user_id).await?;
    for tree in trees
        .iter()
        .filter(|t| old.is_ancestor_or_self(&t.config.root_path()))
    {
        let Some(moved) = tree.config.root_path().rename_under(old, new) else {
            continue;
        };
        let clash = trees
            .iter()
            .filter(|o| !old.is_ancestor_or_self(&o.config.root_path()))
            .any(|o| o.config.root_path().overlaps(&moved));
        let scope = models
            .iter()
            .find(|m| m.id == tree.config.model_id)
            .is_some_and(|m| {
                let mut m = m.clone();
                for arm in m.requires.iter_mut().chain(m.excludes.iter_mut()) {
                    if let Some(r) = TagPath::from_ltree(arm.as_str()).rename_under(old, new) {
                        *arm = r.as_ltree().to_string();
                    }
                }
                scope_overlaps(&m, &moved)
            });
        if clash || scope {
            return conflict("the renamed grouping root would overlap another root or its scope");
        }
    }
    for tree in &trees {
        let cfg = &tree.config;
        let root = cfg.root_path();
        if !root.is_ancestor_of(old) {
            continue;
        }
        if !tree.is_primary() {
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
        let (_, _, groups) = model_groups(&mut conn, cfg.model_id).await?;
        if cfg.is_level_path(&groups, old) {
            return conflict("a derived level is renamed through its display name");
        }
        if exact(cfg, &groups, old).is_some() && parent_of(cfg, &groups, new).is_none() {
            return conflict("a group can only move under another group or the root");
        }
    }
    Ok(())
}

/// The group side of a tag rename (§10.4) in the cascade's transaction: rename, move or merge.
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
        if !tree.is_primary() || !cfg.root_path().is_ancestor_of(old) {
            continue;
        }
        let (model, _, groups) = model_groups(&mut *conn, cfg.model_id).await?;
        let (Some(g), Some(parent)) = (exact(cfg, &groups, old), parent_of(cfg, &groups, new))
        else {
            continue;
        };
        let label = new.as_ltree().rsplit('.').next().unwrap_or_default();
        // Timeline slugs are unique model-wide and series membership is the routine's.
        let (parent, target) = match model.kind {
            GroupingKind::Timeline => (
                groups.get(g).and_then(|n| n.parent_id),
                groups.by_slug(label),
            ),
            _ => (parent, groups.child(parent, label)),
        };
        match target.filter(|t| t.id != g) {
            Some(target) => merge(&mut *conn, model.kind, cfg.model_id, g, target.id).await?,
            None => {
                let renamed = groups.get(g).is_some_and(|n| n.slug != label);
                let patch = GroupPatch {
                    slug: Some(label),
                    parent_id: Some(parent),
                    ..Default::default()
                };
                GroupingRepository::update_group(&mut *conn, cfg.model_id, g, &patch).await?;
                if renamed {
                    // A chosen name: no longer `Person_N`.
                    GroupingRepository::set_group_data_key(
                        &mut *conn,
                        cfg.model_id,
                        g,
                        "unnamed",
                        None,
                    )
                    .await?;
                }
                // `People.Family.Alice` → `People.Others.Alice` moves Alice to another category.
                if let Some(level) = new
                    .ancestors()
                    .pop()
                    .filter(|p| cfg.is_level_path(&groups, p))
                {
                    let label = level.as_ltree().rsplit('.').next().unwrap_or_default();
                    let cat = groups.stored_category(label).map(|c| json!(c));
                    GroupingRepository::set_group_data_key(
                        &mut *conn,
                        cfg.model_id,
                        g,
                        "category",
                        cat.as_ref(),
                    )
                    .await?;
                }
            }
        }
        touched.push(cfg.model_id);
    }
    Ok(touched)
}

/// Merge `from` into `into` (§10.4): decisions (rejections, pins) and cache move, children follow
/// (merging into same-named children), concept prompts are united (person prototypes are rebuilt
/// by the routine), and `from` keeps a `merged_into` tombstone.
pub async fn merge(
    conn: &mut PgConnection,
    kind: GroupingKind,
    model_id: Uuid,
    from: Uuid,
    into: Uuid,
) -> Result<(), AppError> {
    let rows = GroupingRepository::list_groups(&mut *conn, model_id).await?;
    let groups = Groups::new(
        rows.iter()
            .map(crate::domain::grouping::GroupNode::from)
            .collect(),
    );
    GroupingRepository::move_group_rows(&mut *conn, model_id, from, into).await?;
    for child in groups.children(Some(from)).cloned().collect::<Vec<_>>() {
        match groups.child(Some(into), &child.slug) {
            Some(twin) => Box::pin(merge(&mut *conn, kind, model_id, child.id, twin.id)).await?,
            None => {
                let patch = GroupPatch {
                    parent_id: Some(Some(into)),
                    ..Default::default()
                };
                GroupingRepository::update_group(&mut *conn, model_id, child.id, &patch).await?;
            }
        }
    }
    if kind == GroupingKind::Concepts {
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
    }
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
