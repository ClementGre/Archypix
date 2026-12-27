use crate::api::middleware::auth_user::AuthUser;
use crate::repository::activity::{Activity, ActivityRepository};
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::Json;
use axum::extract::State;

/// `GET /api/authenticated/activity` — the caller's background work still waiting.
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn activity(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Activity>, AppError> {
    Ok(Json(
        ActivityRepository::counts(&state.db, auth.user_id()?).await?,
    ))
}
