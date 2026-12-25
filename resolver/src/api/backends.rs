//! Backend→resolver push endpoints (self-registration, heartbeat, mapping update) — all authed by a
//! shared-secret `Resolver` push token ([`AuthPush`]).

use crate::api::middleware::AuthPush;
use crate::config::setting_keys as sk;
use crate::repository;
use crate::state::AppState;
use archypix_common::error::AppError;
use axum::Json;
use axum::extract::State;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

#[derive(Debug, Deserialize)]
pub struct RegisterBackendRequest {
    pub back_domain: String,
    pub use_https: bool,
    pub internal_url: String,
}

#[derive(Debug, Serialize)]
pub struct Ack {
    pub ok: bool,
}

#[derive(Debug, Serialize)]
pub struct Registered {
    pub ok: bool,
    /// Whether this resolver places new accounts on the backend.
    pub accepting_registrations: bool,
}

pub async fn self_register(
    auth: AuthPush,
    State(state): State<AppState>,
    Json(p): Json<RegisterBackendRequest>,
) -> Result<Json<Registered>, AppError> {
    auth.check_domain(&p.back_domain)?;
    if p.back_domain.is_empty() || p.internal_url.is_empty() {
        return Err(AppError::BadRequest(
            "back_domain and internal_url are required".to_string(),
        ));
    }
    let key = auth.key.as_deref();
    let accepting_registrations =
        repository::upsert_backend(&state.db, &p.back_domain, p.use_https, &p.internal_url, key).await?;
    // Two backends may have raced for a new domain.
    auth.check_key(&state.db).await?;
    info!(back_domain = %p.back_domain, "backend registered");
    if !accepting_registrations {
        warn!(back_domain = %p.back_domain, "this backend gets no new accounts until \
            \"Accepting registrations\" is turned on for it in the fleet dashboard");
    }
    Ok(Json(Registered { ok: true, accepting_registrations }))
}

#[derive(Debug, Deserialize)]
pub struct HeartbeatRequest {
    pub back_domain: String,
    pub delegation_token: String,
    pub user_count: i64,
    pub picture_count: i64,
    pub storage_bytes: i64,
    pub healthy: bool,
    pub version: String,
}

/// Heartbeat consumer (feature 23 §3.2): store the delegation token + metrics, mark reachable.
pub async fn heartbeat(
    auth: AuthPush,
    State(state): State<AppState>,
    Json(p): Json<HeartbeatRequest>,
) -> Result<Json<Ack>, AppError> {
    auth.check_domain(&p.back_domain)?;
    let ttl = state.config.get(sk::DELEGATION_STALE_SECS) as i64;
    let expires_at = Utc::now() + Duration::seconds(ttl);
    let known = repository::record_heartbeat(
        &state.db,
        &p.back_domain,
        &p.delegation_token,
        expires_at,
        p.user_count,
        p.picture_count,
        p.storage_bytes,
        p.healthy,
        &p.version,
    )
        .await?;
    if !known {
        return Err(AppError::NotFound);
    }
    debug!(back_domain = %p.back_domain, "heartbeat stored");
    Ok(Json(Ack { ok: true }))
}

#[derive(Debug, Deserialize)]
pub struct UpdateMappingRequest {
    pub username: String,
    pub back_domain: String,
}

/// Reserve a free username for the calling backend; `409` when another one has it.
pub async fn update_mapping(
    auth: AuthPush,
    State(state): State<AppState>,
    Json(p): Json<UpdateMappingRequest>,
) -> Result<Json<Ack>, AppError> {
    auth.check_domain(&p.back_domain)?;
    if p.username.is_empty() {
        return Err(AppError::BadRequest("username is required".to_string()));
    }
    if !repository::claim_username(&state.db, &p.username, &p.back_domain).await?
        && !repository::is_mapped_to(&state.db, &p.username, &p.back_domain).await?
    {
        return Err(AppError::Conflict(format!("Username '{}' is already taken", p.username)));
    }
    state.cache.invalidate(&p.username).await;
    debug!(user = %p.username, back_domain = %p.back_domain, "mapping updated");
    Ok(Json(Ack { ok: true }))
}

pub async fn list_backends(
    _auth: AuthPush,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let backends: Vec<String> = repository::list_backends(&state.db)
        .await?
        .into_iter()
        .map(|b| b.back_domain)
        .collect();
    Ok(Json(serde_json::json!({ "backends": backends })))
}

// ── Backend-driven invites (feature 23 §6.2) ────────────────────────────────────
//
// In resolver mode invites live in the resolver's DB (it handles registration). A user minting an
// invite on their backend pushes it up here; the backend proxies list/revoke for that user. A backend
// reaches the invites of its own users alone.

use archypix_common::registration::Invite;
use chrono::DateTime;

async fn check_invites_of(state: &AppState, auth: &AuthPush, user: &str) -> Result<(), AppError> {
    if repository::is_mapped_to(&state.db, user, &auth.back_domain).await? {
        return Ok(());
    }
    Err(AppError::Forbidden(format!("'{user}' is not a user of {}", auth.back_domain)))
}

#[derive(Debug, Deserialize)]
pub struct CreateInviteRequest {
    pub created_by: String,
    pub max_uses: Option<i64>,
    pub expires_at: Option<DateTime<Utc>>,
    pub instance_pin: Option<String>,
}

pub async fn create_invite(
    auth: AuthPush,
    State(state): State<AppState>,
    Json(p): Json<CreateInviteRequest>,
) -> Result<Json<Invite>, AppError> {
    check_invites_of(&state, &auth, &p.created_by).await?;
    let code = archypix_common::registration::generate_invite_code();
    let inv = repository::create_invite(
        &state.db,
        &code,
        p.max_uses,
        p.expires_at,
        Some(&p.created_by),
        p.instance_pin.as_deref(),
    )
        .await?;
    Ok(Json(inv))
}

#[derive(Debug, Deserialize)]
pub struct ListInvitesQuery {
    pub created_by: String,
}

pub async fn list_invites(
    auth: AuthPush,
    State(state): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<ListInvitesQuery>,
) -> Result<Json<Vec<Invite>>, AppError> {
    check_invites_of(&state, &auth, &q.created_by).await?;
    Ok(Json(repository::list_invites_by(&state.db, &q.created_by).await?))
}

pub async fn delete_invite(
    auth: AuthPush,
    State(state): State<AppState>,
    axum::extract::Path(code): axum::extract::Path<String>,
) -> Result<Json<Ack>, AppError> {
    if let Some(invite) = repository::get_invite(&state.db, &code).await? {
        check_invites_of(&state, &auth, invite.created_by.as_deref().unwrap_or_default()).await?;
        repository::delete_invite(&state.db, &code).await?;
    }
    Ok(Json(Ack { ok: true }))
}
