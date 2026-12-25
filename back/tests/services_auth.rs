mod common;

use archypix_back::infra::crypto::JwtService;
use archypix_back::infra::settings::{keys, test_settings_with};
use archypix_back::services::auth;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

/// The client address when a test does not care.
const IP: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));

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

    let tokens = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123")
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

    let result = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "wrong_password").await;
    assert!(result.is_err());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn login_unknown_user_is_rejected(db: PgPool) {
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let result = auth::login(&db, &cache, &jwt, &settings, IP, "nobody", "any").await;
    assert!(result.is_err());
}

/// Failures throttle one (user, address) pair, right password included; the user can still log in from
/// elsewhere, and other users from the same address.
#[sqlx::test(migrator = "MIGRATOR")]
async fn failed_logins_are_limited_per_username_and_ip(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    common::seed_user(&db, "bob", "secret456").await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "2")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());

    for _ in 0..2 {
        let r = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "wrong").await;
        assert!(matches!(r, Err(AppError::Unauthorized(_))));
    }
    let r = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123").await;
    assert!(matches!(r, Err(AppError::TooManyRequests(_))));

    let elsewhere = "198.51.100.7".parse().unwrap();
    auth::login(&db, &cache, &jwt, &settings, elsewhere, "alice", "secret123").await.expect("another address");
    auth::login(&db, &cache, &jwt, &settings, IP, "bob", "secret456").await.expect("another user");
}

/// A /64 is one client.
#[sqlx::test(migrator = "MIGRATOR")]
async fn failed_logins_are_limited_per_ipv6_prefix(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "2")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    for (ip, throttled) in [("2001:db8::1", false), ("2001:db8::2", false), ("2001:db8::3", true)] {
        let r = auth::login(&db, &cache, &jwt, &settings, ip.parse().unwrap(), "alice", "wrong").await;
        assert_eq!(matches!(r, Err(AppError::TooManyRequests(_))), throttled, "{ip}");
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn successful_logins_never_throttle(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "2"), ("RATE_LIMIT_LOGIN_USER_MAX", "2")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    for _ in 0..5 {
        auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123").await.expect("costs nothing");
    }
}

/// Guesses from many addresses trip the per-username limit, for every address.
#[sqlx::test(migrator = "MIGRATOR")]
async fn failed_logins_are_limited_per_username(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "2"), ("RATE_LIMIT_LOGIN_USER_MAX", "3")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    for i in 1..=3 {
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, i));
        let r = auth::login(&db, &cache, &jwt, &settings, ip, "alice", "wrong").await;
        assert!(matches!(r, Err(AppError::Unauthorized(_))));
    }
    let r = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123").await;
    assert!(matches!(r, Err(AppError::TooManyRequests(_))));
}

/// The answers are the same, `429` included, whether or not the username exists.
#[sqlx::test(migrator = "MIGRATOR")]
async fn throttling_does_not_reveal_whether_a_username_exists(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "2")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    for _ in 0..4 {
        let known = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "wrong").await.err().unwrap();
        let unknown = auth::login(&db, &cache, &jwt, &settings, IP, "nobody", "wrong").await.err().unwrap();
        assert_eq!(known.to_string(), unknown.to_string());
    }
}

/// Guesses sent together all pass the first check: past the limit none may learn its outcome.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_burst_of_guesses_gets_no_more_answers_than_the_limit(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "2")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    let guesses = (0..8).map(|_| auth::login(&db, &cache, &jwt, &settings, IP, "alice", "wrong"));
    let answered = futures_util::future::join_all(guesses)
        .await
        .into_iter()
        .filter(|r| matches!(r, Err(AppError::Unauthorized(_))))
        .count();
    assert_eq!(answered, 2);
}

/// Over HTTP: behind a trusted proxy each forwarded client has its own registration limit; without the
/// setting the header is ignored.
#[sqlx::test(migrator = "MIGRATOR")]
async fn registration_limit_follows_the_client_ip(db: PgPool) {
    for (trusted, expected) in [("127.0.0.1", 200), ("", 429)] {
        let settings = test_settings_with(&[
            ("USE_RESOLVER", "false"),
            ("RATE_LIMIT_REGISTER_MAX", "1"),
            ("STARTER_PACK", ""),
            ("TRUSTED_PROXIES", trusted),
        ]);
        let (addr, _, _) = common::federation::spawn_backend(db.clone(), settings).await;
        let register = async |name: String, client: &str| {
            reqwest::Client::new()
                .post(format!("http://{addr}/api/public/register"))
                .header("X-Forwarded-For", client)
                .json(&serde_json::json!({
                    "username": name, "email": format!("{name}@test.com"),
                    "display_name": name, "password": "secret123",
                }))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        };
        let prefix = if trusted.is_empty() { "p" } else { "t" };
        assert_eq!(register(format!("{prefix}1"), "198.51.100.1").await, 200);
        assert_eq!(register(format!("{prefix}2"), "1.1.1.1, 198.51.100.1").await, 429);
        assert_eq!(register(format!("{prefix}3"), "198.51.100.2").await, expected);
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn refresh_rotates_token(db: PgPool) {
    common::seed_user(&db, "alice", "secret123").await;
    let settings = test_settings_with(&[]);
    let jwt = test_jwt(&settings);
    let cache = common::InMemoryCache::new();

    let first = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123")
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

    let first = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123")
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

    let tokens = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123")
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

    let r = auth::change_password(&db, &cache, &jwt, &settings, IP, &user, "wrong", "brand-new-pw").await;
    assert!(matches!(r, Err(AppError::Forbidden(_))));
    auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123").await.expect("password unchanged");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_enforces_the_policy(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());

    let r = auth::change_password(&db, &cache, &jwt, &settings, IP, &user, "secret123", "short").await;
    assert!(matches!(r, Err(AppError::BadRequest(_))));
}

/// Success: the new password logs in, the old one no longer does, and every older session ends.
#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_revokes_other_sessions(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());
    let other = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123").await.unwrap();

    let fresh = auth::change_password(&db, &cache, &jwt, &settings, IP, &user, "secret123", "brand-new-pw")
        .await
        .expect("change should succeed");

    assert!(auth::refresh(&db, &jwt, &settings, &other.refresh_token).await.is_err());
    auth::refresh(&db, &jwt, &settings, &fresh.refresh_token).await.expect("fresh session lives");
    assert!(auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123").await.is_err());
    auth::login(&db, &cache, &jwt, &settings, IP, "alice", "brand-new-pw").await.expect("new password");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn change_password_shares_the_login_rate_limit(db: PgPool) {
    let user = alice(&db).await;
    let settings = test_settings_with(&[("RATE_LIMIT_LOGIN_MAX", "1")]);
    let (jwt, cache) = (test_jwt(&settings), common::InMemoryCache::new());

    assert!(auth::login(&db, &cache, &jwt, &settings, IP, "alice", "wrong").await.is_err());
    let r = auth::change_password(&db, &cache, &jwt, &settings, IP, &user, "secret123", "brand-new-pw").await;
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
    let session = auth::login(&db, &cache, &jwt, &settings, IP, "alice", "secret123").await.unwrap();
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
    auth::login(&db, &cache, &jwt, &settings, IP, "alice", "reset-by-admin").await.expect("new password");
}

/// The provisioning routes take this backend's own delegation token; the secret it shares with the
/// resolver is also held by every other backend of the fleet.
#[sqlx::test(migrator = "MIGRATOR")]
async fn provisioning_refuses_the_shared_resolver_secret(db: PgPool) {
    use archypix_back::domain::auth::TokenType;
    use tower::ServiceExt;
    let shared = "a_shared_resolver_secret_long_enough_for_hs256";
    let settings = archypix_back::infra::settings::test_settings_with(&[
        ("USE_RESOLVER", "true"),
        ("RESOLVER_JWT_SECRET", shared),
    ]);
    common::seed_user(&db, "alice", "pw").await;
    let state = common::test_app_state(db, &settings);
    let delegation = state.resolver.mint_delegation_token().unwrap();
    let app = archypix_back::api::routes(settings.clone()).with_state(state);
    let get = async |token: String| {
        let req = axum::http::Request::get("/api/resolver/users/alice")
            .header("Authorization", format!("Bearer {token}"))
            .body(axum::body::Body::empty())
            .unwrap();
        app.clone().oneshot(req).await.unwrap().status().as_u16()
    };
    let aud = settings.get(keys::BACK_DOMAIN);
    let other = JwtService::new(shared, "other-backend.test");
    for kind in [TokenType::Resolver, TokenType::ResolverDelegation] {
        let token = other.issue("x", None, "test.com", kind, true, &aud, 300).unwrap();
        assert_eq!(get(token).await, 401);
    }
    assert_eq!(get(delegation).await, 200);
}
