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
    async fn window(&self, bucket: &str, window_secs: u64) -> Arc<Window> {
        let new = async {
            Arc::new(Window { hits: AtomicU64::new(0), length: Duration::from_secs(window_secs) })
        };
        self.windows.get_with_by_ref(bucket, new).await
    }

    /// Count one hit on `bucket` and refuse once it exceeds `max` within `window_secs`.
    pub async fn check(&self, bucket: &str, max: u64, window_secs: u64) -> Result<(), AppError> {
        let window = self.window(bucket, window_secs).await;
        admit(bucket, window.hits.fetch_add(1, Ordering::Relaxed) + 1, max)
    }

    /// Run `guess`, refusing it once `bucket` holds `max` failures. Only `Unauthorized` counts as one.
    /// Checked again afterwards, whatever the outcome: a burst gets no more answers than `max`.
    pub async fn guess<T>(
        &self,
        bucket: &str,
        max: u64,
        window_secs: u64,
        guess: impl Future<Output = Result<T, AppError>>,
    ) -> Result<T, AppError> {
        let failures = async || {
            self.windows.get(bucket).await.map_or(0, |w| w.hits.load(Ordering::Relaxed))
        };
        admit(bucket, failures().await + 1, max)?;
        let outcome = guess.await;
        if matches!(outcome, Err(AppError::Unauthorized(_))) {
            self.check(bucket, max, window_secs).await?;
        } else {
            admit(bucket, failures().await + 1, max)?;
        }
        outcome
    }
}

fn admit(bucket: &str, count: u64, max: u64) -> Result<(), AppError> {
    if count <= max {
        return Ok(());
    }
    tracing::warn!(bucket, count, max, "rate limit exceeded");
    Err(AppError::TooManyRequests(
        "Too many requests. Please slow down and try again later".to_string(),
    ))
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

    #[tokio::test]
    async fn counts_only_wrong_guesses() {
        let limiter = RateLimiter::default();
        let guess = async |right: bool| {
            let outcome = async move {
                right.then_some(()).ok_or(AppError::Unauthorized("wrong".to_string()))
            };
            limiter.guess("a", 2, 60, outcome).await
        };
        for _ in 0..5 {
            assert!(guess(true).await.is_ok());
        }
        assert!(matches!(guess(false).await, Err(AppError::Unauthorized(_))));
        assert!(guess(true).await.is_ok());
        assert!(matches!(guess(false).await, Err(AppError::Unauthorized(_))));
        assert!(matches!(guess(true).await, Err(AppError::TooManyRequests(_))));
    }

    /// Sent together, they all pass the first check.
    #[tokio::test]
    async fn a_burst_of_guesses_gets_max_answers() {
        let limiter = RateLimiter::default();
        let gate = tokio::sync::Barrier::new(6);
        let guess = async || {
            let outcome = async {
                gate.wait().await;
                Err::<(), _>(AppError::Unauthorized("wrong".to_string()))
            };
            limiter.guess("a", 2, 60, outcome).await
        };
        let all = tokio::join!(guess(), guess(), guess(), guess(), guess(), guess());
        let all = [all.0, all.1, all.2, all.3, all.4, all.5];
        let answered = all.iter().filter(|r| matches!(r, Err(AppError::Unauthorized(_)))).count();
        assert_eq!(answered, 2);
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
