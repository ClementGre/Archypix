//! Resolver integration tests (feature 23 §14). Exercise the fleet-admin control plane against a
//! real Postgres (ephemeral DB per test via `#[sqlx::test]`): heartbeat/reachability, stale-prune,
//! selection strategies + pin-delta + capacity gates, registration modes + invite atomicity,
//! operator credential, the layered settings engine, and the delegation-replay client's
//! unreachable-backend behaviour.

use archypix_common::auth::{JwtService, TokenType};
use archypix_common::error::AppError;
use archypix_common::registration::RegistrationMode;
use archypix_resolver::config::{self, SelectionStrategy, setting_keys as sk};
use archypix_resolver::repository;
use archypix_resolver::services::{operator, registration, selection};
use chrono::{Duration, Utc};
use sqlx::PgPool;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

// ── Helpers ──────────────────────────────────────────────────────────────────────

/// Seed a fully-specified backend row (bypassing the heartbeat), for selection/capacity tests.
#[allow(clippy::too_many_arguments)]
async fn seed_backend(
    db: &PgPool,
    domain: &str,
    reachable: bool,
    accepting: bool,
    user_count: i64,
    picture_count: i64,
    storage_bytes: i64,
    max_users: Option<i64>,
) {
    sqlx::query!(
        "INSERT INTO backends
           (back_domain, use_https, internal_url, reachable, accepting_registrations,
            user_count, picture_count, storage_bytes, max_users)
         VALUES ($1, false, $2, $3, $4, $5, $6, $7, $8)",
        domain,
        format!("http://{domain}"),
        reachable,
        accepting,
        user_count,
        picture_count,
        storage_bytes,
        max_users,
    )
        .execute(db)
        .await
        .unwrap();
}

fn cfg(overrides: &[(&str, &str)]) -> archypix_resolver::config::Config {
    config::test_settings_with(overrides)
}

// ── Heartbeat & reachability (§3.2, §7.3, §8.3) ────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn heartbeat_unknown_backend_returns_false(db: PgPool) {
    let stored = repository::record_heartbeat(
        &db,
        "ghost.example.com",
        "tok",
        Utc::now(),
        1,
        2,
        3,
        true,
        "1.0",
    )
        .await
        .unwrap();
    assert!(
        !stored,
        "a heartbeat for an unregistered backend is ignored"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn heartbeat_stores_metrics_and_marks_reachable(db: PgPool) {
    repository::upsert_backend(&db, "b1.example.com", false, "http://b1", None)
        .await
        .unwrap();
    let before = repository::get_backend(&db, "b1.example.com")
        .await
        .unwrap()
        .unwrap();
    assert!(
        !before.reachable,
        "a freshly self-registered backend starts unreachable"
    );

    let expires = Utc::now() + Duration::seconds(360);
    let stored = repository::record_heartbeat(
        &db,
        "b1.example.com",
        "deleg-tok",
        expires,
        10,
        20,
        30,
        true,
        "1.2.3",
    )
        .await
        .unwrap();
    assert!(stored);

    let after = repository::get_backend(&db, "b1.example.com")
        .await
        .unwrap()
        .unwrap();
    assert!(after.reachable);
    assert_eq!(after.delegation_token.as_deref(), Some("deleg-tok"));
    assert_eq!(
        (after.user_count, after.picture_count, after.storage_bytes),
        (10, 20, 30)
    );
    assert_eq!(after.version.as_deref(), Some("1.2.3"));
}

/// A backend that moves is unreachable until its next heartbeat; the token for the old address goes
/// nowhere, signups included.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_changed_address_waits_for_a_new_delegation_token(db: PgPool) {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    let new_home = axum::Router::new().fallback(move |headers: axum::http::HeaderMap| {
        let auth = headers.get("authorization").map(|v| v.to_str().unwrap().to_string());
        log.lock().unwrap().push(auth.unwrap_or_default());
        async { axum::Json(serde_json::json!([])) }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let new_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, new_home).await });

    let domain = "b1.example.com";
    let config = cfg(&[]);
    let backends = archypix_resolver::clients::BackendClient::new(db.clone());
    let register = async |https: bool, url: &str| {
        repository::upsert_backend(&db, domain, https, url, None).await.unwrap()
    };
    let heartbeat = async |token: &str| {
        let expires = Utc::now() + Duration::seconds(360);
        repository::record_heartbeat(&db, domain, token, expires, 1, 2, 3, true, "1").await.unwrap()
    };
    let usable = async || {
        let b = repository::get_backend(&db, domain).await.unwrap().unwrap();
        b.reachable && b.delegation_token.is_some()
    };

    register(false, "http://old").await;
    heartbeat("old-token").await;
    register(false, "http://old").await;
    assert!(usable().await, "a restart at the same address keeps the token");

    register(false, &new_url).await;
    assert!(!usable().await);
    assert!(matches!(
        backends.get_json(domain, "/api/admin/users").await,
        Err(AppError::ServiceUnavailable(_))
    ));
    assert!(matches!(
        backends.register_user(domain, &serde_json::json!({})).await,
        archypix_resolver::clients::backend::Signup::Refused(AppError::ServiceUnavailable(_))
    ));
    assert!(selection::pick_backend(&db, &config, None).await.is_err());
    assert!(seen.lock().unwrap().is_empty());

    heartbeat("new-token").await;
    backends.get_json(domain, "/api/admin/users").await.unwrap();
    assert_eq!(*seen.lock().unwrap(), ["Bearer new-token"]);
    assert_eq!(selection::pick_backend(&db, &config, None).await.unwrap().back_domain, domain);

    register(true, &new_url).await;
    assert!(!usable().await, "the scheme is part of the address");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn stale_prune_flips_reachability_only_when_expired(db: PgPool) {
    // Fresh token → stays reachable.
    repository::upsert_backend(&db, "fresh.example.com", false, "http://fresh", None)
        .await
        .unwrap();
    repository::record_heartbeat(
        &db,
        "fresh.example.com",
        "t",
        Utc::now() + Duration::seconds(360),
        0,
        0,
        0,
        true,
        "1",
    )
        .await
        .unwrap();
    // Expired token → gets pruned.
    repository::upsert_backend(&db, "stale.example.com", false, "http://stale", None)
        .await
        .unwrap();
    repository::record_heartbeat(
        &db,
        "stale.example.com",
        "t",
        Utc::now() - Duration::seconds(1),
        0,
        0,
        0,
        true,
        "1",
    )
        .await
        .unwrap();

    let pruned = repository::prune_stale(&db).await.unwrap();
    assert_eq!(pruned, 1, "only the expired backend is pruned");
    assert!(
        repository::get_backend(&db, "fresh.example.com")
            .await
            .unwrap()
            .unwrap()
            .reachable
    );
    assert!(
        !repository::get_backend(&db, "stale.example.com")
            .await
            .unwrap()
            .unwrap()
            .reachable
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn fleet_totals_sum_across_backends(db: PgPool) {
    seed_backend(&db, "a.example.com", true, true, 5, 50, 500, None).await;
    seed_backend(&db, "b.example.com", true, true, 3, 30, 300, None).await;
    let (u, p, s) = repository::fleet_totals(&db).await.unwrap();
    assert_eq!((u, p, s), (8, 80, 800));
}

// ── Selection strategies (§7) ─────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn selection_all_ineligible_returns_503(db: PgPool) {
    seed_backend(&db, "unreach.example.com", false, true, 0, 0, 0, None).await; // unreachable
    seed_backend(&db, "closed.example.com", true, false, 0, 0, 0, None).await; // not accepting
    seed_backend(&db, "full.example.com", true, true, 5, 0, 0, Some(5)).await; // at capacity
    let err = selection::pick_backend(&db, &cfg(&[]), None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::ServiceUnavailable(_)));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn selection_least_users_picks_min(db: PgPool) {
    seed_backend(&db, "big.example.com", true, true, 100, 0, 0, None).await;
    seed_backend(&db, "small.example.com", true, true, 2, 0, 0, None).await;
    let chosen = selection::pick_backend(&db, &cfg(&[]), None).await.unwrap();
    assert_eq!(chosen.back_domain, "small.example.com");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn selection_least_pictures_and_storage(db: PgPool) {
    seed_backend(&db, "few-pics.example.com", true, true, 99, 10, 9999, None).await;
    seed_backend(&db, "many-pics.example.com", true, true, 1, 100, 1, None).await;

    let by_pics =
        selection::pick_backend(&db, &cfg(&[("SELECTION_STRATEGY", "least_pictures")]), None)
            .await
            .unwrap();
    assert_eq!(by_pics.back_domain, "few-pics.example.com");

    let by_storage =
        selection::pick_backend(&db, &cfg(&[("SELECTION_STRATEGY", "least_storage")]), None)
            .await
            .unwrap();
    assert_eq!(by_storage.back_domain, "many-pics.example.com");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn selection_pin_delta_boundary(db: PgPool) {
    // pinned has 1000 pics, best-other has 900 → Δ = 100.
    seed_backend(&db, "pinned.example.com", true, true, 0, 1000, 0, None).await;
    seed_backend(&db, "best.example.com", true, true, 0, 900, 0, None).await;

    // Δ == importance ⇒ honour the pin.
    let at_boundary = selection::pick_backend(
        &db,
        &cfg(&[
            ("SELECTION_STRATEGY", "least_pictures"),
            ("PIN_IMPORTANCE", "100"),
        ]),
        Some("pinned.example.com"),
    )
        .await
        .unwrap();
    assert_eq!(at_boundary.back_domain, "pinned.example.com");

    // Δ > importance ⇒ pick the metric-best instead.
    let over = selection::pick_backend(
        &db,
        &cfg(&[
            ("SELECTION_STRATEGY", "least_pictures"),
            ("PIN_IMPORTANCE", "99"),
        ]),
        Some("pinned.example.com"),
    )
        .await
        .unwrap();
    assert_eq!(over.back_domain, "best.example.com");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn selection_pin_never_beats_capacity(db: PgPool) {
    // The pinned backend is full → ineligible → never chosen even at max importance.
    seed_backend(&db, "pinned-full.example.com", true, true, 5, 0, 0, Some(5)).await;
    seed_backend(&db, "open.example.com", true, true, 1, 0, 0, None).await;
    let chosen = selection::pick_backend(
        &db,
        &cfg(&[
            ("SELECTION_STRATEGY", "least_users"),
            ("PIN_IMPORTANCE", "1000000"),
        ]),
        Some("pinned-full.example.com"),
    )
        .await
        .unwrap();
    assert_eq!(chosen.back_domain, "open.example.com");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn selection_round_robin_cycles_and_honours_importance(db: PgPool) {
    seed_backend(&db, "rr-a.example.com", true, true, 0, 0, 0, None).await;
    seed_backend(&db, "rr-b.example.com", true, true, 0, 0, 0, None).await;

    // Both never-selected → first pick touches one; second pick must choose the other.
    let c = cfg(&[("SELECTION_STRATEGY", "round_robin")]);
    let first = selection::pick_backend(&db, &c, None)
        .await
        .unwrap()
        .back_domain;
    let second = selection::pick_backend(&db, &c, None)
        .await
        .unwrap()
        .back_domain;
    assert_ne!(
        first, second,
        "round-robin advances to the least-recently-selected backend"
    );

    // importance ≥ 1 ⇒ follow the pin regardless of the cursor.
    let pinned = selection::pick_backend(
        &db,
        &cfg(&[
            ("SELECTION_STRATEGY", "round_robin"),
            ("PIN_IMPORTANCE", "1"),
        ]),
        Some("rr-a.example.com"),
    )
        .await
        .unwrap();
    assert_eq!(pinned.back_domain, "rr-a.example.com");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn selection_static_uses_configured_backend(db: PgPool) {
    seed_backend(&db, "s1.example.com", true, true, 1, 0, 0, None).await;
    seed_backend(&db, "s2.example.com", true, true, 100, 0, 0, None).await;
    let chosen = selection::pick_backend(
        &db,
        &cfg(&[
            ("SELECTION_STRATEGY", "static"),
            ("STATIC_BACKEND", "s2.example.com"),
        ]),
        None,
    )
        .await
        .unwrap();
    assert_eq!(
        chosen.back_domain, "s2.example.com",
        "static ignores metrics, uses the pinned backend"
    );
}

// ── Registration modes + invite atomicity (§6) ─────────────────────────────────────

async fn authorize(
    db: &PgPool,
    c: &config::Config,
    code: Option<&str>,
) -> Result<Option<archypix_common::registration::Invite>, AppError> {
    let invite = registration::check(db, c, code).await?;
    registration::redeem(db, c, invite.as_ref()).await
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn registration_open_ignores_absent_and_invalid_code(db: PgPool) {
    let c = cfg(&[]);
    assert!(authorize(&db, &c, None).await.unwrap().is_none());
    // Unknown code in Open mode is ignored (not an error).
    assert!(authorize(&db, &c, Some("nope")).await.unwrap().is_none());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn registration_invite_mode_requires_valid_code(db: PgPool) {
    let c = cfg(&[("REGISTRATION_MODE", "invite")]);
    // No code → rejected.
    assert!(matches!(
        authorize(&db, &c, None).await,
        Err(AppError::BadRequest(_))
    ));
    // Unknown code → rejected.
    assert!(matches!(
        authorize(&db, &c, Some("ghost")).await,
        Err(AppError::BadRequest(_))
    ));

    // A valid invite is redeemed; its created_by becomes invited_by; instance_pin steers placement.
    repository::create_invite(
        &db,
        "good",
        Some(3),
        None,
        Some("alice"),
        Some("pinned.example.com"),
    )
        .await
        .unwrap();
    let invite = authorize(&db, &c, Some("good")).await.unwrap().unwrap();
    assert_eq!(invite.created_by.as_deref(), Some("alice"));
    assert_eq!(invite.instance_pin.as_deref(), Some("pinned.example.com"));
    // Use count incremented.
    assert_eq!(
        repository::get_invite(&db, "good")
            .await
            .unwrap()
            .unwrap()
            .uses,
        1
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn registration_invite_max_uses_is_atomic(db: PgPool) {
    let c = cfg(&[("REGISTRATION_MODE", "invite")]);
    repository::create_invite(&db, "one", Some(1), None, Some("alice"), None)
        .await
        .unwrap();
    // First redemption succeeds.
    assert!(authorize(&db, &c, Some("one")).await.is_ok());
    // Second exceeds max_uses → rejected.
    assert!(matches!(
        authorize(&db, &c, Some("one")).await,
        Err(AppError::BadRequest(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn registration_invite_expiry_rejected(db: PgPool) {
    let c = cfg(&[("REGISTRATION_MODE", "invite")]);
    repository::create_invite(
        &db,
        "old",
        None,
        Some(Utc::now() - Duration::seconds(1)),
        Some("alice"),
        None,
    )
        .await
        .unwrap();
    assert!(matches!(
        authorize(&db, &c, Some("old")).await,
        Err(AppError::BadRequest(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn invite_cleanup_removes_expired_and_exhausted(db: PgPool) {
    repository::create_invite(&db, "live", Some(5), None, Some("a"), None)
        .await
        .unwrap();
    repository::create_invite(
        &db,
        "expired",
        None,
        Some(Utc::now() - Duration::hours(1)),
        Some("a"),
        None,
    )
        .await
        .unwrap();
    repository::create_invite(&db, "spent", Some(1), None, Some("a"), None)
        .await
        .unwrap();
    repository::redeem_invite(&db, "spent").await.unwrap();

    let removed = repository::cleanup_invites(&db).await.unwrap();
    assert_eq!(removed, 2);
    assert!(repository::get_invite(&db, "live").await.unwrap().is_some());
    assert!(
        repository::get_invite(&db, "expired")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        repository::get_invite(&db, "spent")
            .await
            .unwrap()
            .is_none()
    );
}

// ── Operator credential (§5.1) ─────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn operator_seed_and_login(db: PgPool) {
    let c = cfg(&[("RESOLVER_ADMIN_TOKEN", "s3cret-operator-token")]);
    operator::ensure_seeded(&db, &c).await.unwrap();
    // Idempotent: a second seed is a no-op.
    operator::ensure_seeded(&db, &c).await.unwrap();

    let gd = c.get(sk::GLOBAL_DOMAIN);
    let keys = operator::SessionKeys::new(gd.clone());

    // Wrong token → Unauthorized.
    assert!(matches!(
        operator::login(&db, &keys, "wrong").await,
        Err(AppError::Unauthorized(_))
    ));

    // Correct token → a ResolverAdminSession JWT + a working refresh token.
    let session = operator::login(&db, &keys, "s3cret-operator-token")
        .await
        .unwrap();
    let current = keys.current(&db).await.unwrap();
    let claims = current.decode_any_issuer(&session.session_token, &gd).unwrap();
    assert_eq!(claims.token_type, TokenType::ResolverAdminSession);
    assert!(claims.is_admin);

    // Refresh rotates: the old refresh token no longer works after a new one is issued.
    let refreshed = operator::refresh(&db, &keys, &session.refresh_token)
        .await
        .unwrap();
    let _ = operator::refresh(&db, &keys, &refreshed.refresh_token)
        .await
        .unwrap();
    assert!(matches!(
        operator::refresh(&db, &keys, &session.refresh_token).await,
        Err(AppError::Unauthorized(_))
    ));
}

// ── Settings engine precedence (§4.2) ──────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn settings_env_locks_and_db_override_wins_when_unlocked(_db: PgPool) {
    // Unset → default.
    let base = cfg(&[("REGISTRATION_MODE", "")]);
    assert_eq!(base.get(sk::PIN_IMPORTANCE), 0);
    assert_eq!(base.get(sk::REGISTRATION_MODE), RegistrationMode::AdminInvite);

    // Env-set → locked. A PATCH (validate_override) is rejected before it can reach the DB.
    let locked = cfg(&[("SELECTION_STRATEGY", "least_pictures")]);
    assert!(locked.is_locked_str("selection_strategy"));
    assert_eq!(
        locked.get(sk::SELECTION_STRATEGY),
        SelectionStrategy::LeastPictures
    );
    assert!(
        locked
            .validate_override_str("selection_strategy", &serde_json::json!("least_users"))
            .is_err(),
        "an env-locked field rejects a DB override at PATCH time"
    );

    // Unlocked field → the override validates and, once persisted + reloaded, wins over the default.
    let unlocked = cfg(&[]);
    assert!(!unlocked.is_locked_str("pin_importance"));
    let coerced = unlocked
        .validate_override_str("pin_importance", &serde_json::json!(42))
        .unwrap();
    unlocked
        .reload(&std::collections::HashMap::from([(
            "pin_importance".to_string(),
            coerced,
        )]))
        .unwrap();
    assert_eq!(unlocked.get(sk::PIN_IMPORTANCE), 42);
}

// ── Delegation-replay client: unreachable backends (§3.2, §5.3) ─────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn backend_client_reports_unreachable(db: PgPool) {
    let client = archypix_resolver::clients::BackendClient::new(db.clone());

    // Unknown backend → NotFound.
    assert!(matches!(
        client.get_json("ghost.example.com", "/x").await,
        Err(AppError::NotFound)
    ));

    // Registered but never heartbeated (reachable=false, no delegation token) → 503.
    repository::upsert_backend(&db, "silent.example.com", false, "http://silent", None)
        .await
        .unwrap();
    assert!(matches!(
        client.get_json("silent.example.com", "/x").await,
        Err(AppError::ServiceUnavailable(_))
    ));
}

// ── Operator session signing key (§3.1) ─────────────────────────────────────────

/// Every backend holds the shared secret: it signs pushes, never an operator session.
#[sqlx::test(migrator = "MIGRATOR")]
async fn the_shared_secret_does_not_open_the_dashboard(db: PgPool) {
    use archypix_resolver::state::{AppState, RoutineRegistry};
    let c = cfg(&[("RESOLVER_ADMIN_TOKEN", "s3cret-operator-token")]);
    operator::ensure_seeded(&db, &c).await.unwrap();
    let gd = c.get(sk::GLOBAL_DOMAIN);
    let shared = JwtService::new(&c.get(sk::RESOLVER_JWT_SECRET), &gd);
    let state = AppState::new(db, c, RoutineRegistry::default());
    let base = serve(state).await;
    let http = reqwest::Client::new();
    let get = async |path: &str, token: &str| {
        http.get(format!("{base}{path}")).bearer_auth(token).send().await.unwrap().status()
    };
    let signed = |kind| shared.issue("operator", None, &gd, kind, true, &gd, 300).unwrap();
    let forged = signed(TokenType::ResolverAdminSession);
    assert_eq!(get("/resolver-admin/backends", &forged).await, 401);
    assert_eq!(get("/backends", &signed(TokenType::Resolver)).await, 200);

    let session: serde_json::Value = http
        .post(format!("{base}/resolver-admin/login"))
        .json(&serde_json::json!({ "token": "s3cret-operator-token" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = session["session_token"].as_str().unwrap();
    assert_eq!(get("/resolver-admin/backends", token).await, 200);
    assert_eq!(get("/backends", token).await, 401);
}

// ── Registration limit (feature 43 §4.5) ─────────────────────────────────────────

/// Behind a trusted proxy each forwarded client has its own limit; without the setting the header is
/// ignored. No backend is registered, so an admitted signup is refused later, for another reason.
#[sqlx::test(migrator = "MIGRATOR")]
async fn register_is_limited_per_client_ip(db: PgPool) {
    use archypix_resolver::state::{AppState, RoutineRegistry};
    for (trusted, other_client_throttled) in [("127.0.0.1", false), ("", true)] {
        let config = cfg(&[("RATE_LIMIT_REGISTER_MAX", "2"), ("TRUSTED_PROXIES", trusted)]);
        let state = AppState::new(db.clone(), config, RoutineRegistry::default());
        let base = serve(state).await;
        let throttled = async |client: &str| {
            reqwest::Client::new()
                .post(format!("{base}/public/register"))
                .header("X-Forwarded-For", client)
                .json(&serde_json::json!({
                    "username": "alice", "email": "alice@test.com",
                    "display_name": "Alice", "password": "secret123",
                }))
                .send()
                .await
                .unwrap()
                .status()
                == 429
        };
        assert!(!throttled("198.51.100.1").await);
        assert!(!throttled("198.51.100.1").await);
        assert!(throttled("1.1.1.1, 198.51.100.1").await);
        assert_eq!(throttled("198.51.100.2").await, other_client_throttled);
    }
}

/// Serve `state` as the binary does; the base URL of its API.
async fn serve(state: archypix_resolver::state::AppState) -> String {
    let app = archypix_resolver::api::routes(tower_http::cors::CorsLayer::new()).with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/archypix-resolver/api", listener.local_addr().unwrap());
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await });
    base
}

/// Wrong operator tokens are counted per client; right ones never are.
#[sqlx::test(migrator = "MIGRATOR")]
async fn wrong_operator_tokens_are_limited_per_client_ip(db: PgPool) {
    use archypix_resolver::state::{AppState, RoutineRegistry};
    let c = cfg(&[
        ("RESOLVER_ADMIN_TOKEN", "s3cret-operator-token"),
        ("RATE_LIMIT_LOGIN_MAX", "2"),
        ("TRUSTED_PROXIES", "127.0.0.1"),
    ]);
    operator::ensure_seeded(&db, &c).await.unwrap();
    let base = serve(AppState::new(db, c, RoutineRegistry::default())).await;
    let login = async |client: &str, token: &str| {
        reqwest::Client::new()
            .post(format!("{base}/resolver-admin/login"))
            .header("X-Forwarded-For", client)
            .json(&serde_json::json!({ "token": token }))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    let (a, b) = ("198.51.100.1", "198.51.100.2");
    for _ in 0..3 {
        assert_eq!(login(a, "s3cret-operator-token").await, 200);
    }
    assert_eq!(login(a, "wrong").await, 401);
    assert_eq!(login(a, "wrong").await, 401);
    assert_eq!(login(a, "s3cret-operator-token").await, 429);
    assert_eq!(login(b, "s3cret-operator-token").await, 200);
}

/// Without `RESOLVER_ADMIN_TOKEN` a restart keeps the credential and the sessions; with it, only a
/// different token replaces them.
#[sqlx::test(migrator = "MIGRATOR")]
async fn the_operator_token_survives_restarts(db: PgPool) {
    let start = async |env: &[(&str, &str)]| {
        operator::ensure_seeded(&db, &cfg(env)).await.unwrap();
        let cred = archypix_resolver::repository::get_admin(&db).await.unwrap().unwrap();
        (cred.token_hash, cred.refresh_token_hash.is_some())
    };
    let sign_in = async |hash: &str| {
        assert!(repository::set_admin_refresh(&db, hash, "refresh", Utc::now()).await.unwrap());
    };

    let (generated, _) = start(&[]).await;
    sign_in(&generated).await;
    assert_eq!(start(&[]).await, (generated.clone(), true));

    let env = [("RESOLVER_ADMIN_TOKEN", "s3cret-operator-token")];
    let (from_env, signed_in) = start(&env).await;
    assert!(from_env != generated && !signed_in);
    sign_in(&from_env).await;
    assert_eq!(start(&env).await, (from_env.clone(), true));
    let as_hash = [("RESOLVER_ADMIN_TOKEN", from_env.as_str())];
    assert_eq!(start(&as_hash).await, (from_env.clone(), true));
    assert_eq!(start(&[]).await, (from_env, true), "removing the variable keeps the token");
}

/// The current token is asked for, and nothing opened with it outlives it.
#[sqlx::test(migrator = "MIGRATOR")]
async fn the_operator_token_is_rotated_from_the_dashboard(db: PgPool) {
    use archypix_resolver::state::{AppState, RoutineRegistry};
    use serde_json::{Value, json};
    let post = async |base: &str, path: &str, bearer: &str, body: Value| {
        let url = format!("{base}/resolver-admin/{path}");
        let sent = reqwest::Client::new().post(url).bearer_auth(bearer).json(&body).send().await;
        let res = sent.unwrap();
        (res.status().as_u16(), res.json::<Value>().await.unwrap_or_default())
    };
    let opens = async |base: &str, session: &Value| {
        let url = format!("{base}/resolver-admin/backends");
        let bearer = session["session_token"].as_str().unwrap();
        let sent = reqwest::Client::new().get(url).bearer_auth(bearer).send().await;
        sent.unwrap().status().as_u16()
    };
    let refresh = |s: &Value| json!({ "refresh_token": s["refresh_token"] });
    let c = cfg(&[("RATE_LIMIT_LOGIN_MAX", "3")]);
    let first = operator::reset(&db, &c).await.unwrap();
    let base = serve(AppState::new(db.clone(), c.clone(), RoutineRegistry::default())).await;
    const ROTATE: &str = "operator-token/rotate";

    let (_, session) = post(&base, "login", "", json!({ "token": first })).await;
    let bearer = session["session_token"].as_str().unwrap();
    assert_eq!(post(&base, ROTATE, "forged", json!({ "current_token": first })).await.0, 401);
    assert_eq!(post(&base, ROTATE, bearer, json!({})).await.0, 422);
    assert_eq!(post(&base, ROTATE, bearer, json!({ "current_token": "wrong" })).await.0, 403);
    assert_eq!(opens(&base, &session).await, 200);
    let (status, rotated) = post(&base, ROTATE, bearer, json!({ "current_token": first })).await;
    assert_eq!(status, 200);
    assert_eq!(opens(&base, &session).await, 401);
    assert_eq!(opens(&base, &rotated).await, 200);
    assert_eq!(post(&base, "login", "", json!({ "token": first })).await.0, 401);
    assert_eq!(post(&base, "refresh", "", refresh(&session)).await.0, 401);
    let (status, refreshed) = post(&base, "refresh", "", refresh(&rotated)).await;
    assert_eq!(status, 200);

    // Reset from the command line, in another process.
    let token = operator::reset(&db, &c).await.unwrap();
    assert_eq!(opens(&base, &refreshed).await, 401);
    assert_eq!(post(&base, "refresh", "", refresh(&refreshed)).await.0, 401);
    // Wrong tokens count together, sent to log in or to rotate.
    let (_, session) = post(&base, "login", "", json!({ "token": token })).await;
    let bearer = session["session_token"].as_str().unwrap();
    assert_eq!(post(&base, ROTATE, bearer, json!({ "current_token": "wrong" })).await.0, 403);
    assert_eq!(post(&base, ROTATE, bearer, json!({ "current_token": token })).await.0, 429);

    // Set by the environment: refused, nothing changes.
    let env = cfg(&[("RESOLVER_ADMIN_TOKEN", "s3cret-operator-token")]);
    operator::ensure_seeded(&db, &env).await.unwrap();
    let base = serve(AppState::new(db, env, RoutineRegistry::default())).await;
    let login = json!({ "token": "s3cret-operator-token" });
    let (_, session) = post(&base, "login", "", login.clone()).await;
    let bearer = session["session_token"].as_str().unwrap();
    let current = json!({ "current_token": "s3cret-operator-token" });
    assert_eq!(post(&base, ROTATE, bearer, current).await.0, 409);
    assert_eq!(post(&base, "login", "", login).await.0, 200);
}

/// A login that checked the old token before a rotation, and ends after it, opens nothing.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_login_in_flight_does_not_outlive_a_rotation(db: PgPool) {
    let c = cfg(&[]);
    let keys = operator::SessionKeys::new(c.get(sk::GLOBAL_DOMAIN));
    let first = operator::reset(&db, &c).await.unwrap();
    let old = repository::get_admin(&db).await.unwrap().unwrap().token_hash;
    let (_, session) = operator::rotate(&db, &c, &keys, &first).await.unwrap();
    assert!(!repository::set_admin_refresh(&db, &old, "late", Utc::now()).await.unwrap());
    assert!(!repository::replace_admin_token(&db, &old, "late").await.unwrap());
    assert!(operator::refresh(&db, &keys, &session.refresh_token).await.is_ok());
    // Many at once with one token: one rotation wins.
    let token = operator::reset(&db, &c).await.unwrap();
    let (a, b) = tokio::join!(
        operator::rotate(&db, &c, &keys, &token),
        operator::rotate(&db, &c, &keys, &token),
    );
    assert_eq!(a.is_ok() as u8 + b.is_ok() as u8, 1);
}

// ── Per-backend key and ownership (feature 23 §3.1) ───────────────────────────────

/// A backend of the fleet, pushing as `domain` with the key of `secret`.
struct Pusher<'a> {
    base: &'a str,
    domain: &'a str,
    secret: Option<&'a str>,
}

impl Pusher<'_> {
    async fn send(&self, method: &str, path: &str, body: serde_json::Value) -> u16 {
        use archypix_common::backend_key::{BackendKey, PROOF_HEADER};
        let c = cfg(&[]);
        let gd = c.get(sk::GLOBAL_DOMAIN);
        let shared = JwtService::new(&c.get(sk::RESOLVER_JWT_SECRET), self.domain);
        let token = shared.issue("push", None, "", TokenType::Resolver, false, &gd, 60).unwrap();
        let mut request = reqwest::Client::new()
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(token)
            .json(&body);
        if let Some(secret) = self.secret {
            let proof = BackendKey::derive(secret).unwrap().prove(self.domain, &gd).unwrap();
            request = request.header(PROOF_HEADER, proof);
        }
        request.send().await.unwrap().status().as_u16()
    }

    async fn register(&self, internal_url: &str) -> u16 {
        let body = serde_json::json!({
            "back_domain": self.domain, "use_https": false, "internal_url": internal_url,
        });
        self.send("POST", "/backends", body).await
    }
}

async fn fleet(db: &PgPool) -> String {
    use archypix_resolver::state::{AppState, RoutineRegistry};
    serve(AppState::new(db.clone(), cfg(&[]), RoutineRegistry::default())).await
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_backends_pushes_are_signed_with_its_own_key(db: PgPool) {
    let base = fleet(&db).await;
    let b1 = |secret| Pusher { base: &base, domain: "b1.example.com", secret };
    let url = async || {
        repository::get_backend(&db, "b1.example.com").await.unwrap().unwrap().internal_url
    };

    // An existing backend is bound at its first signed push.
    assert_eq!(b1(None).register("http://b1").await, 200);
    assert_eq!(b1(None).register("http://b1").await, 200);
    assert_eq!(b1(Some("one")).register("http://b1").await, 200);
    for other in [None, Some("two")] {
        assert_eq!(b1(other).register("http://elsewhere").await, 403);
    }
    assert_eq!(url().await, "http://b1");
    assert_eq!(b1(Some("one")).register("http://b1-moved").await, 200);
    assert_eq!(url().await, "http://b1-moved");

    // A new backend is bound as it registers, and speaks for itself alone.
    let b2 = Pusher { base: &base, domain: "b2.example.com", secret: Some("two") };
    assert_eq!(b2.register("http://b2").await, 200);
    let as_b1 = serde_json::json!({
        "back_domain": "b1.example.com", "use_https": false, "internal_url": "http://b2",
    });
    assert_eq!(b2.send("POST", "/backends", as_b1).await, 403);
    let heartbeat = |domain| {
        serde_json::json!({
            "back_domain": domain, "delegation_token": "t", "user_count": 0, "picture_count": 0,
            "storage_bytes": 0, "healthy": true, "version": "1",
        })
    };
    assert_eq!(b2.send("POST", "/backends/heartbeat", heartbeat("b1.example.com")).await, 403);
    assert_eq!(b2.send("POST", "/backends/heartbeat", heartbeat("b2.example.com")).await, 200);

    // After Forget key, nothing is sent there until a backend is bound again.
    assert!(repository::forget_push_key(&db, "b2.example.com").await.unwrap());
    let forgotten = repository::get_backend(&db, "b2.example.com").await.unwrap().unwrap();
    assert!(!forgotten.reachable && forgotten.delegation_token.is_none());
    let renewed = Pusher { secret: Some("changed"), ..b2 };
    assert_eq!(renewed.register("http://b2").await, 200);
    assert_eq!(Pusher { secret: Some("two"), ..renewed }.register("http://b2").await, 403);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_backend_reaches_the_names_and_invites_of_its_own_users(db: PgPool) {
    let base = fleet(&db).await;
    let b1 = Pusher { base: &base, domain: "b1.example.com", secret: Some("one") };
    let b2 = Pusher { base: &base, domain: "b2.example.com", secret: Some("two") };
    assert_eq!(b1.register("http://b1").await, 200);
    assert_eq!(b2.register("http://b2").await, 200);

    let claim = async |b: &Pusher<'_>, name: &str| {
        let body = serde_json::json!({ "username": name, "back_domain": b.domain });
        b.send("POST", "/update", body).await
    };
    assert_eq!(claim(&b1, "alice").await, 200);
    assert_eq!(claim(&b1, "alice").await, 200);
    assert_eq!(claim(&b2, "alice").await, 409);
    assert!(repository::is_mapped_to(&db, "alice", "b1.example.com").await.unwrap());

    let invite = |by: &str| serde_json::json!({ "created_by": by, "max_uses": 0 });
    assert_eq!(b1.send("POST", "/backends/invites", invite("alice")).await, 200);
    assert_eq!(b2.send("POST", "/backends/invites", invite("alice")).await, 403);
    let code = repository::list_invites(&db).await.unwrap()[0].code.clone();
    let none = serde_json::json!({});
    let list = "/backends/invites?created_by=alice";
    assert_eq!(b2.send("GET", list, none.clone()).await, 403);
    assert_eq!(b1.send("GET", list, none.clone()).await, 200);
    let one = format!("/backends/invites/{code}");
    assert_eq!(b2.send("DELETE", &one, none.clone()).await, 403);
    assert_eq!(b1.send("DELETE", &one, none.clone()).await, 200);

    // One minted from the dashboard is nobody's, not even of a user called "operator".
    repository::create_invite(&db, "fleet", Some(1), None, None, None).await.unwrap();
    assert_eq!(claim(&b2, "operator").await, 200);
    assert_eq!(b2.send("POST", "/backends/invites", invite("operator")).await, 200);
    let of_operator = repository::list_invites_by(&db, "operator").await.unwrap();
    assert_eq!(of_operator.len(), 1);
    assert_eq!(b2.send("DELETE", "/backends/invites/fleet", none).await, 403);
}

/// The name and the invite are taken before the account is created, and given back when the backend
/// refuses it. Without a clear answer they stay: the account may exist.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_signup_reserves_its_username_and_invite(db: PgPool) {
    use archypix_resolver::state::{AppState, RoutineRegistry};
    use axum::{Json, Router, http::StatusCode, routing::post};
    let backend = Router::new().route(
        "/api/resolver/users",
        post(async |Json(user): Json<serde_json::Value>| match user["email"].as_str() {
            Some("bad") => StatusCode::BAD_REQUEST,
            Some("lost") => StatusCode::BAD_GATEWAY,
            _ => {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                StatusCode::OK
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, backend).await });
    repository::upsert_backend(&db, "b1.example.com", false, &url, None).await.unwrap();
    let expires = Utc::now() + Duration::minutes(5);
    repository::record_heartbeat(&db, "b1.example.com", "t", expires, 0, 0, 0, true, "1")
        .await
        .unwrap();
    let config = cfg(&[("REGISTRATION_MODE", "invite"), ("RATE_LIMIT_REGISTER_MAX", "100")]);
    let base = serve(AppState::new(db.clone(), config, RoutineRegistry::default())).await;
    for code in ["one", "two"] {
        repository::create_invite(&db, code, Some(1), None, Some("bob"), None).await.unwrap();
    }
    let signup = async |name: &str, email: &str, code: &str| {
        let body = serde_json::json!({
            "username": name, "display_name": "New", "email": email, "password": "secret123",
            "invite_code": code,
        });
        let url = format!("{base}/public/register");
        reqwest::Client::new().post(url).json(&body).send().await.unwrap().status().as_u16()
    };
    let uses = async |code: &str| {
        repository::get_invite(&db, code).await.unwrap().unwrap().uses
    };
    let has = async |name: &str| repository::username_exists(&db, name).await.unwrap();

    assert_eq!(signup("alice", "bad", "one").await, 400);
    assert!(!has("alice").await);
    assert_eq!(uses("one").await, 0);

    // Of two signups for one name, one goes through; the other leaves its invite unused.
    let (a, b) = tokio::join!(signup("alice", "a@test.com", "one"), signup("alice", "b@test.com", "two"));
    assert_eq!([a.min(b), a.max(b)], [200, 400]);
    assert!(repository::is_mapped_to(&db, "alice", "b1.example.com").await.unwrap());
    assert_eq!(uses("one").await + uses("two").await, 1);

    // Of two signups on one invite, one goes through; the other frees its name.
    let left = if uses("one").await == 0 { "one" } else { "two" };
    let (a, b) = tokio::join!(signup("carol", "c@test.com", left), signup("dave", "d@test.com", left));
    assert_eq!([a.min(b), a.max(b)], [200, 400]);
    assert!(has("carol").await != has("dave").await);

    repository::create_invite(&db, "three", Some(1), None, Some("bob"), None).await.unwrap();
    assert_eq!(signup("erin", "lost", "three").await, 502);
    assert!(has("erin").await);
    assert_eq!(uses("three").await, 1);
}

/// A backend that accepts the connection and says nothing is given up on.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_silent_backend_is_given_up_on(db: PgPool) {
    use archypix_resolver::clients::{BackendClient, backend::Signup};
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    repository::upsert_backend(&db, "b1.example.com", false, &url, None).await.unwrap();
    let expires = Utc::now() + Duration::minutes(5);
    repository::record_heartbeat(&db, "b1.example.com", "t", expires, 0, 0, 0, true, "1")
        .await
        .unwrap();
    let client = BackendClient::with_timeout(db.clone(), std::time::Duration::from_millis(200));
    let listed = client.get_json("b1.example.com", "/x").await;
    assert!(matches!(listed, Err(AppError::ServiceUnavailable(_))), "got {listed:?}");
    let signup = client.register_user("b1.example.com", &serde_json::json!({})).await;
    assert!(matches!(signup, Signup::Unknown(_)));
    drop(silent);
    let signup = client.register_user("b1.example.com", &serde_json::json!({})).await;
    assert!(matches!(signup, Signup::Refused(_)));
}

/// The first backend of a fleet gets accounts at once; one that joins waits for the operator, whose
/// choice then outlives its restarts.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_backend_that_joins_a_fleet_waits_for_the_operator(db: PgPool) {
    let register = async |domain: &str, url: &str| {
        repository::upsert_backend(&db, domain, false, url, None).await.unwrap()
    };
    assert!(register("b1.example.com", "http://b1").await);
    assert!(!register("b2.example.com", "http://b2").await);
    assert!(register("b1.example.com", "http://b1").await);
    assert!(!register("b2.example.com", "http://b2").await);

    repository::set_capacity(&db, "b2.example.com", true, None).await.unwrap();
    assert!(register("b2.example.com", "http://b2-moved").await);
    repository::set_capacity(&db, "b1.example.com", false, None).await.unwrap();
    assert!(!register("b1.example.com", "http://b1").await);
}

/// A fleet that has users keeps the open registration it relied on, unless the environment decides.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_existing_fleet_keeps_its_registration_mode(db: PgPool) {
    let c = cfg(&[("REGISTRATION_MODE", "")]);
    let migrate = async || {
        sqlx::raw_sql(include_str!("../migrations/0004_registration_default.up.sql"))
            .execute(&db)
            .await
            .unwrap();
        config::reload_from_db(&c, &db).await.unwrap();
        c.get(sk::REGISTRATION_MODE)
    };
    assert_eq!(migrate().await, RegistrationMode::AdminInvite);
    repository::upsert_backend(&db, "b1.example.com", false, "http://b1", None).await.unwrap();
    assert!(repository::claim_username(&db, "alice", "b1.example.com").await.unwrap());
    assert_eq!(migrate().await, RegistrationMode::Open);

    config::drop_shadowed_registration_mode(&c, &db).await.unwrap();
    assert_eq!(repository::load_settings_overrides(&db).await.unwrap().len(), 1);
    let env = cfg(&[("REGISTRATION_MODE", "invite")]);
    config::drop_shadowed_registration_mode(&env, &db).await.unwrap();
    assert!(repository::load_settings_overrides(&db).await.unwrap().is_empty());
}
