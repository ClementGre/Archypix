use crate::domain::user::User;
use crate::domain::validation;
use crate::infra::redis::{Cache, RedisKey};
use crate::infra::s3::{self, Storage};
use crate::infra::settings::keys;
use crate::repository::auth::{CredentialRepository, RefreshTokenRepository};
use crate::repository::invite::InviteRepository;
use crate::repository::picture::PictureRepository;
use crate::repository::user::UserRepository;
use crate::repository::user_storage::UserStorageRepository;
use crate::services::{setup, starter};
use crate::state::AppState;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_common::registration::{RegistrationError, RegistrationMode, authorize_registration};
use archypix_common::settings::Settings;
use chrono::Utc;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

/// Cache-aside lookup: returns the local UUID for `username@instance` if that user lives
/// on this backend, or `None` if they are remote.
///
/// `instance` is the user's global domain. If it differs from `config.get(setting_keys::GLOBAL_DOMAIN)` the
/// user is definitively remote and `None` is returned immediately.
///
/// Within the same global domain the lookup falls through to a cache-aside DB query.
/// A negative result (user not on this backend) is cached under the sentinel `"none"` to
/// avoid repeated DB hits when listing pictures owned by a remote user on the same domain.
#[tracing::instrument(skip(cache, db, settings))]
pub async fn find_local_user_id(
    cache: &dyn Cache,
    db: &PgPool,
    settings: &Settings,
    username: &str,
    instance: &str,
) -> Result<Option<Uuid>, AppError> {
    if instance != settings.get(keys::GLOBAL_DOMAIN) {
        return Ok(None);
    }

    const NEGATIVE: &str = "none";
    let key = RedisKey::UserByUsername(username);

    if let Some(cached) = cache.get_str(key).await.ok().flatten() {
        return Ok(if cached == NEGATIVE {
            None
        } else {
            cached.parse::<Uuid>().ok()
        });
    }

    let found = UserRepository::find_by_username(db, username).await?;
    let value = found
        .as_ref()
        .map_or_else(|| NEGATIVE.to_string(), |u| u.id.to_string());
    let _ = cache
        .set_str_ex(
            key,
            &value,
            settings.get(keys::FEDERATION_BACKEND_CACHE_TTL_SECS),
        )
        .await;

    Ok(found.map(|u| u.id))
}

/// An account to create.
#[derive(Clone, Copy, Default)]
pub struct NewUser<'a> {
    pub username: &'a str,
    pub email: &'a str,
    pub display_name: &'a str,
    pub password: &'a str,
    pub is_admin: bool,
    /// Storage quota (feature 22 §2.8); `None`/`Some(0)`: unlimited.
    pub quota_bytes: Option<i64>,
    pub invited_by: Option<&'a str>,
    /// Refuse with [`gone`] when this backend already has a user (feature 43 §5.2).
    pub first_user_only: bool,
}

impl NewUser<'_> {
    pub fn validate(&self) -> Result<(), AppError> {
        let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        if self.username.is_empty() || !self.username.chars().all(allowed) {
            return Err(AppError::BadRequest(
                "Username must be non-empty and match [a-z0-9_]".to_string(),
            ));
        }
        validation::validate_email(self.email).map_err(AppError::BadRequest)?;
        validation::validate_password(self.password).map_err(AppError::BadRequest)
    }
}

/// The answer to a setup link that no longer works.
pub fn gone() -> AppError {
    AppError::Custom(410, serde_json::json!({ "error": "This setup link no longer works" }))
}

#[tracing::instrument(skip_all, fields(username = %new.username, is_admin = new.is_admin))]
pub async fn create_user(db: &PgPool, new: NewUser<'_>) -> Result<User, AppError> {
    new.validate()?;
    let password_hash = policy_hash(new.password).await?;

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    if new.first_user_only {
        UserRepository::lock_table(&mut *tx).await?;
        if UserRepository::any(&mut *tx).await? {
            return Err(gone());
        }
    }
    let user = insert(&mut tx, new, &password_hash).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(user)
}

/// Create the account of someone who registers. The invite is used in the same transaction: a signup that
/// fails leaves it as it was.
#[tracing::instrument(skip_all, fields(username = %new.username))]
pub async fn register(
    db: &PgPool,
    mode: RegistrationMode,
    invite_code: Option<&str>,
    new: NewUser<'_>,
) -> Result<User, AppError> {
    new.validate()?;
    let code = invite_code.map(str::trim).filter(|c| !c.is_empty());
    let invite = match code {
        Some(code) => InviteRepository::find(db, code).await?,
        None => None,
    };
    let refused = |e: RegistrationError| AppError::BadRequest(e.to_string());
    let invite = authorize_registration(mode, invite.as_ref(), code.is_some(), Utc::now())
        .map_err(refused)?;
    let password_hash = policy_hash(new.password).await?;

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let used = match invite {
        Some(invite) => InviteRepository::redeem(&mut *tx, &invite.code).await?,
        None => None,
    };
    if used.is_none() && mode.requires_invite() {
        return Err(refused(RegistrationError::InviteExhausted)); // taken by another signup meanwhile
    }
    let new = NewUser { invited_by: used.as_ref().and_then(|i| i.created_by.as_deref()), ..new };
    let user = insert(&mut tx, new, &password_hash).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(user)
}

/// What follows every new account: the setup link ends and the starter pack is seeded.
pub async fn welcome(state: &AppState, user_id: Uuid) {
    setup::account_exists(state).await;
    starter::seed_new_user(state, user_id).await;
}

async fn insert(
    tx: &mut Transaction<'_, Postgres>,
    new: NewUser<'_>,
    password_hash: &str,
) -> Result<User, AppError> {
    let user = UserRepository::create(
        &mut **tx,
        new.username,
        new.email,
        new.display_name,
        new.is_admin,
        new.invited_by,
    )
    .await?;
    CredentialRepository::upsert_password(&mut **tx, user.id, password_hash).await?;
    if let Some(quota) = new.quota_bytes.filter(|q| *q > 0) {
        UserStorageRepository::set_quota(&mut **tx, user.id, Some(quota)).await?;
    }
    Ok(user)
}

/// Check `password` against the password policy and hash it.
pub(crate) async fn policy_hash(password: &str) -> Result<String, AppError> {
    validation::validate_password(password).map_err(AppError::BadRequest)?;
    archypix_common::password::hash(password).await
}

/// Replace a user's password and revoke every refresh token they hold (all sessions end).
#[tracing::instrument(skip(db, password))]
pub async fn set_password(db: &PgPool, user_id: Uuid, password: &str) -> Result<(), AppError> {
    let password_hash = policy_hash(password).await?;
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    CredentialRepository::upsert_password(&mut *tx, user_id, &password_hash).await?;
    RefreshTokenRepository::revoke_all_for_user(&mut *tx, user_id).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    tracing::info!("password set, sessions revoked");
    Ok(())
}

/// Delete a user and every object they own in S3; the rows cascade (pictures, tags, counters…).
#[tracing::instrument(skip(db, cache, storage, settings))]
pub async fn delete_user(
    db: &PgPool,
    cache: &dyn Cache,
    storage: &dyn Storage,
    settings: &Settings,
    user_id: Uuid,
) -> Result<(), AppError> {
    let user = UserRepository::find_by_id(db, user_id)
        .await?
        .ok_or(AppError::NotFound)?;
    // Pictures first: their storage triggers write the user's counters, which must still exist.
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    PictureRepository::hard_delete_all_of_user(&mut *tx, user_id).await?;
    UserRepository::delete(&mut *tx, user_id).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    // `find_local_user_id` caches the name → id mapping.
    let _ = cache.del(RedisKey::UserByUsername(&user.username)).await;
    // Bytes last: a failed transaction keeps the user whole; leftovers only cost storage.
    let owned = s3::Kind::ALL.map(|kind| kind.of_user(settings, user_id));
    for s3::Location { bucket, key } in owned.into_iter().chain([s3::uploads_of_user(settings, user_id)]) {
        if let Err(e) = storage.delete_prefix(&bucket, &key).await {
            tracing::warn!(%user_id, bucket, error = ?e, "delete_user: S3 cleanup failed");
        }
    }
    Ok(())
}
