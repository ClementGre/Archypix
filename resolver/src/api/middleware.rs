//! Auth extractors, mirroring the backend's `api/middleware`.
//!
//! - [`AuthPush`] — a backend→resolver **push** token (shared-secret `Resolver`, plus the backend's own proof), for
//!   self-register / mapping-update / heartbeat / invites.
//! - [`AuthAdmin`] — an operator `ResolverAdminSession` token (key held by the resolver alone), for the fleet dashboard endpoints.

use crate::repository;
use crate::state::AppState;
use archypix_common::auth::{JwtClaims, JwtService, TokenType};
use archypix_common::backend_key::{PROOF_HEADER, verify_proof};
use archypix_common::error::AppError;
use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use sqlx::PgPool;

pub fn bearer_token(parts: &Parts) -> Result<&str, AppError> {
    parts
        .headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| {
            AppError::Unauthorized("Missing or invalid Authorization header".to_string())
        })
}

fn decode(
    jwt: &JwtService,
    parts: &Parts,
    state: &AppState,
    expected: TokenType,
) -> Result<JwtClaims, AppError> {
    let claims = jwt
        .decode_any_issuer(bearer_token(parts)?, &state.global_domain())
        .map_err(|e| AppError::Unauthorized(e.to_string()))?;
    if claims.token_type != expected {
        return Err(AppError::Unauthorized("Invalid token type".to_string()));
    }
    Ok(claims)
}

/// A push from `back_domain`: the shared secret admits it to the fleet, its own key proves which backend
/// it is (feature 23 §3.1).
pub struct AuthPush {
    pub back_domain: String,
    /// `None` from a backend that predates the proof.
    pub key: Option<String>,
}

impl AuthPush {
    /// Accept the key bound to this domain, binding this one if none is.
    pub async fn check_key(&self, db: &PgPool) -> Result<(), AppError> {
        match repository::bind_push_key(db, &self.back_domain, self.key.as_deref()).await? {
            Some(Some(bound)) if self.key.as_ref() != Some(&bound) => {
                tracing::warn!(back_domain = %self.back_domain, "push refused: not signed with the key bound to this backend");
                Err(AppError::Forbidden(format!(
                    "{} is bound to another key. If its JWT_SECRET changed, use Forget key on the fleet \
                     dashboard; if it was downgraded, upgrade it again",
                    self.back_domain
                )))
            }
            _ => Ok(()),
        }
    }

    /// Refuse a push about another backend than its sender.
    pub fn check_domain(&self, back_domain: &str) -> Result<(), AppError> {
        if self.back_domain == back_domain {
            return Ok(());
        }
        Err(AppError::Forbidden("a backend only speaks for itself".to_string()))
    }
}

impl FromRequestParts<AppState> for AuthPush {
    type Rejection = AppError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let claims = decode(&state.push_jwt, parts, state, TokenType::Resolver)?;
        let key = match parts.headers.get(PROOF_HEADER) {
            None => None,
            Some(header) => {
                let unauthorized = |e: String| AppError::Unauthorized(format!("backend proof: {e}"));
                let token = header.to_str().map_err(|e| unauthorized(e.to_string()))?;
                let proof = verify_proof(token, &state.global_domain())
                    .map_err(|e| unauthorized(e.to_string()))?;
                if proof.iss != claims.iss {
                    return Err(unauthorized("signed by another backend".to_string()));
                }
                Some(proof.key)
            }
        };
        let push = AuthPush { back_domain: claims.iss, key };
        push.check_key(&state.db).await?;
        Ok(push)
    }
}

/// An operator dashboard session token.
pub struct AuthAdmin(pub JwtClaims);

impl FromRequestParts<AppState> for AuthAdmin {
    type Rejection = AppError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let sessions = state.operator_sessions.current(&state.db).await?;
        decode(&sessions, parts, state, TokenType::ResolverAdminSession).map(AuthAdmin)
    }
}
