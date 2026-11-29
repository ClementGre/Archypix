//! Model and group management (feature 40 §7, §10.4, §15): the endpoints' service layer.

use super::corrections::{merge, validate_rename};
use super::{Tree, primary_tree, scope_overlaps, trees};
use crate::domain::grouping::concepts::ConceptData;
use crate::domain::grouping::{
    GroupNode, GroupingKind, GroupingModel, Groups, ModelGroup, parse_slug,
};
use crate::domain::routine::TagRenameInput;
use crate::domain::tag::TagPath;
use crate::repository::grouping::{GroupPatch, GroupingRepository, ModelPatch};
use crate::repository::pipeline::PipelineRepository;
use crate::repository::tag::TagRepository;
use crate::repository::tag_metadata::TagMetadataRepository;
use crate::repository::tagging::TaggingServiceRepository;
use archypix_common::error::{AppError, map_sqlx_error};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

fn parse_tags(paths: &[String]) -> Result<Vec<String>, AppError> {
    paths
        .iter()
        .map(|p| {
            TagPath::parse(p, true)
                .map(|t| t.as_ltree().to_string())
                .map_err(AppError::BadRequest)
        })
        .collect()
}

fn settings_object(v: Option<Value>) -> Result<Value, AppError> {
    match v.unwrap_or_else(|| serde_json::json!({})) {
        o @ Value::Object(_) => Ok(o),
        _ => Err(AppError::BadRequest("settings must be an object".into())),
    }
}

async fn owned_model(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
) -> Result<GroupingModel, AppError> {
    GroupingRepository::get_model(db, model_id)
        .await?
        .filter(|m| m.user_id == user_id)
        .ok_or(AppError::NotFound)
}

fn model_trees(trees: Vec<Tree>, model_id: Uuid) -> Vec<Tree> {
    trees
        .into_iter()
        .filter(|t| t.config.model_id == model_id)
        .collect()
}

#[derive(Debug, Deserialize)]
pub struct NewModel {
    pub kind: GroupingKind,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub excludes: Vec<String>,
    #[serde(default)]
    pub settings: Option<Value>,
}

pub async fn create_model(
    db: &PgPool,
    user_id: Uuid,
    m: NewModel,
) -> Result<GroupingModel, AppError> {
    if m.kind != GroupingKind::Concepts {
        return Err(AppError::BadRequest(
            "only concepts models can be created yet".into(),
        ));
    }
    GroupingRepository::create_model(
        db,
        user_id,
        m.kind,
        m.name.trim(),
        &parse_tags(&m.requires)?,
        &parse_tags(&m.excludes)?,
        &settings_object(m.settings)?,
    )
    .await
}

#[derive(Debug, Default, Deserialize)]
pub struct ModelEdit {
    pub name: Option<String>,
    pub requires: Option<Vec<String>>,
    pub excludes: Option<Vec<String>>,
    pub settings: Option<Value>,
}

/// Rename / rescope / reconfigure a model. A scope change re-derives its trees.
pub async fn update_model(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    e: ModelEdit,
) -> Result<GroupingModel, AppError> {
    let mut model = owned_model(db, user_id, model_id).await?;
    let requires = e.requires.as_deref().map(parse_tags).transpose()?;
    let excludes = e.excludes.as_deref().map(parse_tags).transpose()?;
    let settings = e.settings.map(|s| settings_object(Some(s))).transpose()?;
    let rescoped = requires.is_some() || excludes.is_some();
    model.requires = requires.clone().unwrap_or(model.requires);
    model.excludes = excludes.clone().unwrap_or(model.excludes);
    let trees = model_trees(trees(db, user_id).await?, model_id);
    if trees
        .iter()
        .any(|t| scope_overlaps(&model, &t.config.root_path()))
    {
        return Err(AppError::BadRequest(
            "the model's scope gates may not reference its own trees".into(),
        ));
    }
    let patch = ModelPatch {
        name: e.name.as_deref().map(str::trim),
        requires: requires.as_deref(),
        excludes: excludes.as_deref(),
        settings: settings.as_ref(),
    };
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let model = GroupingRepository::update_model(&mut *tx, user_id, model_id, &patch)
        .await?
        .ok_or(AppError::NotFound)?;
    if rescoped || settings.is_some() {
        for t in &trees {
            TaggingServiceRepository::touch_invalidated(&mut *tx, t.service.id).await?;
        }
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(model)
}

/// Delete a model and its trees, promoting or removing their tags (§7).
pub async fn delete_model(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    promote_tags: bool,
) -> Result<(), AppError> {
    owned_model(db, user_id, model_id).await?;
    let trees = model_trees(trees(db, user_id).await?, model_id);
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    for t in &trees {
        crate::services::tagging::retire_tags(&mut *tx, t.service.id, promote_tags).await?;
        TaggingServiceRepository::delete(&mut *tx, user_id, t.service.id).await?;
    }
    GroupingRepository::delete_model(&mut *tx, user_id, model_id).await?;
    tx.commit().await.map_err(map_sqlx_error)
}

// ── Groups ─────────────────────────────────────────────────────────────────────

/// A group as the board shows it.
#[derive(Debug, Serialize)]
pub struct GroupView {
    #[serde(flatten)]
    pub group: ModelGroup,
    /// Its path in the primary tree, when there is one.
    pub path: Option<String>,
    /// From `tag_metadata` at `path` (feature 34).
    pub display_name: Option<String>,
}

pub async fn list_groups(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
) -> Result<Vec<GroupView>, AppError> {
    owned_model(db, user_id, model_id).await?;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let groups = Groups::new(rows.iter().map(GroupNode::from).collect());
    let trees = trees(db, user_id).await?;
    let primary = primary_tree(&trees, model_id);
    let paths: Vec<Option<String>> = rows
        .iter()
        .map(|g| {
            let cfg = &primary.as_ref()?.config;
            Some(cfg.group_path(&groups, g.id)?.as_ltree().to_string())
        })
        .collect();
    let known: Vec<String> = paths.iter().flatten().cloned().collect();
    let meta = TagMetadataRepository::find_many(db, user_id, &known).await?;
    Ok(rows
        .into_iter()
        .zip(paths)
        .map(|(mut group, path)| {
            group.data = ConceptData::from_group(&group).public();
            let display_name = path.as_ref().and_then(|p| {
                meta.iter()
                    .find(|m| &m.tag_path == p)
                    .and_then(|m| m.display_name.clone())
            });
            GroupView {
                group,
                path,
                display_name,
            }
        })
        .collect())
}

async fn owned_group(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    group_id: Uuid,
) -> Result<(GroupingModel, Vec<ModelGroup>, Groups), AppError> {
    let model = owned_model(db, user_id, model_id).await?;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let groups = Groups::new(rows.iter().map(GroupNode::from).collect());
    groups.get(group_id).ok_or(AppError::NotFound)?;
    Ok((model, rows, groups))
}

#[derive(Debug, Deserialize)]
pub struct NewGroup {
    pub slug: String,
    #[serde(default)]
    pub parent_id: Option<Uuid>,
    #[serde(flatten)]
    pub data: ConceptData,
}

/// Create a concept (§15). A taken sibling slug is a `409`; a tree's `unmatched` label a `400`.
pub async fn create_group(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    g: NewGroup,
) -> Result<ModelGroup, AppError> {
    owned_model(db, user_id, model_id).await?;
    let slug = parse_slug(&g.slug).map_err(AppError::BadRequest)?;
    if let Some(parent) = g.parent_id {
        owned_group(db, user_id, model_id, parent).await?;
    }
    let bucket = trees(db, user_id).await?.iter().any(|t| {
        t.config.model_id == model_id
            && t.config.select.subtree == g.parent_id
            && t.config.unmatched.as_deref() == Some(slug.as_str())
    });
    if bucket {
        return Err(AppError::BadRequest(format!(
            "{slug} is a tree's unmatched bucket"
        )));
    }
    let data = ConceptData {
        probe: None,
        ..g.data
    }
    .validate()
    .map_err(AppError::BadRequest)?;
    let data = serde_json::to_value(data).expect("concept data serializes");
    GroupingRepository::create_group(db, model_id, &slug, g.parent_id, &data).await
}

#[derive(Debug, Default, Deserialize)]
pub struct GroupEdit {
    pub slug: Option<String>,
    pub hidden: Option<bool>,
    pub prompts: Option<Vec<String>>,
    /// `null` resets to the default.
    #[serde(
        default,
        deserialize_with = "crate::domain::tag_metadata::present_field"
    )]
    pub threshold: Option<Option<f32>>,
    pub exclusive: Option<bool>,
}

/// What an edit leaves to the caller: a rename for the tag-rename cascade (a primary tree exists).
#[derive(Debug, Default)]
pub struct GroupEdited {
    pub rename: Option<TagRenameInput>,
}

/// Edit a group. Under a primary tree a slug change is a tag rename (the cascade renames the group
/// with its manual tags); otherwise the slug changes directly.
pub async fn update_group(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    group_id: Uuid,
    e: GroupEdit,
) -> Result<GroupEdited, AppError> {
    let (_, rows, groups) = owned_group(db, user_id, model_id, group_id).await?;
    let row = rows.iter().find(|g| g.id == group_id).expect("checked");
    let mut data = ConceptData::from_group(row);
    if let Some(p) = e.prompts {
        data.prompts = p;
    }
    if let Some(t) = e.threshold {
        data.threshold = t;
    }
    if let Some(x) = e.exclusive {
        data.exclusive = x;
    }
    let data = data.validate().map_err(AppError::BadRequest)?;
    let data = serde_json::to_value(data).expect("concept data serializes");
    let slug = e
        .slug
        .as_deref()
        .map(parse_slug)
        .transpose()
        .map_err(AppError::BadRequest)?
        .filter(|s| *s != row.slug);

    let mut out = GroupEdited::default();
    let trees = trees(db, user_id).await?;
    let primary = primary_tree(&trees, model_id);
    let mut direct_slug = slug.as_deref();
    if let (Some(slug), Some(tree)) = (slug.as_deref(), &primary) {
        if let Some(old) = tree.config.group_path(&groups, group_id) {
            let new = old
                .ancestors()
                .pop()
                .unwrap_or_else(|| tree.config.root_path())
                .join([slug]);
            if groups.child(row.parent_id, slug).is_some() {
                return Err(AppError::Conflict(
                    "a sibling already has this slug — merge instead".into(),
                ));
            }
            validate_rename(db, user_id, &old, &new).await?;
            out.rename = Some(TagRenameInput {
                user_id,
                old_tag: old.as_ltree().to_string(),
                new_tag: new.as_ltree().to_string(),
            });
            direct_slug = None;
        }
    }
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let patch = GroupPatch {
        slug: direct_slug,
        hidden: e.hidden,
        data: Some(&data),
        ..Default::default()
    };
    GroupingRepository::update_group(&mut *tx, model_id, group_id, &patch).await?;
    if e.hidden.is_some_and(|h| h != row.hidden) || direct_slug.is_some() {
        let members = GroupingRepository::member_pictures(&mut *tx, model_id, &[group_id]).await?;
        PipelineRepository::invalidate(&mut *tx, &members).await?;
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(out)
}

/// Merge `group_id` into `into` (§10.4). Under a primary tree this is the tag rename of its path
/// onto the target's; otherwise the groups merge directly.
pub async fn merge_group(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    group_id: Uuid,
    into: Uuid,
) -> Result<GroupEdited, AppError> {
    let (_, _, groups) = owned_group(db, user_id, model_id, group_id).await?;
    groups.get(into).ok_or(AppError::NotFound)?;
    if group_id == into || groups.is_under_or_self(into, group_id) {
        return Err(AppError::BadRequest(
            "cannot merge a group into itself or its subtree".into(),
        ));
    }
    let trees = trees(db, user_id).await?;
    let primary = primary_tree(&trees, model_id);
    let paths = primary.as_ref().and_then(|t| {
        Some((
            t.config.group_path(&groups, group_id)?,
            t.config.group_path(&groups, into)?,
        ))
    });
    if let Some((old, new)) = paths.filter(|(old, new)| !new.is_ancestor_of(old)) {
        validate_rename(db, user_id, &old, &new).await?;
        return Ok(GroupEdited {
            rename: Some(TagRenameInput {
                user_id,
                old_tag: old.as_ltree().to_string(),
                new_tag: new.as_ltree().to_string(),
            }),
        });
    }
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let members = GroupingRepository::member_pictures(&mut *tx, model_id, &[group_id]).await?;
    merge(&mut tx, model_id, group_id, into).await?;
    PipelineRepository::invalidate(&mut *tx, &members).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(GroupEdited::default())
}

/// Board delete (§10.4): the group's manual tags under the primary go too (else they would re-seed
/// it); its rejections, cache and subtree cascade.
pub async fn delete_group(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    group_id: Uuid,
) -> Result<(), AppError> {
    let (_, _, groups) = owned_group(db, user_id, model_id, group_id).await?;
    let trees = trees(db, user_id).await?;
    let path = primary_tree(&trees, model_id).and_then(|t| t.config.group_path(&groups, group_id));
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let subtree: Vec<Uuid> = groups
        .iter()
        .filter(|n| groups.is_under_or_self(n.id, group_id))
        .map(|n| n.id)
        .collect();
    let members = GroupingRepository::member_pictures(&mut *tx, model_id, &subtree).await?;
    if let Some(path) = path {
        TagRepository::remove_manual_under_everywhere(
            &mut *tx,
            user_id,
            &[path.as_ltree().to_string()],
        )
        .await?;
    }
    GroupingRepository::delete_group(&mut *tx, model_id, group_id).await?;
    PipelineRepository::invalidate(&mut *tx, &members).await?;
    tx.commit().await.map_err(map_sqlx_error)
}
