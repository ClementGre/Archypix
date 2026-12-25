use crate::domain::user::User;
use crate::infra::redis::{Cache, RedisKey};
use crate::infra::s3::{self, Storage};
use crate::infra::settings::{self, keys};
use crate::repository::auth::{CredentialRepository, RefreshTokenRepository};
use crate::repository::picture::PictureRepository;
use crate::repository::user::UserRepository;
use crate::repository::user_storage::UserStorageRepository;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_common::settings::Settings;
use sqlx::PgPool;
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

/// Create a user. `initial_quota_bytes` seeds the storage quota (feature 22 §2.8) — the
/// resolver-supplied value or from settings; `None`/`Some(0)` leaves the
/// quota `NULL` (unlimited).
#[tracing::instrument(skip(db, password))]
pub async fn create_user(
    db: &PgPool,
    username: &str,
    email: &str,
    display_name: &str,
    password: &str,
    is_admin: bool,
    initial_quota_bytes: Option<i64>,
    invited_by: Option<&str>,
) -> Result<User, AppError> {
    if username.trim().is_empty()
        || !username
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(AppError::BadRequest(
            "Username must be non-empty and match [a-z0-9_]".to_string(),
        ));
    }
    crate::domain::validation::validate_email(email).map_err(AppError::BadRequest)?;
    let password_hash = policy_hash(password).await?;

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let user = UserRepository::create(
        &mut *tx,
        username,
        email,
        display_name,
        is_admin,
        invited_by,
    )
    .await?;
    CredentialRepository::upsert_password(&mut *tx, user.id, &password_hash).await?;
    if let Some(quota) = initial_quota_bytes.filter(|q| *q > 0) {
        UserStorageRepository::set_quota(&mut *tx, user.id, Some(quota)).await?;
    }
    tx.commit().await.map_err(map_sqlx_error)?;

    Ok(user)
}

/// Check `password` against the password policy and hash it.
pub(crate) async fn policy_hash(password: &str) -> Result<String, AppError> {
    crate::domain::validation::validate_password(password).map_err(AppError::BadRequest)?;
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
    let prefix = format!("{user_id}/");
    let staging = (settings.get(keys::S3_BUCKET_STAGING), s3::staging_prefix(user_id));
    for (bucket, prefix) in settings::content_buckets(settings).map(|b| (b, prefix.clone())).into_iter().chain([staging]) {
        if let Err(e) = storage.delete_prefix(&bucket, &prefix).await {
            tracing::warn!(%user_id, bucket, error = ?e, "delete_user: S3 cleanup failed");
        }
    }
    Ok(())
}
