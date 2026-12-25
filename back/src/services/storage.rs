//! Storage-quota enforcement & reporting (feature 22).
//!
//! Authoritative usage lives in Postgres (`user_storage`, trigger-maintained). Redis holds the fast
//! path: a cached mirror of the committed billed total plus the in-flight reservation counter.
//! Enforcement math on any byte-adding write is `committed + reserved + incoming ≤ quota`.

use crate::infra::redis::{Cache, RedisKey, storage_reservation_prefix};
use crate::infra::s3::{Kind, Storage, picture};
use crate::infra::settings::keys;
use crate::repository::picture::PictureRepository;
use crate::repository::user_storage::{UserStorage, UserStorageRepository};
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

/// Refuse to run on settings that name other buckets, or another layout (`S3_BUCKET` or separate buckets),
/// than those holding this server's pictures: none of a few of them is found there. A storage that does not
/// answer proves nothing.
pub async fn check_layout(
    db: &PgPool,
    storage: &dyn Storage,
    settings: &Settings,
) -> Result<(), AppError> {
    let mut missing = None;
    for (user_id, picture_id) in PictureRepository::some_owned(db, 20).await? {
        let at = picture(settings, Kind::Original, user_id, picture_id);
        match storage.prefix_usage(&at.bucket, &at.key).await {
            Ok(found) if found.object_count > 0 => return Ok(()),
            Ok(_) => missing = Some(at),
            Err(e) => {
                tracing::warn!(bucket = at.bucket, error = %e, "could not check where the pictures are");
                return Ok(());
            }
        }
    }
    let Some(at) = missing else { return Ok(()) };
    let reason = format!(
        "the pictures of this server are not in its storage (tried {}/{} among others). Were S3_BUCKET or \
         the S3_BUCKET_* settings changed? Put back what they were: a server that already has pictures \
         keeps the buckets it started with. If the files are really gone, set S3_ALLOW_MISSING_PICTURES=true",
        at.bucket, at.key
    );
    if settings.get(keys::S3_ALLOW_MISSING_PICTURES) {
        tracing::warn!("{reason} (it is)");
        return Ok(());
    }
    Err(AppError::InternalServerError(reason))
}

/// TTL of the cached `committed` mirror. Self-heals a mirror left stale by a background purge; write
/// points invalidate it explicitly, and the reconcile routine refreshes it daily.
const COMMITTED_TTL_SECS: u64 = 3600;

/// Cached billed total (`committed`), recomputing from Postgres on a cache miss.
async fn committed(cache: &dyn Cache, db: &PgPool, user_id: Uuid) -> Result<i64, AppError> {
    if let Some(v) = cache
        .get_str(RedisKey::StorageCommitted(user_id))
        .await
        .ok()
        .flatten()
        .and_then(|s| s.parse::<i64>().ok())
    {
        return Ok(v);
    }
    let total = UserStorageRepository::get(db, user_id)
        .await?
        .billed_total();
    let _ = cache
        .set_str_ex(
            RedisKey::StorageCommitted(user_id),
            &total.to_string(),
            COMMITTED_TTL_SECS,
        )
        .await;
    Ok(total)
}

/// Sum of the user's in-flight presigned-upload reservations.
async fn reserved(cache: &dyn Cache, user_id: Uuid) -> i64 {
    cache
        .sum_int_by_prefix(&storage_reservation_prefix(user_id))
        .await
        .unwrap_or(0)
}

/// Effective usage for a quota check: committed (cached mirror) + reserved (in-flight uploads).
pub async fn effective_usage(
    cache: &dyn Cache,
    db: &PgPool,
    user_id: Uuid,
) -> Result<i64, AppError> {
    Ok(committed(cache, db, user_id).await? + reserved(cache, user_id).await)
}

/// Whether `incoming` more bytes fit under the user's quota (unlimited ⇒ always fits). `incoming`
/// may be a net delta (WebDAV overwrite) or an absolute add.
pub async fn fits(
    cache: &dyn Cache,
    db: &PgPool,
    user_id: Uuid,
    incoming: i64,
) -> Result<bool, AppError> {
    Ok(available(cache, db, user_id).await?.is_none_or(|left| incoming.max(0) <= left))
}

/// Whether scratch bytes may be staged. One scratch file at a time always may, so that an application
/// saving through a temporary file can still replace a picture when the quota is full. `replaced` is the
/// size of the scratch file these bytes take the place of.
pub async fn fits_scratch(
    cache: &dyn Cache,
    db: &PgPool,
    user_id: Uuid,
    incoming: i64,
    replaced: i64,
) -> Result<bool, AppError> {
    Ok(reserved(cache, user_id).await <= replaced
        || fits(cache, db, user_id, incoming - replaced).await?)
}

/// Bytes left under the user's quota, negative when over it; `None` when unlimited.
pub async fn available(
    cache: &dyn Cache,
    db: &PgPool,
    user_id: Uuid,
) -> Result<Option<i64>, AppError> {
    match UserStorageRepository::get_quota(db, user_id).await? {
        Some(quota) if quota > 0 => {
            Ok(Some(quota.saturating_sub(effective_usage(cache, db, user_id).await?)))
        }
        _ => Ok(None), // unlimited
    }
}

/// Add a reservation sub-key for bytes not billed yet: an in-flight presigned upload (§5.2) or a WebDAV
/// scratch file. Auto-releases after `ttl_secs`.
pub async fn reserve(
    cache: &dyn Cache,
    user_id: Uuid,
    id: Uuid,
    bytes: i64,
    ttl_secs: u64,
) -> Result<(), AppError> {
    cache
        .set_str_ex(
            RedisKey::StorageReservation(user_id, id),
            &bytes.max(0).to_string(),
            ttl_secs,
        )
        .await
}

/// Release an upload reservation (on `complete_upload`, or on abort).
pub async fn release(cache: &dyn Cache, user_id: Uuid, picture_id: Uuid) {
    let _ = cache
        .del(RedisKey::StorageReservation(user_id, picture_id))
        .await;
}

/// Invalidate the cached committed mirror after a byte-adding commit; the next check recomputes.
pub async fn invalidate_committed(cache: &dyn Cache, user_id: Uuid) {
    let _ = cache.del(RedisKey::StorageCommitted(user_id)).await;
}

// ── Reporting (GET /me/storage, admin payloads) ─────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WarnLevel {
    Ok,
    Warn,
    Critical,
    Full,
}

/// Classify a usage ratio against the configured thresholds. Unlimited (`ratio = None`) is `Ok`.
pub fn warn_level(ratio: Option<f64>, settings: &Settings) -> WarnLevel {
    match ratio {
        None => WarnLevel::Ok,
        Some(r) if r >= 1.0 => WarnLevel::Full,
        Some(r) if r >= settings.get(keys::STORAGE_CRITICAL_RATIO) => WarnLevel::Critical,
        Some(r) if r >= settings.get(keys::STORAGE_WARN_RATIO) => WarnLevel::Warn,
        Some(_) => WarnLevel::Ok,
    }
}

/// The `GET /api/me/storage` payload (feature 22 §8.1).
#[derive(Debug, Serialize)]
pub struct StorageInfo {
    pub quota_bytes: Option<i64>,
    pub used_bytes: i64,
    pub available_bytes: Option<i64>,
    pub breakdown: UserStorage,
    pub reclaimable_trash_bytes: i64,
    pub usage_ratio: Option<f64>,
    pub warn_level: WarnLevel,
}

/// Build the storage report for a user. `used` is the authoritative billed total (read straight
/// from Postgres, not the cached mirror).
#[tracing::instrument(skip(db, settings), fields(user_id = %user_id))]
pub async fn storage_info(
    db: &PgPool,
    settings: &Settings,
    user_id: Uuid,
) -> Result<StorageInfo, AppError> {
    let breakdown = UserStorageRepository::get(db, user_id).await?;
    let quota_bytes = UserStorageRepository::get_quota(db, user_id).await?;
    let used_bytes = breakdown.billed_total();
    let reclaimable_trash_bytes = breakdown.reclaimable_trash_bytes();

    // A `0` quota means unlimited (matches `NULL`); only a positive quota constrains.
    let effective_quota = quota_bytes.filter(|q| *q > 0);
    let available_bytes = effective_quota.map(|q| (q - used_bytes).max(0));
    let usage_ratio = effective_quota.map(|q| used_bytes as f64 / q as f64);

    Ok(StorageInfo {
        quota_bytes: effective_quota,
        used_bytes,
        available_bytes,
        breakdown,
        reclaimable_trash_bytes,
        usage_ratio,
        warn_level: warn_level(usage_ratio, settings),
    })
}
