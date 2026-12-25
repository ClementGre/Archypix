//! Public registration (feature 23 §6–7). The resolver enforces the mode + invite, picks a backend by
//! the configured strategy (honouring an invite's `instance_pin`), forwards the signup to that backend
//! (replaying its delegation token), and records the `username → back_domain` mapping.

use crate::config::setting_keys as sk;
use crate::clients::backend::Signup;
use crate::repository::{self, Backend};
use crate::services::{registration, selection};
use crate::state::AppState;
use archypix_common::client_ip::{ClientIp, ip_bucket};
use archypix_common::error::AppError;
use archypix_common::registration::Invite;
use axum::Json;
use axum::extract::{Path, State};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub display_name: String,
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub invite_code: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct RegisterResponse {
    pub username: String,
    pub backend_url: String,
    pub message: String,
}

fn taken(username: &str) -> AppError {
    AppError::BadRequest(format!("Username '{username}' is already taken"))
}

pub async fn register(
    State(state): State<AppState>,
    ClientIp(client_ip): ClientIp,
    Json(payload): Json<RegisterRequest>,
) -> Result<Json<RegisterResponse>, AppError> {
    state
        .rate_limiter
        .check(
            &format!("register:{}", ip_bucket(client_ip)),
            state.config.get(sk::RATE_LIMIT_REGISTER_MAX),
            state.config.get(sk::RATE_LIMIT_REGISTER_WINDOW_SECS),
        )
        .await?;
    if payload.username.is_empty() || payload.email.is_empty() {
        return Err(AppError::BadRequest(
            "username and email are required".to_string(),
        ));
    }
    if repository::username_exists(&state.db, &payload.username).await? {
        return Err(taken(&payload.username));
    }

    let invite =
        registration::check(&state.db, &state.config, payload.invite_code.as_deref()).await?;
    // Placement: honour the pin per pin_importance; capacity/reachability are hard gates.
    let pin = invite.as_ref().and_then(|i| i.instance_pin.as_deref());
    let backend = selection::pick_backend(&state.db, &state.config, pin).await?;

    // A task of its own: it settles the name and the invite even when the client leaves.
    tokio::spawn(sign_up(state, backend, payload, invite))
        .await
        .map_err(|e| AppError::InternalServerError(e.to_string()))?
}

/// Reserve the name, use the invite, then create the account; what was taken is given back if it is refused.
async fn sign_up(
    state: AppState,
    backend: Backend,
    payload: RegisterRequest,
    invite: Option<Invite>,
) -> Result<Json<RegisterResponse>, AppError> {
    let (name, back_domain) = (&payload.username, &backend.back_domain);
    if !repository::claim_username(&state.db, name, back_domain).await? {
        return Err(taken(name));
    }
    let invite = match registration::redeem(&state.db, &state.config, invite.as_ref()).await {
        Ok(invite) => invite,
        Err(e) => {
            repository::release_username(&state.db, name, back_domain).await?;
            return Err(e);
        }
    };
    let body = serde_json::json!({
        "username": name,
        "display_name": payload.display_name,
        "email": payload.email,
        "password": payload.password,
        "invited_by": invite.as_ref().and_then(|i| i.created_by.as_deref()),
    });
    match state.backends.register_user(back_domain, &body).await {
        Signup::Created => {}
        Signup::Refused(e) => {
            repository::release_username(&state.db, name, back_domain).await?;
            if let Some(invite) = invite {
                repository::return_invite(&state.db, &invite.code).await?;
            }
            return Err(e);
        }
        Signup::Unknown(e) => {
            warn!(user = %name, %back_domain, error = %e,
                "signup without an answer: the name stays reserved until the mapping reconcile");
            return Err(e);
        }
    }

    debug!(user = %name, %back_domain, "registered");
    Ok(Json(RegisterResponse {
        backend_url: backend.public_url(),
        username: payload.username,
        message: "User registered successfully".to_string(),
    }))
}

#[derive(Debug, Serialize)]
pub struct RegistrationInfo {
    pub mode: archypix_common::registration::RegistrationMode,
}

/// `GET /api/public/registration-info` — the effective mode the resolver enforces (feature 23 §6).
pub async fn registration_info(State(state): State<AppState>) -> Json<RegistrationInfo> {
    Json(RegistrationInfo {
        mode: state.config.get(sk::REGISTRATION_MODE),
    })
}

#[derive(Debug, Serialize)]
pub struct InvitePreview {
    pub valid: bool,
    pub invited_by: Option<String>,
}

/// `GET /api/public/invites/{code}` — unauthenticated preview so the register page can show
/// "X invited you to join …" (feature 23 §6.3). Mirrors the standalone backend's path.
pub async fn preview_invite(
    State(state): State<AppState>,
    Path(code): Path<String>,
) -> Result<Json<InvitePreview>, AppError> {
    let invite = repository::get_invite(&state.db, &code).await?;
    // A tracking referral is inactive in gated modes — reflect that in `valid` so the register page
    // treats it as invalid (feature 24 fix).
    let mode = state.config.get(sk::REGISTRATION_MODE);
    Ok(Json(match invite {
        Some(i) => InvitePreview {
            valid: i.is_active(mode, Utc::now()),
            invited_by: i.created_by,
        },
        None => InvitePreview {
            valid: false,
            invited_by: None,
        },
    }))
}
