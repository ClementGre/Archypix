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

fn random_token() -> String {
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
            print_token(&replace(db, None).await?.0);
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

/// Generate a new operator token in place of the one stored as `current`, whatever it is if `None`. Its
/// sessions and refresh token end with it.
async fn replace(db: &PgPool, current: Option<&str>) -> Result<(String, String), AppError> {
    let token = random_token();
    let hash = password::hash(&token).await?;
    match current {
        None => repository::upsert_admin_token(db, &hash).await?,
        Some(current) if repository::replace_admin_token(db, current, &hash).await? => {}
        Some(_) => return Err(replaced()),
    }
    Ok((token, hash))
}

/// `RESOLVER_ADMIN_TOKEN` would put its own back at the next start.
fn check_not_from_env(config: &Config) -> Result<(), AppError> {
    if config.get(sk::RESOLVER_ADMIN_TOKEN).is_none() {
        return Ok(());
    }
    Err(AppError::Conflict(
        "The operator token is set by RESOLVER_ADMIN_TOKEN: change it there and restart".to_string(),
    ))
}

/// For an operator with access to the server (feature 43 §3.3).
pub async fn reset(db: &PgPool, config: &Config) -> Result<String, AppError> {
    check_not_from_env(config)?;
    Ok(replace(db, None).await?.0)
}

/// Replace the operator token for someone who knows it, and open a session under the new one.
pub async fn rotate(
    db: &PgPool,
    config: &Config,
    sessions: &SessionKeys,
    current_token: &str,
) -> Result<(String, Session), AppError> {
    check_not_from_env(config)?;
    let current = verify(db, current_token).await?;
    let (token, hash) = replace(db, Some(&current)).await?;
    Ok((token, open_session(db, sessions, &hash).await?))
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

/// Signs the operator's sessions with a key drawn at start-up and the stored credential: replacing the
/// credential, even from another process, ends them all.
#[derive(Clone)]
pub struct SessionKeys {
    secret: [u8; 32],
    global_domain: String,
}

impl SessionKeys {
    pub fn new(global_domain: String) -> Self {
        Self { secret: rand::random(), global_domain }
    }

    fn of(&self, token_hash: &str) -> JwtService {
        let key = Sha256::new().chain_update(self.secret).chain_update(token_hash).finalize();
        JwtService::new(&hex::encode(key), &self.global_domain)
    }

    /// The key of the sessions that the current credential opened.
    pub async fn current(&self, db: &PgPool) -> Result<JwtService, AppError> {
        Ok(self.of(&credential(db).await?.token_hash))
    }
}

fn replaced() -> AppError {
    AppError::Unauthorized("The operator token was replaced meanwhile".to_string())
}

async fn credential(db: &PgPool) -> Result<repository::AdminCred, AppError> {
    repository::get_admin(db)
        .await?
        .ok_or_else(|| AppError::Unauthorized("Operator credential not initialised".to_string()))
}

/// Check the operator token; returns the stored hash it matched.
async fn verify(db: &PgPool, token: &str) -> Result<String, AppError> {
    let hash = credential(db).await?.token_hash;
    if !password::verify(token, Some(&hash)).await? {
        return Err(AppError::Unauthorized("Invalid operator token".to_string()));
    }
    Ok(hash)
}

/// Verify the operator token and mint a session + refresh token.
pub async fn login(db: &PgPool, sessions: &SessionKeys, token: &str) -> Result<Session, AppError> {
    let hash = verify(db, token).await?;
    open_session(db, sessions, &hash).await
}

/// Verify + rotate a refresh token, minting a fresh session + refresh token.
pub async fn refresh(
    db: &PgPool,
    sessions: &SessionKeys,
    refresh_token: &str,
) -> Result<Session, AppError> {
    let cred = credential(db).await?;
    let known = cred.refresh_token_hash.is_some_and(|h| h == sha256_hex(refresh_token));
    if !known || cred.refresh_expires_at.is_none_or(|e| e <= Utc::now()) {
        return Err(AppError::Unauthorized(
            "Invalid or expired refresh token".to_string(),
        ));
    }
    open_session(db, sessions, &cred.token_hash).await
}

/// A session of the credential stored as `token_hash`, refused if it was replaced meanwhile.
async fn open_session(
    db: &PgPool,
    sessions: &SessionKeys,
    token_hash: &str,
) -> Result<Session, AppError> {
    let domain = &sessions.global_domain;
    let session_token = sessions
        .of(token_hash)
        .issue(
            "operator",
            None,
            domain,
            TokenType::ResolverAdminSession,
            true,
            domain,
            SESSION_TTL_SECS,
        )
        .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let refresh_token = random_token();
    let expires_at = Utc::now() + Duration::days(REFRESH_TTL_DAYS);
    if !repository::set_admin_refresh(db, token_hash, &sha256_hex(&refresh_token), expires_at).await? {
        return Err(replaced());
    }
    Ok(Session {
        session_token,
        refresh_token,
        expires_in_secs: SESSION_TTL_SECS,
    })
}
