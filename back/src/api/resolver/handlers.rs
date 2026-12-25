use crate::api::middleware::auth_resolver::AuthResolver;
use crate::api::resolver::models::{CreateUserRequest, UserResponse};
use crate::infra::settings::keys;
use crate::repository::user::UserRepository;
use crate::services::{self, users::NewUser};
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::extract::{Path, State};
use axum::Json;

#[tracing::instrument(skip(auth, state), fields(user = %username, requester = %auth.claims.sub))]
pub async fn get_user(
    auth: AuthResolver,
    State(state): State<AppState>,
    Path(username): Path<String>,
) -> Result<Json<UserResponse>, AppError> {
    let user = UserRepository::find_by_username(&state.db, &username)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(UserResponse::from(user)))
}

#[tracing::instrument(skip(auth, state, payload), fields(user = %payload.username, requester = %auth.claims.sub))]
pub async fn create_user(
    auth: AuthResolver,
    State(state): State<AppState>,
    Json(payload): Json<CreateUserRequest>,
) -> Result<Json<UserResponse>, AppError> {
    let user = services::users::create_user(
        &state.db,
        NewUser {
            username: &payload.username,
            email: &payload.email,
            display_name: &payload.display_name,
            password: &payload.password,
            invited_by: payload.invited_by.as_deref(),
            quota_bytes: Some(state.settings.get(keys::DEFAULT_STORAGE_QUOTA_BYTES)),
            ..Default::default()
        },
    )
    .await?;
    services::starter::seed_new_user(&state, user.id).await;
    Ok(Json(UserResponse::from(user)))
}
