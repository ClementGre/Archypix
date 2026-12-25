//! Fixed-window rate limiting backed by Redis.
//!
//! [`check_categorized`] increments a per-bucket counter and rejects with `429 Too Many Requests` once
//! it exceeds `max` within `window_secs`; [`check_without_counting`] only reads it. The window is fixed
//! (the counter's TTL is set only on the first hit), so the limit resets after the window elapses
//! rather than sliding forever under sustained load. A bucket is an opaque `category:id` string.

use crate::infra::redis::{Cache, RedisKey};
use archypix_common::error::AppError;
use chrono::Utc;

/// Rate-limit categories tracked for the admin observability surface (feature 28 §9.2).
pub mod category {
    pub const LOGIN: &str = "login";
    pub const REGISTER: &str = "register";
    pub const PUBLIC_UPLOAD: &str = "public_upload";
    pub const FEDERATION: &str = "federation";
    pub const PRESIGN: &str = "presign";

    /// Every category, for the admin timeline.
    pub const ALL: [&str; 5] = [LOGIN, REGISTER, PUBLIC_UPLOAD, FEDERATION, PRESIGN];
}

/// Count one hit on `bucket` and refuse once it exceeds `max` within `window_secs`.
pub async fn check_categorized(
    cache: &dyn Cache,
    category: &str,
    bucket: &str,
    max: u64,
    window_secs: u64,
    retention_secs: u64,
) -> Result<(), AppError> {
    let count = cache
        .incr_ex(RedisKey::RateLimit(bucket), window_secs)
        .await;
    admit(cache, category, bucket, count, max, retention_secs).await
}

/// Refuse when one more hit on `bucket` would exceed `max`, without counting one.
pub async fn check_without_counting(
    cache: &dyn Cache,
    category: &str,
    bucket: &str,
    max: u64,
    retention_secs: u64,
) -> Result<(), AppError> {
    let next = cache
        .get_count(RedisKey::RateLimit(bucket))
        .await
        .map(|count| count.saturating_add(1));
    admit(cache, category, bucket, next, max, retention_secs).await
}

/// Reject a `count` above `max`, recording the rejection for the admin "Rate limiting" tab
/// (feature 28 §9.2). Fails open on a cache error: a Redis outage must not lock everyone out.
async fn admit(
    cache: &dyn Cache,
    category: &str,
    bucket: &str,
    count: Result<u64, AppError>,
    max: u64,
    retention_secs: u64,
) -> Result<(), AppError> {
    let count = match count {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(bucket, error = ?e, "rate limiter unavailable — failing open");
            return Ok(());
        }
    };
    if count <= max {
        return Ok(());
    }
    tracing::warn!(bucket, count, max, "rate limit exceeded");
    record_rejection(cache, category, retention_secs).await;
    Err(AppError::TooManyRequests(
        "Too many requests. Please slow down and try again later".to_string(),
    ))
}

/// Count one rejection in the current-minute bucket for `category` (aggregated so a flood stays
/// bounded). Best-effort.
async fn record_rejection(cache: &dyn Cache, category: &str, retention_secs: u64) {
    let minute = Utc::now().timestamp() / 60;
    let _ = cache
        .incr_ex(RedisKey::RateLimitEvent(category, minute), retention_secs)
        .await;
}
