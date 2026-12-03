//! `/grouping-models` (feature 40 §15): models, their groups (the board) and member pictures.

use crate::api::middleware::auth_user::AuthUser;
use crate::domain::grouping::{GroupingModel, ModelGroup};
use crate::infra::settings::keys;
use crate::repository::grouping::GroupingRepository;
use crate::repository::picture::{GroupingFilter, GroupingState};
use crate::services;
use crate::services::grouping::board::{
    self, GroupEdit, GroupEdited, GroupView, ModelEdit, NewGroup, NewModel, SuggestionView,
};
use crate::services::grouping::faces::{self, FaceEdit, NewFace, PictureFaces};
use crate::services::pictures::{PictureListParams, PictureListResult};
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

/// After a write: the model recomputes and the pipeline re-projects; a slug change or merge under a
/// primary tree runs as a tag rename.
fn after_write(state: &AppState, user_id: Uuid, model_id: Uuid, edited: GroupEdited) {
    match edited.rename {
        // The cascade wakes the model once the rename committed.
        Some(rename) => state.routines.tag_rename.trigger(rename),
        None => {
            state.routines.models.wake_model(model_id);
            state.routines.pipeline.trigger(user_id);
        }
    }
}

/// `GET /grouping-models` — the caller's models, the starter concepts (§7.2) and the concept / probe
/// default thresholds in force (§17).
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn list(auth: AuthUser, State(state): State<AppState>) -> Result<Json<Value>, AppError> {
    let models = GroupingRepository::list_models(&state.db, auth.user_id()?).await?;
    Ok(Json(json!({
        "models": models,
        "starter_concepts": state.settings.get(keys::ML_CONCEPTS_DEFAULT_LIST),
        "thresholds": {
            "concept": state.settings.get(keys::ML_CONCEPT_THRESHOLD),
            "probe": state.settings.get(keys::ML_PROBE_THRESHOLD),
        },
    })))
}

/// `GET /grouping-models/people` — the people model, created on first use (feature 40 §7).
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn people(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<GroupingModel>, AppError> {
    let user_id = auth.user_id()?;
    services::user_settings::require_faces(&state.db, user_id).await?;
    Ok(Json(board::people_model(&state.db, user_id).await?))
}

/// `GET /pictures/{id}/faces` (feature 40 §10.5).
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default(), picture_id = %id))]
pub async fn faces(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<PictureFaces>, AppError> {
    let user_id = auth.user_id()?;
    services::user_settings::require_faces(&state.db, user_id).await?;
    Ok(Json(
        faces::picture_faces(&state.db, &state.text, user_id, id).await?,
    ))
}

/// `PUT /pictures/{id}/faces/{face_id}` `{person}` — returns the re-solved faces.
#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default(), picture_id = %id, face_id = %face_id))]
pub async fn edit_face(
    auth: AuthUser,
    State(state): State<AppState>,
    Path((id, face_id)): Path<(Uuid, Uuid)>,
    Json(body): Json<FaceEdit>,
) -> Result<Json<PictureFaces>, AppError> {
    let user_id = auth.user_id()?;
    services::user_settings::require_faces(&state.db, user_id).await?;
    let (model_id, out) =
        faces::edit_face(&state.db, &state.text, user_id, id, face_id, body).await?;
    after_face_write(&state, user_id, Some(model_id), id).await;
    Ok(Json(out))
}

/// `POST /pictures/{id}/faces` `{bbox, person}` — draw a face the detector missed.
#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default(), picture_id = %id))]
pub async fn draw_face(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<NewFace>,
) -> Result<Json<PictureFaces>, AppError> {
    let user_id = auth.user_id()?;
    services::user_settings::require_faces(&state.db, user_id).await?;
    let (model_id, out) = faces::draw_face(&state.db, &state.text, user_id, id, body).await?;
    after_face_write(&state, user_id, Some(model_id), id).await;
    Ok(Json(out))
}

/// `POST /pictures/{id}/faces/not-a-person` — the faces nobody is on become *not a person*.
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default(), picture_id = %id))]
pub async fn flag_unknown_faces(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<PictureFaces>, AppError> {
    let user_id = auth.user_id()?;
    services::user_settings::require_faces(&state.db, user_id).await?;
    let (model_id, out) = faces::flag_unknown(&state.db, &state.text, user_id, id).await?;
    after_face_write(&state, user_id, model_id, id).await;
    Ok(Json(out))
}

/// A face write may name a person (metadata) and changes the picture's decisions.
async fn after_face_write(state: &AppState, user_id: Uuid, model_id: Option<Uuid>, picture: Uuid) {
    services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    if let Some(model_id) = model_id {
        state.routines.models.wake_pictures(model_id, &[picture]);
    }
    state.routines.pipeline.trigger(user_id);
}

#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn create(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(body): Json<NewModel>,
) -> Result<Json<GroupingModel>, AppError> {
    Ok(Json(
        board::create_model(&state.db, auth.user_id()?, body).await?,
    ))
}

#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn get(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<GroupingModel>, AppError> {
    let user_id = auth.user_id()?;
    GroupingRepository::get_model(&state.db, id)
        .await?
        .filter(|m| m.user_id == user_id)
        .map(Json)
        .ok_or(AppError::NotFound)
}

#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn update(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<ModelEdit>,
) -> Result<Json<GroupingModel>, AppError> {
    let user_id = auth.user_id()?;
    let settings = body.settings.is_some();
    let model = board::update_model(&state.db, user_id, id, body).await?;
    if settings {
        // A new category level may have been seeded with view defaults.
        services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    }
    after_write(&state, user_id, id, GroupEdited::default());
    Ok(Json(model))
}

#[derive(Debug, Deserialize)]
pub struct DeleteModelQuery {
    #[serde(default)]
    pub promote_tags: bool,
}

#[tracing::instrument(skip(auth, state, q), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn delete(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<DeleteModelQuery>,
) -> Result<Json<Value>, AppError> {
    let user_id = auth.user_id()?;
    board::delete_model(&state.db, user_id, id, q.promote_tags).await?;
    services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    state.routines.pipeline.trigger(user_id);
    Ok(Json(json!({ "deleted": true })))
}

// ── Groups ─────────────────────────────────────────────────────────────────────

#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn list_groups(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<GroupView>>, AppError> {
    Ok(Json(
        board::list_groups(&state.db, auth.user_id()?, id).await?,
    ))
}

#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn create_group(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<NewGroup>,
) -> Result<Json<ModelGroup>, AppError> {
    let user_id = auth.user_id()?;
    let group = board::create_group(&state.db, user_id, id, body).await?;
    after_write(&state, user_id, id, GroupEdited::default());
    Ok(Json(group))
}

#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id, group_id = %gid))]
pub async fn update_group(
    auth: AuthUser,
    State(state): State<AppState>,
    Path((id, gid)): Path<(Uuid, Uuid)>,
    Json(body): Json<GroupEdit>,
) -> Result<Json<Value>, AppError> {
    let user_id = auth.user_id()?;
    let edited = board::update_group(&state.db, user_id, id, gid, body).await?;
    services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    after_write(&state, user_id, id, edited);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub struct MergeRequest {
    pub into: Uuid,
}

#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id, group_id = %gid))]
pub async fn merge_group(
    auth: AuthUser,
    State(state): State<AppState>,
    Path((id, gid)): Path<(Uuid, Uuid)>,
    Json(body): Json<MergeRequest>,
) -> Result<Json<Value>, AppError> {
    let user_id = auth.user_id()?;
    let edited = board::merge_group(&state.db, user_id, id, gid, body.into).await?;
    after_write(&state, user_id, id, edited);
    Ok(Json(json!({ "ok": true })))
}

#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id, group_id = %gid))]
pub async fn delete_group(
    auth: AuthUser,
    State(state): State<AppState>,
    Path((id, gid)): Path<(Uuid, Uuid)>,
) -> Result<Json<Value>, AppError> {
    let user_id = auth.user_id()?;
    board::delete_group(&state.db, user_id, id, gid).await?;
    services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    after_write(&state, user_id, id, GroupEdited::default());
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Debug, Deserialize)]
pub struct ModelPicturesQuery {
    pub group: Option<Uuid>,
    #[serde(default)]
    pub state: GroupingState,
}

/// `GET /grouping-models/{id}/pictures?group=&state=` — `PictureListItem` pages; the usual list
/// params (sort, page, thumbnail, filters) apply.
#[tracing::instrument(skip(auth, state, params, q), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn pictures(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<ModelPicturesQuery>,
    Query(params): Query<PictureListParams>,
) -> Result<Json<PictureListResult>, AppError> {
    let user_id = auth.user_id()?;
    let model = GroupingRepository::get_model(&state.db, id)
        .await?
        .filter(|m| m.user_id == user_id)
        .ok_or(AppError::NotFound)?;
    let filter = GroupingFilter {
        model_id: id,
        group_id: q.group,
        state: q.state,
        requires: model.requires,
        excludes: model.excludes,
    };
    let result = services::pictures::list_pictures(
        &state,
        user_id,
        params,
        Some(filter),
    )
    .await?;
    Ok(Json(result))
}

/// `GET /grouping-models/{id}/suggestions` — the board's open suggestions (§7.1, §14).
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn suggestions(
    auth: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<SuggestionView>>, AppError> {
    Ok(Json(
        board::suggestions(&state.db, auth.user_id()?, id).await?,
    ))
}

/// `DELETE /grouping-models/{id}/suggestions/{key}` — dismiss a suggestion for good.
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default(), model_id = %id))]
pub async fn dismiss_suggestion(
    auth: AuthUser,
    State(state): State<AppState>,
    Path((id, key)): Path<(Uuid, String)>,
) -> Result<Json<Value>, AppError> {
    board::dismiss_suggestion(&state.db, auth.user_id()?, id, &key).await?;
    Ok(Json(json!({ "dismissed": true })))
}
