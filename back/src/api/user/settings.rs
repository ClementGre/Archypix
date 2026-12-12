use crate::api::middleware::auth_user::AuthUser;
use crate::domain::user_settings::{UserSettings, UserSettingsPatch};
use crate::services;
use crate::services::starter::{PieceState, StarterEdit};
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::extract::State;
use axum::Json;
use tracing::debug;

#[tracing::instrument(skip(auth, state), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn get_settings(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<UserSettings>, AppError> {
    debug!(user = %auth.claims.sub, token_type = auth.token_type(), "get_settings");
    let settings = services::user_settings::get(&state.db, auth.user_id()?).await?;
    Ok(Json(settings))
}

#[tracing::instrument(skip(auth, state, body), fields(user = %auth.claims.sub, user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn update_settings(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(body): Json<UserSettingsPatch>,
) -> Result<Json<UserSettings>, AppError> {
    let user_id = auth.user_id()?;
    let settings = services::user_settings::update(&state.db, user_id, &body).await?;
    if body.faces_enabled == Some(false) {
        services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
        state.routines.pipeline.trigger(user_id);
    }
    Ok(Json(settings))
}

/// `GET /me/starter` — the starter pieces (feature 41 §2): present, and addable.
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn get_starter(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Vec<PieceState>>, AppError> {
    Ok(Json(services::starter::states(&state, auth.user_id()?).await?))
}

/// `POST /me/starter` `{add, remove}` — add the missing pieces, remove others.
#[tracing::instrument(skip(auth, state, body), fields(user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn edit_starter(
    auth: AuthUser,
    State(state): State<AppState>,
    Json(body): Json<StarterEdit>,
) -> Result<Json<Vec<PieceState>>, AppError> {
    Ok(Json(services::starter::apply(&state, auth.user_id()?, &body).await?))
}
