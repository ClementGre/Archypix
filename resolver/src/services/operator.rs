//! Operator dashboard credential (feature 23 §5.1): a single root-style token → short-lived
//! `ResolverAdminSession` JWT + a 1-month auto-rotating refresh token. No user accounts — the token
//! *is* the credential.

use crate::config::{Config, setting_keys as sk};
use crate::repository;
use archypix_common::auth::JwtService;
use archypix_common::auth::TokenType;
use archypix_common::error::AppError;
use archypix_common::password;
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

const SESSION_TTL_SECS: i64 = 900;
const REFRESH_TTL_DAYS: i64 = 30;

pub(crate) fn random_token() -> String {
    let b: [u8; 32] = rand::random();
    hex::encode(b)
}
fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::new().chain_update(s.as_bytes()).finalize())
}

/// Bring the stored credential in line with `RESOLVER_ADMIN_TOKEN` (plaintext or argon2 hash). Unset, the
/// stored one stays, or one is generated and printed once (feature 43 §3.1).
pub async fn ensure_seeded(db: &PgPool, config: &Config) -> Result<(), AppError> {
    let stored = repository::get_admin(db).await?.map(|c| c.token_hash);
    let hash = match config.get(sk::RESOLVER_ADMIN_TOKEN) {
        None if stored.is_some() => {
            tracing::info!("Operator token already set");
            return Ok(());
        }
        None => {
            print_token(&replace(db).await?);
            return Ok(());
        }
        Some(hash) if password::is_hash(&hash) => {
            if stored.as_ref() == Some(&hash) {
                return Ok(());
            }
            hash
        }
        Some(token) => {
            if stored.is_some() && password::verify(&token, stored.as_deref()).await? {
                return Ok(());
            }
            tracing::warn!("RESOLVER_ADMIN_TOKEN is plaintext; storing an argon2 hash of it.");
            password::hash(&token).await?
        }
    };
    tracing::info!("Storing the operator token set by RESOLVER_ADMIN_TOKEN");
    repository::upsert_admin_token(db, &hash).await
}

/// Generate a new operator token, replacing the current one and its refresh token.
async fn replace(db: &PgPool) -> Result<String, AppError> {
    let token = random_token();
    repository::upsert_admin_token(db, &password::hash(&token).await?).await?;
    Ok(token)
}

/// [`replace`], unless `RESOLVER_ADMIN_TOKEN` would put its own back at the next start.
pub async fn rotate(db: &PgPool, config: &Config) -> Result<String, AppError> {
    if config.get(sk::RESOLVER_ADMIN_TOKEN).is_some() {
        return Err(AppError::Conflict(
            "The operator token is set by RESOLVER_ADMIN_TOKEN: change it there and restart".to_string(),
        ));
    }
    replace(db).await
}

/// Not through `tracing`: logs may be shipped elsewhere.
pub fn print_token(token: &str) {
    println!("\nOperator token for the fleet dashboard, shown only once:\n\n    {token}\n");
}

pub struct Session {
    pub session_token: String,
    pub refresh_token: String,
    pub expires_in_secs: i64,
}

/// Verify the operator token and mint a session + refresh token.
pub async fn login(
    db: &PgPool,
    jwt: &JwtService,
    global_domain: &str,
    token: &str,
) -> Result<Session, AppError> {
    let cred = repository::get_admin(db)
        .await?
        .ok_or_else(|| AppError::Unauthorized("Operator credential not initialised".to_string()))?;
    if !password::verify(token, Some(&cred.token_hash)).await? {
        return Err(AppError::Unauthorized("Invalid operator token".to_string()));
    }
    mint_session(db, jwt, global_domain).await
}

/// Verify + rotate a refresh token, minting a fresh session + refresh token.
pub async fn refresh(
    db: &PgPool,
    jwt: &JwtService,
    global_domain: &str,
    refresh_token: &str,
) -> Result<Session, AppError> {
    let cred = repository::get_admin(db)
        .await?
        .ok_or_else(|| AppError::Unauthorized("Operator credential not initialised".to_string()))?;
    let ok = cred
        .refresh_token_hash
        .as_deref()
        .map(|h| h == sha256_hex(refresh_token))
        .unwrap_or(false)
        && cred
            .refresh_expires_at
            .map(|e| e > Utc::now())
            .unwrap_or(false);
    if !ok {
        return Err(AppError::Unauthorized(
            "Invalid or expired refresh token".to_string(),
        ));
    }
    mint_session(db, jwt, global_domain).await
}

pub async fn mint_session(
    db: &PgPool,
    jwt: &JwtService,
    global_domain: &str,
) -> Result<Session, AppError> {
    let session_token = jwt
        .issue(
            "operator",
            None,
            global_domain,
            TokenType::ResolverAdminSession,
            true,
            global_domain,
            SESSION_TTL_SECS,
        )
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let refresh_token = random_token();
    let expires_at = Utc::now() + Duration::days(REFRESH_TTL_DAYS);
    repository::set_admin_refresh(db, &sha256_hex(&refresh_token), expires_at).await?;
    Ok(Session {
        session_token,
        refresh_token,
        expires_in_secs: SESSION_TTL_SECS,
    })
}
