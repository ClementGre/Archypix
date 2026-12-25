//! In-process fixed-window rate limiting: the resolver is one process and has no Redis
//! (doc/features/43_self_hosting_hardening.md §4.5).

use archypix_common::error::AppError;
use moka::Expiry;
use moka::future::Cache;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Bounds memory; past it the least used counters are dropped.
const MAX_BUCKETS: u64 = 100_000;

struct Window {
    hits: AtomicU64,
    length: Duration,
}

struct WindowExpiry;

impl Expiry<String, Arc<Window>> for WindowExpiry {
    fn expire_after_create(&self, _: &String, window: &Arc<Window>, _: Instant) -> Option<Duration> {
        Some(window.length)
    }
}

#[derive(Clone)]
pub struct RateLimiter {
    windows: Cache<String, Arc<Window>>,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self {
            windows: Cache::builder()
                .max_capacity(MAX_BUCKETS)
                .expire_after(WindowExpiry)
                .build(),
        }
    }
}

impl RateLimiter {
    /// Count one hit on `bucket` and refuse once it exceeds `max` within `window_secs`.
    pub async fn check(&self, bucket: &str, max: u64, window_secs: u64) -> Result<(), AppError> {
        let window = self
            .windows
            .get_with_by_ref(bucket, async {
                Arc::new(Window {
                    hits: AtomicU64::new(0),
                    length: Duration::from_secs(window_secs),
                })
            })
            .await;
        let count = window.hits.fetch_add(1, Ordering::Relaxed) + 1;
        if count > max {
            tracing::warn!(bucket, count, max, "rate limit exceeded");
            return Err(AppError::TooManyRequests(
                "Too many requests. Please slow down and try again later".to_string(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn refuses_past_max_per_bucket() {
        let limiter = RateLimiter::default();
        for _ in 0..3 {
            assert!(limiter.check("a", 3, 60).await.is_ok());
        }
        assert!(matches!(limiter.check("a", 3, 60).await, Err(AppError::TooManyRequests(_))));
        assert!(limiter.check("b", 3, 60).await.is_ok());
        assert!(limiter.check("a", 5, 60).await.is_ok(), "max is read on every hit");
    }

    /// Hits inside the window, refused ones included, do not extend it.
    #[tokio::test]
    async fn window_is_fixed() {
        let limiter = RateLimiter::default();
        assert!(limiter.check("a", 1, 1).await.is_ok());
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(limiter.check("a", 1, 1).await.is_err());
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(limiter.check("a", 1, 1).await.is_ok());
    }
}
