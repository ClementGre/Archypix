mod common;

use archypix_back::infra::crypto::JwtService;
use archypix_back::infra::settings::{keys, test_settings_with};
use archypix_back::services::auth;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use std::sync::Arc;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

fn test_jwt(settings: &Arc<Settings>) -> JwtService {
    JwtService::new(
        &settings.get(keys::JWT_SECRET),
        &settings.get(keys::BACK_DOMAIN),
    )
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn login_correct_credentials_returns_tokens(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let tokens = auth::login(&db, &cache, &jwt, &settings, "alice", "secret123")
        .await
        .expect("login should succeed");

    assert!(!tokens.access_token.is_empty());
    assert!(!tokens.refresh_token.is_empty());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn login_wrong_password_is_rejected(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let result = auth::login(&db, &cache, &jwt, &settings, "alice", "wrong_password").await;
    assert!(result.is_err());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn login_unknown_user_is_rejected(db: PgPool) {
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let result = auth::login(&db, &cache, &jwt, &settings, "nobody", "any").await;
    assert!(result.is_err());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn login_is_rate_limited_per_username(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "2")]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    // First two (wrong) attempts are allowed through to credential verification → Unauthorized.
    for _ in 0..2 {
        let r = auth::login(&db, &cache, &jwt, &settings, "alice", "wrong").await;
        assert!(matches!(r, Err(AppError::Unauthorized(_))));
    }
    // The third attempt is throttled before any verification → TooManyRequests, even with the
    // correct password.
    let r = auth::login(&db, &cache, &jwt, &settings, "alice", "secret123").await;
    assert!(
        matches!(r, Err(AppError::TooManyRequests(_))),
        "third attempt must be rate limited even with the correct password"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn refresh_rotates_token(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let first = auth::login(&db, &cache, &jwt, &settings, "alice", "secret123")
        .await
        .unwrap();

    let second = auth::refresh(&db, &jwt, &settings, &first.refresh_token)
        .await
        .expect("refresh should succeed");

    assert_ne!(
        first.refresh_token, second.refresh_token,
        "token must rotate"
    );
    assert!(!second.access_token.is_empty());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn refresh_old_token_after_rotation_is_rejected(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let first = auth::login(&db, &cache, &jwt, &settings, "alice", "secret123")
        .await
        .unwrap();

    // Use refresh token once
    auth::refresh(&db, &jwt, &settings, &first.refresh_token)
        .await
        .unwrap();

    // Reusing the old token must fail
    let result = auth::refresh(&db, &jwt, &settings, &first.refresh_token).await;
    assert!(result.is_err(), "revoked token must be rejected");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn logout_specific_token_revokes_it(db: PgPool) {
    let user_id = common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let tokens = auth::login(&db, &cache, &jwt, &settings, "alice", "secret123")
        .await
        .unwrap();

    auth::logout(&db, Some(user_id), Some(&tokens.refresh_token))
        .await
        .unwrap();

    let result = auth::refresh(&db, &jwt, &settings, &tokens.refresh_token).await;
    assert!(result.is_err(), "logged-out token must be rejected");
}

/// The daily sweep drops expired and revoked refresh tokens and keeps the live one.
#[sqlx::test(migrator = "MIGRATOR")]
async fn unusable_refresh_tokens_are_pruned(db: PgPool) {
    use archypix_back::repository::auth::RefreshTokenRepository;
    use chrono::{Duration, Utc};
    let user = common::seed_user(&db, "alice", "pass").await;
    let live = RefreshTokenRepository::create(&db, user, "live", Utc::now() + Duration::days(1)).await.unwrap();
    RefreshTokenRepository::create(&db, user, "expired", Utc::now() - Duration::days(1)).await.unwrap();
    let revoked = RefreshTokenRepository::create(&db, user, "revoked", Utc::now() + Duration::days(1)).await.unwrap();
    RefreshTokenRepository::revoke(&db, revoked.id).await.unwrap();

    assert_eq!(RefreshTokenRepository::delete_unusable(&db).await.unwrap(), 2);
    assert_eq!(RefreshTokenRepository::find_valid(&db, "live").await.unwrap().map(|t| t.id), Some(live.id));
}

async fn alice(db: &PgPool) -> archypix_back::domain::user::User {
    let id = common::seed_user(db, "alice", "secret123").await;
    archypix_back::repository::user::UserRepository::find_by_id(db, id).await.unwrap().unwrap()
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_rejects_a_wrong_current_password(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());

    let r = auth::change_password(&db, &cache, &jwt, &settings, &user, "wrong", "brand-new-pw").await;
    assert!(matches!(r, Err(AppError::Forbidden(_))));
    auth::login(&db, &cache, &jwt, &settings, "alice", "secret123").await.expect("password unchanged");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_enforces_the_policy(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());

    let r = auth::change_password(&db, &cache, &jwt, &settings, &user, "secret123", "short").await;
    assert!(matches!(r, Err(AppError::BadRequest(_))));
}

/// Success: the new password logs in, the old one no longer does, and every older session ends.
#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_revokes_other_sessions(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    let other = auth::login(&db, &cache, &jwt, &settings, "alice", "secret123").await.unwrap();

    let fresh = auth::change_password(&db, &cache, &jwt, &settings, &user, "secret123", "brand-new-pw")
        .await
        .expect("change should succeed");

    assert!(auth::refresh(&db, &jwt, &settings, &other.refresh_token).await.is_err());
    auth::refresh(&db, &jwt, &settings, &fresh.refresh_token).await.expect("fresh session lives");
    assert!(auth::login(&db, &cache, &jwt, &settings, "alice", "secret123").await.is_err());
    auth::login(&db, &cache, &jwt, &settings, "alice", "brand-new-pw").await.expect("new password");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_shares_the_login_rate_limit(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "1")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());

    assert!(auth::login(&db, &cache, &jwt, &settings, "alice", "wrong").await.is_err());
    let r = auth::change_password(&db, &cache, &jwt, &settings, &user, "secret123", "brand-new-pw").await;
    assert!(matches!(r, Err(AppError::TooManyRequests(_))));
}

/// The HTTP route returns a fresh token pair.
#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_endpoint_returns_tokens(db: PgPool) {
    let user = alice(&db).await;
    let api = common::Api::new(&db, "alice", user.id);
    let body = serde_json::json!({ "current_password": "secret123", "new_password": "brand-new-pw" });
    let (status, reply) = api.call("POST", "/me/password".into(), Some(body)).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{reply}");
    assert!(reply["access_token"].is_string() && reply["refresh_token"].is_string());
}

/// An admin sets a new password: it logs in, and the user's sessions end.
#[sqlx::test(migrator = "MIGRATOR")]
async fn admin_password_reset_revokes_sessions(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    let session = auth::login(&db, &cache, &jwt, &settings, "alice", "secret123").await.unwrap();
    let admin = common::Api::with(
        &db,
        &settings,
        common::federation::admin_jwt(&settings, "root", uuid::Uuid::new_v4()),
    );
    let path = format!("/api/admin/users/{}", user.id);

    let (status, _) = admin.request("PATCH", &path, Some(serde_json::json!({ "password": "short" }))).await;
    assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
    let (status, reply) = admin.request("PATCH", &path, Some(serde_json::json!({ "password": "reset-by-admin" }))).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{reply}");

    assert!(auth::refresh(&db, &jwt, &settings, &session.refresh_token).await.is_err());
    auth::login(&db, &cache, &jwt, &settings, "alice", "reset-by-admin").await.expect("new password");
}
