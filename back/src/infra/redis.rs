use crate::infra::settings;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use async_trait::async_trait;
use bb8_redis::{
    RedisConnectionManager, bb8,
    redis::{AsyncCommands, cmd, pipe},
};
use serde::{Serialize, de::DeserializeOwned};
use std::fmt;
use std::sync::Arc;
use tracing::info;
use uuid::Uuid;

/// Canonical Redis key definitions. Every key used anywhere in the codebase is listed here.
///
/// All variants hold only `Copy` types (`Uuid`, `&str`) so the enum itself is `Copy`.
#[derive(Copy, Clone)]
pub enum RedisKey<'a> {
    /// Transient upload session during the presigned-PUT window.
    UploadSession(Uuid),
    /// Cached presigned GET URL for a picture — covers owned, same-backend, and cross-instance.
    PictureUrl(Uuid, &'a str),
    /// Cached federation JWT for communicating with `global_domain`.
    FederationToken(&'a str),
    /// Pending federation-handshake nonce for an in-flight outbound auth request to
    /// `global_domain`. The grant callback must echo this nonce, otherwise it is rejected
    /// (prevents unsolicited grant injection / token-cache poisoning).
    FederationAuthNonce(&'a str),
    /// Fixed-window rate-limit counter. The string is an opaque `category:id` bucket
    /// (e.g. `register:1.2.3.4`).
    RateLimit(&'a str),
    /// Per-peer single-flight handshake lock (feature 28 §4.3). Held via `SET NX EX` while one
    /// cold request performs the `auth/request` handshake so a burst collapses to one.
    FederationRefreshLock(&'a str),
    /// Per-minute recent rate-limit-rejection counter (feature 28 §9.2). `(category, minute_epoch)`;
    /// aggregated so a flood stays bounded. Surfaced in the admin "Rate limiting" tab.
    RateLimitEvent(&'a str, i64),
    /// Cached backend domain for `username@global_domain`.
    FederationBackend(&'a str, &'a str),
    /// Long-lived fallback copy of a resolved backend URL (feature 28 §4.5), served when the resolver
    /// itself is unreachable so a resolver blip is non-fatal for already-known peers.
    FederationBackendStale(&'a str, &'a str),
    /// Cached local user UUID for a given username.
    UserByUsername(&'a str),
    /// Cached instance-wide admin analytics (short TTL).
    AdminStats,
    /// Cached per-user admin analytics (short TTL).
    AdminUserStats(Uuid),
    /// Cached enriched tag tree — one JSON blob per user, short TTL plus explicit bust
    /// (34_tag_metadata.md §4). Never holds the `with_sources` provenance.
    TagTree(Uuid),
    /// Cached WebDAV auth resolution, keyed by the SHA-256 of the presented token
    /// (so the plaintext token is never a Redis key). See 06_webdav.md §3.3.
    WebdavToken(&'a str),
    /// OS-junk sidecar files (`.DS_Store`, `._*`, …) echoed back in listings but never ingested
    /// as pictures. Keyed by `(hierarchy_id, parent_path)`; value is a map of name → stored bytes
    /// (06_webdav.md §11).
    WebdavSidecar(Uuid, &'a str),
    /// Atomic-save ("safe-save") scratch artifacts staged under `parent_path`: temp directories and
    /// files a client writes then renames over the target. Keyed by `(hierarchy_id, parent_path)`;
    /// value holds the staged sub-directory names + files (bytes live in the staging bucket) until a
    /// terminal MOVE promotes them (08_webdav_issues.md §1).
    WebdavStaging(Uuid, &'a str),
    /// Files a `drop` inbox received recently, listed so a client can verify its upload. Keyed by
    /// `(hierarchy_id, node_id)`; value is a map of name → picture (feature 39 §7).
    WebdavRecentDrop(Uuid, &'a str),
    /// Cached mirror of `user_storage.billed_total` — the storage-quota fast path (feature 22 §5.2).
    StorageCommitted(Uuid),
    /// One in-flight presigned-upload reservation (declared size), keyed by `(user_id, picture_id)`.
    /// The set of live sub-keys under a user sums to `storage:reserved:{user}` (feature 22 §5.2).
    StorageReservation(Uuid, Uuid),
    /// Cached per-user S3 storage-audit result (admin, feature 22 §8.3). Short TTL.
    StorageAudit(Uuid),
}

impl<'a> RedisKey<'a> {
    pub fn build(&self) -> String {
        match self {
            Self::UploadSession(id) => format!("upload:{id}"),
            Self::PictureUrl(id, variant) => format!("presign:{id}:{variant}"),
            Self::FederationToken(domain) => format!("federation:token:{domain}"),
            Self::FederationAuthNonce(domain) => format!("federation:authnonce:{domain}"),
            Self::FederationRefreshLock(domain) => format!("federation:refreshlock:{domain}"),
            Self::RateLimit(bucket) => format!("ratelimit:{bucket}"),
            Self::RateLimitEvent(category, minute) => {
                format!("ratelimit:event:{category}:{minute}")
            }
            Self::FederationBackend(u, d) => format!("federation:backend:{u}@{d}"),
            Self::FederationBackendStale(u, d) => format!("federation:backendstale:{u}@{d}"),
            Self::UserByUsername(username) => format!("user:username:{username}"),
            Self::AdminStats => "admin:stats:instance".to_string(),
            Self::AdminUserStats(id) => format!("admin:stats:user:{id}"),
            Self::TagTree(id) => format!("tags:tree:{id}"),
            Self::WebdavToken(hash) => format!("webdav:token:{hash}"),
            Self::WebdavSidecar(h, parent) => format!("webdav:sidecar:{h}:{parent}"),
            Self::WebdavStaging(h, parent) => format!("webdav:staging:{h}:{parent}"),
            Self::WebdavRecentDrop(h, node) => format!("webdav:recentdrop:{h}:{node}"),
            Self::StorageCommitted(id) => format!("storage:committed:{id}"),
            Self::StorageReservation(user, pic) => format!("storage:reserved:{user}:{pic}"),
            Self::StorageAudit(id) => format!("storage:audit:{id}"),
        }
    }
}

/// Redis key prefix matching every in-flight upload reservation of `user_id`
/// (`storage:reserved:{user}:*`). Used to sum the reserved bytes on the quota hot path.
pub fn storage_reservation_prefix(user_id: Uuid) -> String {
    format!("storage:reserved:{user_id}:")
}

impl<'a> fmt::Display for RedisKey<'a> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.build())
    }
}

// ── Cache trait ───────────────────────────────────────────────────────────────

/// Abstraction over the cache layer. Implemented by `RedisClient` in production
/// and `InMemoryCache` in tests.
///
/// Note: generic helpers (`cache_get_json`, `cache_set_json_ex`) are free functions
/// in this module rather than trait methods, because generic methods prevent the
/// trait from being used as `dyn Cache`.
#[async_trait]
pub trait Cache: Send + Sync {
    async fn get_str(&self, key: RedisKey<'_>) -> Result<Option<String>, AppError>;
    async fn set_str_ex(
        &self,
        key: RedisKey<'_>,
        value: &str,
        ttl_secs: u64,
    ) -> Result<(), AppError>;
    async fn del(&self, key: RedisKey<'_>) -> Result<(), AppError>;
    /// Atomic `SET key value NX EX ttl`: sets the key only if absent, with an expiry. Returns
    /// `true` when the caller acquired it (key was absent). Used for the per-peer single-flight
    /// handshake lock (feature 28 §4.3). A cache error returns `Ok(true)` so the handshake still
    /// proceeds (availability over dedup).
    async fn set_str_nx_ex(
        &self,
        key: RedisKey<'_>,
        value: &str,
        ttl_secs: u64,
    ) -> Result<bool, AppError>;
    /// Return all keys matching a glob-style pattern. Admin/diagnostic use only.
    async fn scan_keys(&self, pattern: &str) -> Result<Vec<String>, AppError>;
    /// Atomically increment a counter key and return the new value. On the first increment
    /// (the value becomes 1) the key is given `ttl_secs` to live — implementing a fixed-window
    /// counter that resets after the window. The expiry is set only on creation, so a sustained
    /// burst cannot keep extending the window. Used by the rate limiter (`infra::ratelimit`).
    async fn incr_ex(&self, key: RedisKey<'_>, ttl_secs: u64) -> Result<u64, AppError>;
    /// Read a counter written by [`Cache::incr_ex`]; zero when absent.
    async fn get_count(&self, key: RedisKey<'_>) -> Result<u64, AppError> {
        Ok(self
            .get_str(key)
            .await?
            .and_then(|count| count.parse().ok())
            .unwrap_or(0))
    }
    /// Sum the integer values of every key whose name starts with `prefix`. Non-integer or missing
    /// values count as zero. Used to total a user's in-flight storage reservations (feature 22 §5.2).
    async fn sum_int_by_prefix(&self, prefix: &str) -> Result<i64, AppError>;
}

// ── JSON helpers (free functions to preserve dyn-compatibility) ───────────────

pub async fn cache_get_json<T: DeserializeOwned>(
    cache: &dyn Cache,
    key: RedisKey<'_>,
) -> Result<Option<T>, AppError> {
    cache
        .get_str(key)
        .await?
        .map(|s| {
            serde_json::from_str::<T>(&s).map_err(|e| AppError::InternalServerError(e.to_string()))
        })
        .transpose()
}

pub async fn cache_set_json_ex<T: Serialize>(
    cache: &dyn Cache,
    key: RedisKey<'_>,
    value: &T,
    ttl_secs: u64,
) -> Result<(), AppError> {
    let json =
        serde_json::to_string(value).map_err(|e| AppError::InternalServerError(e.to_string()))?;
    cache.set_str_ex(key, &json, ttl_secs).await
}

// ── RedisClient ───────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct RedisClient {
    pool: bb8::Pool<RedisConnectionManager>,
}

#[async_trait]
impl Cache for RedisClient {
    async fn get_str(&self, key: RedisKey<'_>) -> Result<Option<String>, AppError> {
        let k = key.build();
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        conn.get(&k)
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))
    }

    async fn set_str_ex(
        &self,
        key: RedisKey<'_>,
        value: &str,
        ttl_secs: u64,
    ) -> Result<(), AppError> {
        let k = key.build();
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        let _: () = conn
            .set_ex(&k, value, ttl_secs)
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        Ok(())
    }

    async fn del(&self, key: RedisKey<'_>) -> Result<(), AppError> {
        let k = key.build();
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        let _: () = conn
            .del(&k)
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        Ok(())
    }

    async fn set_str_nx_ex(
        &self,
        key: RedisKey<'_>,
        value: &str,
        ttl_secs: u64,
    ) -> Result<bool, AppError> {
        let k = key.build();
        let mut conn = match self.pool.get().await {
            Ok(c) => c,
            // Fail-open: proceed with the handshake rather than deadlock on a Redis outage.
            Err(e) => {
                tracing::warn!(error = ?e, "single-flight lock unavailable — proceeding");
                return Ok(true);
            }
        };
        let acquired: bool = cmd("SET")
            .arg(&k)
            .arg(value)
            .arg("NX")
            .arg("EX")
            .arg(ttl_secs)
            .query_async::<Option<String>>(&mut *conn)
            .await
            .map(|r| r.is_some())
            .unwrap_or(true);
        Ok(acquired)
    }

    async fn scan_keys(&self, pattern: &str) -> Result<Vec<String>, AppError> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        conn.keys::<_, Vec<String>>(pattern)
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))
    }

    async fn incr_ex(&self, key: RedisKey<'_>, ttl_secs: u64) -> Result<u64, AppError> {
        let k = key.build();
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        // One transaction: a counter left without its TTL would lock the bucket out for good.
        let (count,): (u64,) = pipe()
            .atomic()
            .cmd("SET")
            .arg(&k)
            .arg(0)
            .arg("EX")
            .arg(ttl_secs.max(1))
            .arg("NX")
            .ignore()
            .incr(&k, 1)
            .query_async(&mut *conn)
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        Ok(count)
    }

    async fn sum_int_by_prefix(&self, prefix: &str) -> Result<i64, AppError> {
        let mut conn = self
            .pool
            .get()
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        let keys: Vec<String> = conn
            .keys(format!("{prefix}*"))
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        if keys.is_empty() {
            return Ok(0);
        }
        let values: Vec<Option<String>> = conn
            .mget(&keys)
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?;
        Ok(values
            .into_iter()
            .filter_map(|v| v.and_then(|s| s.parse::<i64>().ok()))
            .sum())
    }
}

/// A [`Cache`] that stores nothing, for in-crate unit tests that only need a cache to pass along.
/// Integration tests use `tests/common::InMemoryCache` instead, which actually remembers.
#[cfg(test)]
pub struct NoopCache;

#[cfg(test)]
#[async_trait]
impl Cache for NoopCache {
    async fn get_str(&self, _key: RedisKey<'_>) -> Result<Option<String>, AppError> {
        Ok(None)
    }
    async fn set_str_ex(&self, _: RedisKey<'_>, _: &str, _: u64) -> Result<(), AppError> {
        Ok(())
    }
    async fn del(&self, _key: RedisKey<'_>) -> Result<(), AppError> {
        Ok(())
    }
    async fn set_str_nx_ex(&self, _: RedisKey<'_>, _: &str, _: u64) -> Result<bool, AppError> {
        Ok(true)
    }
    async fn scan_keys(&self, _pattern: &str) -> Result<Vec<String>, AppError> {
        Ok(vec![])
    }
    async fn incr_ex(&self, _key: RedisKey<'_>, _ttl_secs: u64) -> Result<u64, AppError> {
        Ok(1)
    }
    async fn sum_int_by_prefix(&self, _prefix: &str) -> Result<i64, AppError> {
        Ok(0)
    }
}

pub async fn connect(settings: &Arc<Settings>) -> anyhow::Result<RedisClient> {
    info!(
        "Connecting to Redis: {}",
        settings::redis_url_masked(&settings)
    );
    let manager = RedisConnectionManager::new(settings::redis_url(&settings))?;
    let pool = bb8::Pool::builder()
        .connection_timeout(std::time::Duration::from_secs(5))
        .build(manager)
        .await?;
    {
        let mut conn = pool.get().await?;
        let reply: String = cmd("PING").query_async(&mut *conn).await?;
        assert_eq!("PONG", reply);
    }
    info!("Connected to Redis");
    Ok(RedisClient { pool })
}
