//! Argon2 password hashing, off the async threads and a few at a time (feature 07 §2.15).

use crate::error::AppError;
use argon2::password_hash::{SaltString, rand_core::OsRng};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use std::sync::{Arc, LazyLock};
use tokio::sync::Semaphore;

/// One hash uses a full core and 19 MiB: more at once than there are cores only adds memory.
static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| {
    Arc::new(Semaphore::new(std::thread::available_parallelism().map_or(2, |n| n.get())))
});

static DUMMY_HASH: LazyLock<Result<String, String>> =
    LazyLock::new(|| hash_now("archypix-dummy-password-for-timing-equalization"));

fn hash_now(password: &str) -> Result<String, String> {
    Argon2::default()
        .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

async fn run<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, AppError> {
    let internal = |e: String| AppError::InternalServerError(format!("password hashing: {e}"));
    let slot = SLOTS.clone().acquire_owned().await.map_err(|e| internal(e.to_string()))?;
    tokio::task::spawn_blocking(move || {
        // Held by the work itself: a caller that goes away does not free the core.
        let _slot = slot;
        work()
    })
    .await
    .map_err(|e| internal(e.to_string()))?
    .map_err(internal)
}

/// Whether `value` is already a hash, for settings that take either form.
pub fn is_hash(value: &str) -> bool {
    value.starts_with("$argon2")
}

pub async fn hash(password: &str) -> Result<String, AppError> {
    let password = password.to_string();
    run(move || hash_now(&password)).await
}

/// Without a stored hash (unknown user) this takes as long as a wrong password, and is `false`.
pub async fn verify(password: &str, stored: Option<&str>) -> Result<bool, AppError> {
    let (password, stored) = (password.to_string(), stored.map(str::to_string));
    run(move || {
        let known = stored.is_some();
        let hash = match stored {
            Some(hash) => hash,
            None => DUMMY_HASH.clone()?,
        };
        let parsed = PasswordHash::new(&hash).map_err(|e| e.to_string())?;
        Ok(Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok() && known)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn verifies_only_the_hashed_password() {
        let stored = hash("right").await.unwrap();
        assert!(is_hash(&stored) && !is_hash("right"));
        assert!(verify("right", Some(&stored)).await.unwrap());
        assert!(!verify("wrong", Some(&stored)).await.unwrap());
        assert!(verify("right", Some("not a hash")).await.is_err());
        let dummy = "archypix-dummy-password-for-timing-equalization";
        assert!(!verify(dummy, None).await.unwrap());
    }

    /// On a single-threaded runtime, a hash on the async thread would hold the timer back.
    #[tokio::test]
    async fn hashing_leaves_the_async_thread_free() {
        let hashes = tokio::spawn(async {
            for _ in 0..4 {
                hash("password").await.unwrap();
            }
        });
        let mut ticks = 0;
        while !hashes.is_finished() {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            ticks += 1;
        }
        assert!(ticks > 4, "the runtime ran only {ticks} times during four hashes");
    }
}
