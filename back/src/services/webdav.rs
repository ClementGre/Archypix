//! WebDAV Basic-auth resolution (06_webdav.md §3.3).
//!
//! A WebDAV client presents `Authorization: Basic base64(username:token)`. The token is the
//! per-hierarchy secret; it alone is authoritative. It is checked against the database on every request,
//! so a rotated token or a disabled or deleted hierarchy is refused at once.

use crate::domain::hierarchy::slugify;
use crate::infra::crypto;
use crate::infra::settings::keys;
use crate::repository::hierarchy::{HierarchyRepository, WebdavMount};
use crate::state::AppState;
use archypix_common::error::AppError;

/// Resolve a Basic-auth `(username, token)` pair and the mount `slug` to the hierarchy it opens. Fails
/// closed (`Unauthorized`) on any mismatch or when the hierarchy is disabled.
#[tracing::instrument(skip(state, token))]
pub async fn authenticate(
    state: &AppState,
    username: &str,
    token: &str,
    slug: &str,
) -> Result<WebdavMount, AppError> {
    let mounts = HierarchyRepository::list_webdav_mounts(&state.db, &local_username(username)).await?;
    let secret = state.settings.get(keys::JWT_SECRET);
    // Several hierarchies may slugify alike (usually one).
    for mount in mounts.into_iter().filter(|m| slugify(&m.name) == slug) {
        // Unreadable since JWT_SECRET changed: opening its settings page issues another.
        let Ok(stored) = crypto::decrypt_webdav_token(&secret, &mount.token_enc) else {
            continue;
        };
        if constant_time_eq(stored.as_bytes(), token.as_bytes()) {
            return Ok(mount);
        }
    }
    Err(AppError::Unauthorized("invalid WebDAV credentials".into()))
}

/// Extract the local username from a Basic-auth username field, tolerating `@user`,
/// `user@domain`, and `user:instance` forms.
fn local_username(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('@');
    trimmed
        .split(['@', ':'])
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_username_forms() {
        assert_eq!(local_username("@alice"), "alice");
        assert_eq!(local_username("alice@example.com"), "alice");
        assert_eq!(local_username("alice:example.com"), "alice");
        assert_eq!(local_username("alice"), "alice");
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }
}
