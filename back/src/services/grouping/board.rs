//! Model and group management (feature 40 §7, §10.4, §15): the endpoints' service layer.

use super::corrections::{merge, validate_rename};
use super::{Tree, primary_tree, scope_overlaps, trees};
use crate::domain::geo::distance_m;
use crate::domain::grouping::concepts::ConceptData;
use crate::domain::grouping::people::{
    ModelState, PeopleSettings, PersonData, Suggestion, parse_identity,
};
use crate::domain::grouping::timeline::{Kind, TimelineData, TimelineSettings};
use crate::domain::grouping::{
    GroupingKind, GroupingModel, Groups, ModelGroup, name_label, parse_slug,
};
use crate::domain::routine::TagRenameInput;
use crate::domain::tag::TagPath;
use crate::repository::grouping::{GroupPatch, GroupingRepository, ModelPatch};
use crate::repository::pipeline::PipelineRepository;
use crate::repository::tag::TagRepository;
use crate::repository::tag_metadata::TagMetadataRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::services::tag_metadata::{move_metadata, set_display_name};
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

/// A model's settings, validated per kind (people: [`PeopleSettings`], normalised).
fn settings_object(kind: GroupingKind, v: Option<Value>) -> Result<Value, AppError> {
    match (kind, v.unwrap_or_else(|| serde_json::json!({}))) {
        (GroupingKind::People, v) => {
            let s = PeopleSettings::parse(&v).map_err(AppError::BadRequest)?;
            Ok(serde_json::to_value(s).expect("settings serialize"))
        }
        (GroupingKind::Timeline, v) => {
            let s = TimelineSettings::parse(&v).map_err(AppError::BadRequest)?;
            Ok(serde_json::to_value(s).expect("settings serialize"))
        }
        (_, o @ Value::Object(_)) => Ok(o),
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
    if m.kind == GroupingKind::People {
        return Err(AppError::BadRequest(
            "the people model is GET /grouping-models/people".into(),
        ));
    }
    GroupingRepository::create_model(
        db,
        user_id,
        m.kind,
        m.name.trim(),
        &parse_tags(&m.requires)?,
        &parse_tags(&m.excludes)?,
        &settings_object(m.kind, m.settings)?,
    )
    .await
}

/// The user's people model, created on first use (§7) with the default settings.
pub async fn people_model(db: &PgPool, user_id: Uuid) -> Result<GroupingModel, AppError> {
    let existing = GroupingRepository::list_models(db, user_id).await?;
    if let Some(m) = existing
        .into_iter()
        .find(|m| m.kind == GroupingKind::People)
    {
        return Ok(m);
    }
    let settings = settings_object(GroupingKind::People, None)?;
    match GroupingRepository::create_model(
        db,
        user_id,
        GroupingKind::People,
        "People",
        &[],
        &[],
        &settings,
    )
    .await
    {
        // A concurrent first use won the unique index.
        Err(AppError::Conflict(_)) => GroupingRepository::list_models(db, user_id)
            .await?
            .into_iter()
            .find(|m| m.kind == GroupingKind::People)
            .ok_or(AppError::NotFound),
        r => r,
    }
}

/// The user's people model, if any.
pub async fn find_people_model(
    db: &PgPool,
    user_id: Uuid,
) -> Result<Option<GroupingModel>, AppError> {
    find_model(db, user_id, GroupingKind::People).await
}

/// The user's first model of `kind`, if any.
pub async fn find_model(
    db: &PgPool,
    user_id: Uuid,
    kind: GroupingKind,
) -> Result<Option<GroupingModel>, AppError> {
    Ok(GroupingRepository::list_models(db, user_id)
        .await?
        .into_iter()
        .find(|m| m.kind == kind))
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
    let settings = e
        .settings
        .map(|s| settings_object(model.kind, Some(s)))
        .transpose()?;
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
    let updated = GroupingRepository::update_model(&mut *tx, user_id, model_id, &patch)
        .await?
        .ok_or(AppError::NotFound)?;
    if rescoped || settings.is_some() {
        for t in &trees {
            TaggingServiceRepository::touch_invalidated(&mut *tx, t.service.id).await?;
            // A new category level takes the people view defaults (§19).
            let before = super::people_view_paths(&model, &t.config);
            let after = super::people_view_paths(&updated, &t.config);
            super::seed_view_defaults(&mut tx, user_id, &before, &after).await?;
        }
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(updated)
}

/// Delete a model and its trees, promoting or removing their tags (§7).
pub async fn delete_model(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    promote_tags: bool,
) -> Result<(), AppError> {
    owned_model(db, user_id, model_id).await?;
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    delete_model_in(&mut tx, user_id, model_id, promote_tags).await?;
    tx.commit().await.map_err(map_sqlx_error)
}

/// [`delete_model`] in the caller's transaction (the model is the user's).
pub async fn delete_model_in(
    conn: &mut sqlx::PgConnection,
    user_id: Uuid,
    model_id: Uuid,
    promote_tags: bool,
) -> Result<(), AppError> {
    let trees = model_trees(trees(&mut *conn, user_id).await?, model_id);
    for t in &trees {
        crate::services::tagging::retire_tags(&mut *conn, t.service.id, promote_tags).await?;
        TaggingServiceRepository::delete(&mut *conn, user_id, t.service.id).await?;
    }
    GroupingRepository::delete_model(&mut *conn, user_id, model_id).await?;
    Ok(())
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
    let model = owned_model(db, user_id, model_id).await?;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let names = group_names(db, &model, &rows).await?;
    Ok(rows
        .into_iter()
        .zip(names)
        .map(|(mut group, (path, display_name))| {
            group.data = public_data(model.kind, &group);
            GroupView {
                group,
                path,
                display_name,
            }
        })
        .collect())
}

/// A board suggestion with the key that dismisses it.
#[derive(Debug, Serialize)]
pub struct SuggestionView {
    pub key: String,
    #[serde(flatten)]
    pub suggestion: Suggestion,
}

/// The model's open suggestions (§7.1, §14) on people still live (and, for a hint conflict, still
/// unnamed): the routine's list trails board edits.
pub async fn suggestions(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
) -> Result<Vec<SuggestionView>, AppError> {
    let model = owned_model(db, user_id, model_id).await?;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let unnamed = |id: Uuid| {
        rows.iter()
            .find(|g| g.id == id)
            .map(|g| PersonData::from_group(g).unnamed)
    };
    let state = ModelState::read(&model.state);
    Ok(state
        .open_suggestions()
        .filter(|s| match s {
            Suggestion::Merge { a, b, .. } => unnamed(*a).is_some() && unnamed(*b).is_some(),
            Suggestion::HintConflict { group, .. } => unnamed(*group) == Some(true),
        })
        .map(|s| SuggestionView {
            key: s.key(),
            suggestion: s.clone(),
        })
        .collect())
}

/// Dismiss an open suggestion for good.
pub async fn dismiss_suggestion(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    key: &str,
) -> Result<(), AppError> {
    let model = owned_model(db, user_id, model_id).await?;
    let state = ModelState::read(&model.state);
    if !state.open_suggestions().any(|s| s.key() == key) {
        return Err(AppError::NotFound);
    }
    GroupingRepository::add_model_state_item(db, model_id, "dismissed", key).await
}

/// Each of `rows`' path in the model's primary tree and display name there (feature 34).
pub async fn group_names(
    db: &PgPool,
    model: &GroupingModel,
    rows: &[ModelGroup],
) -> Result<Vec<(Option<String>, Option<String>)>, AppError> {
    let groups = Groups::from_rows(model, rows);
    let trees = trees(db, model.user_id).await?;
    let primary = primary_tree(&trees, model.id);
    let paths: Vec<Option<String>> = rows
        .iter()
        .map(|g| {
            let cfg = &primary.as_ref()?.config;
            Some(cfg.group_path(&groups, g.id)?.as_ltree().to_string())
        })
        .collect();
    let known: Vec<String> = paths.iter().flatten().cloned().collect();
    let meta = TagMetadataRepository::find_many(db, model.user_id, &known).await?;
    Ok(paths
        .into_iter()
        .map(|path| {
            let name = path.as_ref().and_then(|p| {
                meta.iter()
                    .find(|m| &m.tag_path == p)
                    .and_then(|m| m.display_name.clone())
            });
            (path, name)
        })
        .collect())
}

/// A group's `data` as the board shows it (no vectors).
pub fn public_data(kind: GroupingKind, g: &ModelGroup) -> Value {
    match kind {
        GroupingKind::People => PersonData::from_group(g).public(),
        GroupingKind::Concepts => ConceptData::from_group(g).public(),
        GroupingKind::Timeline => g.data.clone(),
    }
}

async fn owned_group(
    db: &PgPool,
    user_id: Uuid,
    model_id: Uuid,
    group_id: Uuid,
) -> Result<(GroupingModel, Vec<ModelGroup>, Groups), AppError> {
    let model = owned_model(db, user_id, model_id).await?;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let groups = Groups::from_rows(&model, &rows);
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
    if owned_model(db, user_id, model_id).await?.kind != GroupingKind::Concepts {
        return Err(AppError::BadRequest(
            "only concepts are created here (people come from tags and faces)".into(),
        ));
    }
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
    /// A free name: the label is derived from it (de-duplicated) and the name kept as the display
    /// name at the primary path (§10.4). Exclusive with `slug`.
    pub name: Option<String>,
    pub hidden: Option<bool>,
    pub prompts: Option<Vec<String>>,
    /// `null` resets to the default.
    #[serde(
        default,
        deserialize_with = "crate::domain::tag_metadata::present_field"
    )]
    pub threshold: Option<Option<f32>>,
    pub exclusive: Option<bool>,
    /// People: `null` puts the person in the default category.
    #[serde(
        default,
        deserialize_with = "crate::domain::tag_metadata::present_field"
    )]
    pub category: Option<Option<String>>,
    /// People: an `@user:domain`, `null` to unlink.
    #[serde(
        default,
        deserialize_with = "crate::domain::tag_metadata::present_field"
    )]
    pub identity: Option<Option<String>>,
    pub share_name: Option<bool>,
    /// Timeline: a place-level correction (§7.3).
    pub correction: Option<PlaceCorrection>,
}

/// The board's timeline corrections: they key on the group's place, so they outlive the group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceCorrection {
    /// An event or series place is a zone.
    Zone,
    /// A zone's place is not one.
    NotZone,
    /// A series' place forms no series.
    SplitSeries,
    /// An event leaves its series.
    Detach,
    /// A detached event may join a series again.
    Reattach,
}

/// Whether `label` cannot name a new group under `parent`: a sibling (timeline: any group), a
/// derived level or a tree's `unmatched` bucket has it.
pub(super) fn label_taken(
    groups: &Groups,
    trees: &[Tree],
    model_id: Uuid,
    parent: Option<Uuid>,
    label: &str,
) -> bool {
    let sibling = match groups.is_timeline() {
        true => groups.by_slug(label),
        false => groups.child(parent, label),
    };
    sibling.is_some()
        || groups.is_level(label)
        || trees
            .iter()
            .any(|t| t.config.model_id == model_id && t.config.unmatched.as_deref() == Some(label))
}

/// What an edit leaves to the caller: a rename for the tag-rename cascade (a primary tree exists).
#[derive(Debug, Default)]
pub struct GroupEdited {
    pub rename: Option<TagRenameInput>,
}

impl GroupEdited {
    /// Wake what the edit affects: the rename cascade, else the model and the pipeline.
    pub fn wake(self, routines: &crate::state::Routines, user_id: Uuid, model_id: Uuid) {
        match self.rename {
            // The cascade wakes the model once the rename committed.
            Some(rename) => routines.tag_rename.trigger(rename),
            None => {
                routines.models.wake_model(model_id);
                routines.pipeline.trigger(user_id);
            }
        }
    }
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
    let (model, rows, groups) = owned_group(db, user_id, model_id, group_id).await?;
    let row = rows.iter().find(|g| g.id == group_id).expect("checked");
    let trees = trees(db, user_id).await?;
    let bad = |m: &str| Err(AppError::BadRequest(m.into()));
    if e.name.is_some() && e.slug.is_some() {
        return bad("send name or slug, not both");
    }
    // Both move the path: one at a time, so it is computed once.
    if (e.name.is_some() || e.slug.is_some()) && e.category.is_some() {
        return bad("rename and change the category in separate edits");
    }
    let (slug, display) = match (&e.name, &e.slug) {
        (Some(name), _) => {
            let (label, display) = name_label(name, |l| {
                l != row.slug && label_taken(&groups, &trees, model_id, row.parent_id, l)
            })
            .map_err(AppError::BadRequest)?;
            (Some(label), Some(display))
        }
        (None, slug) => (
            slug.as_deref()
                .map(parse_slug)
                .transpose()
                .map_err(AppError::BadRequest)?,
            None,
        ),
    };
    let slug = slug.filter(|s| *s != row.slug);
    let data = edited_data(
        &model,
        &groups,
        row,
        &e,
        slug.is_some() || display.is_some(),
    )?;
    let settings = e
        .correction
        .map(|c| corrected_settings(&model, row, c))
        .transpose()?
        .flatten();

    let mut out = GroupEdited::default();
    let primary = primary_tree(&trees, model_id);
    let path = primary.and_then(|t| t.config.group_path(&groups, group_id));
    // A category change moves the person's path (`by_category`): its metadata follows.
    let moved = match (&primary, e.category.is_some()) {
        (Some(t), true) => {
            let rows: Vec<ModelGroup> = rows
                .iter()
                .map(|g| match g.id == group_id {
                    true => ModelGroup {
                        data: data.clone(),
                        ..g.clone()
                    },
                    false => g.clone(),
                })
                .collect();
            let new = t
                .config
                .group_path(&Groups::from_rows(&model, &rows), group_id);
            path.clone().zip(new).filter(|(a, b)| a != b)
        }
        _ => None,
    };
    let mut direct_slug = slug.as_deref();
    if let (Some(slug), Some(tree)) = (slug.as_deref(), &primary) {
        if let Some(old) = tree.config.group_path(&groups, group_id) {
            let new = old
                .ancestors()
                .pop()
                .unwrap_or_else(|| tree.config.root_path())
                .join([slug]);
            if label_taken(&groups, &trees, model_id, row.parent_id, slug) {
                return Err(AppError::Conflict(
                    "a sibling, a level or the unmatched bucket has this slug — merge instead"
                        .into(),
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
    if let Some(settings) = &settings {
        let patch = ModelPatch {
            settings: Some(settings),
            ..Default::default()
        };
        GroupingRepository::update_model(&mut *tx, user_id, model_id, &patch).await?;
    }
    // Written at the current path: a rename cascade carries it to the new one, where a row left by
    // a former group is stale (the cascade would keep it over ours).
    if let (Some(display), Some(path)) = (display, &path) {
        set_display_name(&mut tx, user_id, path.as_ltree(), display).await?;
        if let Some(rn) = &out.rename {
            TagMetadataRepository::delete_many(&mut *tx, user_id, &[rn.new_tag.clone()]).await?;
        }
    }
    if let Some((old, new)) = &moved {
        move_metadata(&mut tx, user_id, old.as_ltree(), new.as_ltree()).await?;
    }
    if e.hidden.is_some_and(|h| h != row.hidden) || direct_slug.is_some() || e.category.is_some() {
        let members = GroupingRepository::member_pictures(&mut *tx, model_id, &[group_id]).await?;
        PipelineRepository::invalidate(&mut *tx, &members).await?;
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(out)
}

/// A group's new `data` after `e`, validated for its model's kind.
fn edited_data(
    model: &GroupingModel,
    groups: &Groups,
    row: &ModelGroup,
    e: &GroupEdit,
    renamed: bool,
) -> Result<Value, AppError> {
    let bad = |m: &str| Err(AppError::BadRequest(m.to_string()));
    let people = model.kind == GroupingKind::People;
    let timeline = model.kind == GroupingKind::Timeline;
    let concept_edit = e.prompts.is_some() || e.threshold.is_some() || e.exclusive.is_some();
    let person_edit = e.category.is_some() || e.identity.is_some() || e.share_name.is_some();
    if (people && concept_edit)
        || (!people && person_edit)
        || (timeline && concept_edit)
        || (!timeline && e.correction.is_some())
    {
        return bad("these fields do not apply to this model's kind");
    }
    if timeline {
        let mut data = TimelineData::read(&row.data).ok_or(AppError::NotFound)?;
        match e.correction {
            Some(PlaceCorrection::Detach) if data.kind != Kind::Event => {
                return bad("only an event leaves its series");
            }
            Some(PlaceCorrection::Detach) => data.detached = true,
            Some(PlaceCorrection::Reattach) if !data.detached => {
                return bad("only a detached event can be put back");
            }
            Some(PlaceCorrection::Reattach) => data.detached = false,
            _ => {}
        }
        return Ok(serde_json::to_value(data).expect("timeline data serializes"));
    }
    if !people {
        let mut data = ConceptData::from_group(row);
        if let Some(p) = e.prompts.clone() {
            data.prompts = p;
        }
        if let Some(t) = e.threshold {
            data.threshold = t;
        }
        if let Some(x) = e.exclusive {
            data.exclusive = x;
        }
        let data = data.validate().map_err(AppError::BadRequest)?;
        return Ok(serde_json::to_value(data).expect("concept data serializes"));
    }
    let mut data = PersonData::from_group(row);
    if let Some(c) = &e.category {
        data.category = match c.as_deref().map(parse_slug).transpose() {
            Ok(Some(c)) if groups.is_level(&c) => groups.stored_category(&c),
            Ok(None) => None,
            Ok(Some(c)) => return bad(&format!("{c} is not a category of the model")),
            Err(m) => return bad(&m),
        };
    }
    if let Some(i) = &e.identity {
        data.identity = i
            .as_deref()
            .map(parse_identity)
            .transpose()
            .map_err(AppError::BadRequest)?;
    }
    if let Some(s) = e.share_name {
        data.share_name = s;
    }
    if renamed {
        data.unnamed = false;
    }
    Ok(serde_json::to_value(data).expect("person data serializes"))
}

/// The model settings after a place correction on `row` (`None`: the correction is on the group).
fn corrected_settings(
    model: &GroupingModel,
    row: &ModelGroup,
    c: PlaceCorrection,
) -> Result<Option<Value>, AppError> {
    let data = TimelineData::read(&row.data).ok_or(AppError::NotFound)?;
    let mut s = TimelineSettings::read(&model.settings);
    let list = match (c, data.kind) {
        (PlaceCorrection::Detach | PlaceCorrection::Reattach, _) => return Ok(None),
        (PlaceCorrection::Zone, Kind::Event | Kind::Series) => &mut s.zones,
        (PlaceCorrection::NotZone, Kind::Zone) => &mut s.not_zones,
        (PlaceCorrection::SplitSeries, Kind::Series) => &mut s.no_series,
        _ => {
            return Err(AppError::BadRequest(
                "this correction does not apply to this group's kind".into(),
            ));
        }
    };
    let place = data.place.ok_or(AppError::BadRequest(
        "the group has no place to correct".into(),
    ))?;
    // A place already corrected within the zone radius is not added twice.
    if !list
        .iter()
        .any(|p| distance_m(*p, place.point()) <= s.zone_radius_m)
    {
        list.push(place.point());
    }
    let v = serde_json::to_value(s).expect("settings serialize");
    TimelineSettings::parse(&v).map_err(AppError::BadRequest)?;
    Ok(Some(v))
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
    let (model, _, groups) = owned_group(db, user_id, model_id, group_id).await?;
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
    merge(&mut tx, model.kind, model_id, group_id, into).await?;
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
