use crate::domain::auth::TokenType;
use crate::domain::user::User;
use crate::infra::crypto::{
    JwtService, generate_refresh_token, hash_refresh_token, verify_password, verify_password_dummy,
};
use crate::infra::ratelimit::{self, category::LOGIN};
use crate::infra::redis::Cache;
use crate::infra::settings::keys;
use crate::repository::auth::{CredentialRepository, RefreshTokenRepository};
use crate::repository::user::UserRepository;
use archypix_common::client_ip::ip_bucket;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use chrono::{Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::net::IpAddr;
use uuid::Uuid;

pub struct AuthTokens {
    pub access_token: String,
    pub refresh_token: String,
}

#[tracing::instrument(skip(db, cache, jwt, settings, password))]
pub async fn login(
    db: &PgPool,
    cache: &dyn Cache,
    jwt: &JwtService,
    settings: &Settings,
    client_ip: IpAddr,
    username: &str,
    password: &str,
) -> Result<AuthTokens, AppError> {
    let guesses = GuessLimit::new(cache, settings, username, client_ip);
    guesses.check().await?;

    let user = UserRepository::find_by_username(db, username).await?;
    let hash = match &user {
        Some(u) => CredentialRepository::get_password_hash(db, u.id).await?,
        None => None,
    };

    // Always run exactly one Argon2 verification: the response time does not reveal whether the username exists.
    let valid = match &hash {
        Some(h) => verify_password(password, h)?,
        None => {
            verify_password_dummy(password);
            false
        }
    };
    guesses.settle(valid).await?;

    match (user, valid) {
        (Some(user), true) => issue_tokens(db, jwt, settings, &user).await,
        _ => Err(AppError::Unauthorized("Invalid credentials".to_string())),
    }
}

/// Limits password guesses: failures are counted per (username, client IP) and per username, and login
/// and password change share the counters. See doc/features/43 §4.5.
struct GuessLimit<'a> {
    cache: &'a dyn Cache,
    /// Bucket and its maximum.
    buckets: [(String, u64); 2],
    window_secs: u64,
    retention_secs: u64,
}

impl<'a> GuessLimit<'a> {
    fn new(cache: &'a dyn Cache, settings: &Settings, username: &str, client_ip: IpAddr) -> Self {
        // Hashed: the name is unchecked input, of any length and possibly holding a separator.
        let user = hex::encode(Sha256::digest(username));
        let ip = ip_bucket(client_ip);
        Self {
            cache,
            buckets: [
                (format!("login:{user}:{ip}"), settings.get(keys::RATE_LIMIT_LOGIN_MAX)),
                (format!("login:{user}"), settings.get(keys::RATE_LIMIT_LOGIN_USER_MAX)),
            ],
            window_secs: settings.get(keys::RATE_LIMIT_LOGIN_WINDOW_SECS),
            retention_secs: settings.get(keys::RATE_LIMIT_EVENT_RETENTION_SECS),
        }
    }

    async fn check(&self) -> Result<(), AppError> {
        for (bucket, max) in &self.buckets {
            ratelimit::check_without_counting(
                self.cache, LOGIN, bucket, *max, self.retention_secs,
            )
            .await?;
        }
        Ok(())
    }

    /// Counts a failure, and refuses either outcome alike when concurrent guesses filled a bucket
    /// meanwhile: a burst gets no more answers than `max`.
    async fn settle(&self, valid: bool) -> Result<(), AppError> {
        if valid {
            return self.check().await;
        }
        let mut outcome = Ok(());
        for (bucket, max) in &self.buckets {
            let counted = ratelimit::check_categorized(
                self.cache, LOGIN, bucket, *max, self.window_secs, self.retention_secs,
            )
            .await;
            outcome = outcome.and(counted);
        }
        outcome
    }
}

/// Change the caller's password. Every refresh token is revoked (the access JWT names no session),
/// so the caller gets a fresh pair.
#[allow(clippy::too_many_arguments)]
#[tracing::instrument(skip_all, fields(user_id = %user.id))]
pub async fn change_password(
    db: &PgPool,
    cache: &dyn Cache,
    jwt: &JwtService,
    settings: &Settings,
    client_ip: IpAddr,
    user: &User,
    current_password: &str,
    new_password: &str,
) -> Result<AuthTokens, AppError> {
    let guesses = GuessLimit::new(cache, settings, &user.username, client_ip);
    guesses.check().await?;
    let valid = match CredentialRepository::get_password_hash(db, user.id).await? {
        Some(h) => verify_password(current_password, &h)?,
        None => false,
    };
    guesses.settle(valid).await?;
    if !valid {
        return Err(AppError::Forbidden("Current password is incorrect".to_string()));
    }
    super::users::set_password(db, user.id, new_password).await?;
    issue_tokens(db, jwt, settings, user).await
}

#[tracing::instrument(skip(db, jwt, settings, refresh_token_raw))]
pub async fn refresh(
    db: &PgPool,
    jwt: &JwtService,
    settings: &Settings,
    refresh_token_raw: &str,
) -> Result<AuthTokens, AppError> {
    let token_hash = hash_refresh_token(refresh_token_raw);
    let stored = RefreshTokenRepository::find_valid(db, &token_hash)
        .await?
        .ok_or_else(|| AppError::Unauthorized("Invalid refresh token".to_string()))?;

    RefreshTokenRepository::revoke(db, stored.id).await?;

    let user = UserRepository::find_by_id(db, stored.user_id)
        .await?
        .ok_or_else(|| AppError::Unauthorized("User not found".to_string()))?;

    issue_tokens(db, jwt, settings, &user).await
}

#[tracing::instrument(skip(db, refresh_token_raw), fields(user_id = ?user_id))]
pub async fn logout(
    db: &PgPool,
    user_id: Option<Uuid>,
    refresh_token_raw: Option<&str>,
) -> Result<(), AppError> {
    if let Some(raw) = refresh_token_raw {
        let hash = hash_refresh_token(raw);
        if let Some(stored) = RefreshTokenRepository::find_valid(db, &hash).await? {
            RefreshTokenRepository::revoke(db, stored.id).await?;
        }
    } else if let Some(uid) = user_id {
        RefreshTokenRepository::revoke_all_for_user(db, uid).await?;
    }
    Ok(())
}

async fn issue_tokens(
    db: &PgPool,
    jwt: &JwtService,
    settings: &Settings,
    user: &User,
) -> Result<AuthTokens, AppError> {
    let access_token = jwt.issue(
        &user.username,
        Some(user.id),
        &settings.get(keys::GLOBAL_DOMAIN),
        TokenType::User,
        user.is_admin,
        &settings.get(keys::BACK_DOMAIN),
        settings.get(keys::ACCESS_TOKEN_TTL_SECS),
    )?;

    let refresh_token_raw = generate_refresh_token();
    let refresh_hash = hash_refresh_token(&refresh_token_raw);
    let expires_at = Utc::now() + Duration::seconds(settings.get(keys::REFRESH_TOKEN_TTL_SECS));
    RefreshTokenRepository::create(db, user.id, &refresh_hash, expires_at).await?;

    Ok(AuthTokens {
        access_token,
        refresh_token: refresh_token_raw,
    })
}
