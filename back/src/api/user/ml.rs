use crate::api::middleware::auth_user::AuthUser;
use crate::domain::ml::MlStatusCounts;
use crate::services;
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::Json;
use axum::extract::State;

/// `GET /api/authenticated/ml/status` — the caller's pictures per ML status (feature 40 §17).
#[tracing::instrument(skip(auth, state), fields(user_id = %auth.claims.uid.unwrap_or_default()))]
pub async fn status(
    auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<MlStatusCounts>, AppError> {
    Ok(Json(
        services::ml::user_status(&state.db, auth.user_id()?).await?,
    ))
}
