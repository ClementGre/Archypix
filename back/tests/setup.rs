//! The first-setup link and the closed registration default (feature 43 §5).

mod common;

use archypix_back::infra::settings::{self, keys, test_settings_with};
use archypix_back::repository::app_settings::AppSettingsRepository;
use archypix_back::repository::user::UserRepository;
use archypix_back::services::setup;
use archypix_back::state::AppState;
use archypix_common::registration::RegistrationMode;
use common::Api;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::{Arc, Mutex};

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A server started with `env`: its API, and the token it printed.
async fn start(db: &PgPool, env: &[(&str, &str)]) -> (Api, AppState, Option<String>) {
    let mut settings = vec![("REGISTRATION_MODE", ""), ("RATE_LIMIT_REGISTER_MAX", "100")];
    settings.extend(env);
    let state = common::test_app_state(db.clone(), &test_settings_with(&settings));
    let token = setup::draw(&state).await.unwrap();
    (Api::on(state.clone(), String::new()), state, token)
}

async fn claim(api: &Api, token: &str, username: &str, password: &str) -> (u16, Value) {
    let body = json!({
        "token": token, "username": username, "email": format!("{username}@test.com"),
        "display_name": "Admin", "password": password,
    });
    let (status, reply) = api.request("POST", "/api/public/setup", Some(body)).await;
    (status.as_u16(), reply)
}

async fn pending(api: &Api) -> bool {
    let (_, info) = api.request("GET", "/api/public/registration-info", None).await;
    info["setup_pending"].as_bool().unwrap()
}

async fn delete_users(db: &PgPool) {
    sqlx::query("DELETE FROM users").execute(db).await.unwrap();
}

async fn is_admin(db: &PgPool, username: &str) -> Option<bool> {
    UserRepository::find_by_username(db, username).await.unwrap().map(|u| u.is_admin)
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_link_creates_the_administrator_once(db: PgPool) {
    let (api, _, token) = start(&db, &[]).await;
    let token = token.expect("a server without users prints a link");
    assert_eq!(token.len(), 43);
    assert!(pending(&api).await);

    assert_eq!(claim(&api, "wrong", "eve", "password1").await.0, 403);
    // A refused form keeps the link.
    assert_eq!(claim(&api, &token, "admin", "short").await.0, 400);
    assert!(pending(&api).await);
    let (status, reply) = claim(&api, &token, "admin", "password1").await;
    assert_eq!((status, reply), (200, json!({ "username": "admin", "global_domain": "test.com" })));
    assert_eq!(is_admin(&db, "admin").await, Some(true));

    assert!(!pending(&api).await);
    assert_eq!(claim(&api, &token, "again", "password1").await.0, 410);
    assert!(start(&db, &[]).await.2.is_none(), "nothing at the next start");

    // Nobody else registers without an invite.
    let body = json!({
        "username": "bob", "email": "bob@test.com", "display_name": "Bob", "password": "password1",
    });
    assert_eq!(api.request("POST", "/api/public/register", Some(body)).await.0, 400);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_printed_link_dies_with_the_first_user(db: PgPool) {
    let (api, _, token) = start(&db, &[]).await;
    common::seed_user(&db, "bob", "pw").await;
    assert!(!pending(&api).await);
    delete_users(&db).await;
    assert!(!pending(&api).await);
    assert_eq!(claim(&api, &token.unwrap(), "admin", "password1").await.0, 410);
    assert_eq!(is_admin(&db, "admin").await, None);
}

/// Nobody has asked for the login page between the account and its deletion.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_link_does_not_revive_with_a_deleted_account(db: PgPool) {
    let (api, _, token) = start(&db, &[("REGISTRATION_MODE", "open")]).await;
    let body = json!({
        "username": "bob", "email": "bob@test.com", "display_name": "Bob", "password": "password1",
    });
    assert_eq!(api.request("POST", "/api/public/register", Some(body)).await.0, 200);
    delete_users(&db).await;
    assert_eq!(claim(&api, &token.unwrap(), "admin", "password1").await.0, 410);
}

/// Behind a proxy that hides them, all visitors are one client.
#[sqlx::test(migrator = "MIGRATOR")]
async fn refused_attempts_do_not_block_the_link(db: PgPool) {
    let (api, _, token) = start(&db, &[("RATE_LIMIT_REGISTER_MAX", "1")]).await;
    for _ in 0..5 {
        assert_eq!(claim(&api, "wrong", "eve", "password1").await.0, 403);
    }
    assert_eq!(claim(&api, &token.unwrap(), "admin", "password1").await.0, 200);
}

/// Only an account that came after the user named `operator` can have been invited by them.
#[sqlx::test(migrator = "MIGRATOR")]
async fn the_dashboard_is_nobody_s_inviter(db: PgPool) {
    let invited = async |name: &str| {
        let id = common::seed_user(&db, name, "pw").await;
        sqlx::query("UPDATE users SET invited_by = 'operator' WHERE id = $1").bind(id).execute(&db).await.unwrap();
    };
    let migrate = async || {
        sqlx::raw_sql(include_str!("../migrations/0043_operator_invited_by.up.sql")).execute(&db).await.unwrap();
        sqlx::query_scalar::<_, String>("SELECT username FROM users WHERE invited_by = 'operator'")
            .fetch_all(&db)
            .await
            .unwrap()
    };
    invited("before").await;
    assert!(migrate().await.is_empty());
    invited("before2").await;
    common::seed_user(&db, "operator", "pw").await;
    invited("after").await;
    assert_eq!(migrate().await, ["after"]);
}

/// An account being created when the link is used is the first one.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_claim_waits_for_a_registration_in_progress(db: PgPool) {
    let (api, _, token) = start(&db, &[]).await;
    let mut registering = db.begin().await.unwrap();
    UserRepository::create(&mut *registering, "bob", "bob@test.com", "Bob", false, None)
        .await
        .unwrap();
    let claiming = tokio::spawn(async move { claim(&api, &token.unwrap(), "admin", "password1").await.0 });
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    assert!(!claiming.is_finished());
    registering.commit().await.unwrap();
    assert_eq!(claiming.await.unwrap(), 410);
    assert_eq!(is_admin(&db, "admin").await, None);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn two_claims_give_one_administrator(db: PgPool) {
    let (api, _, token) = start(&db, &[]).await;
    let token = token.unwrap();
    let (a, b) = tokio::join!(
        claim(&api, &token, "one", "password1"),
        claim(&api, &token, "two", "password1"),
    );
    assert_eq!([a.0.min(b.0), a.0.max(b.0)], [200, 410]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn admin_setup_forces_or_silences_the_link(db: PgPool) {
    assert!(start(&db, &[("ADMIN_SETUP", "off")]).await.2.is_none());
    assert!(start(&db, &[("DEMO_FIXTURE_DIR", "/demo")]).await.2.is_none());

    common::seed_user(&db, "bob", "pw").await;
    let (api, _, token) = start(&db, &[("ADMIN_SETUP", "force")]).await;
    let token = token.unwrap();
    assert!(!pending(&api).await, "visitors are not told");
    // Existing accounts are never promoted.
    assert_eq!(claim(&api, &token, "bob", "password1").await.0, 409);
    assert_eq!(is_admin(&db, "bob").await, Some(false));
    assert_eq!(claim(&api, &token, "admin", "password1").await.0, 200);
    assert_eq!(claim(&api, &token, "admin2", "password1").await.0, 410);
}

/// Behind a resolver the name is reserved first; one that another backend has creates no user.
#[sqlx::test(migrator = "MIGRATOR")]
async fn the_name_is_reserved_at_the_resolver(db: PgPool) {
    use axum::{Json, Router, http::StatusCode, routing::post};
    let asked = Arc::new(Mutex::new(vec![]));
    let log = asked.clone();
    let update = async move |Json(body): Json<Value>| {
        log.lock().unwrap().push(body.clone());
        match body["username"].as_str() {
            Some("taken") => StatusCode::CONFLICT,
            _ => StatusCode::OK,
        }
    };
    let resolver = Router::new().route("/archypix-resolver/api/update", post(update));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, resolver).await });
    let env = [
        ("USE_RESOLVER", "true"),
        ("RESOLVER_INTERNAL_URL", url.as_str()),
        ("RESOLVER_JWT_SECRET", "a_shared_resolver_secret_long_enough_for_hs256"),
    ];
    let (api, _, token) = start(&db, &env).await;
    let token = token.unwrap();

    assert_eq!(claim(&api, &token, "admin", "short").await.0, 400);
    assert!(asked.lock().unwrap().is_empty(), "an invalid form reserves nothing");
    assert_eq!(claim(&api, &token, "taken", "password1").await.0, 409);
    assert_eq!(is_admin(&db, "taken").await, None);
    assert_eq!(claim(&api, &token, "admin", "password1").await.0, 200);
    let reserved = json!({ "username": "admin", "back_domain": "backend.test.com" });
    assert_eq!(asked.lock().unwrap().last(), Some(&reserved));
}

/// A server that has users keeps the open registration it relied on, unless the environment decides.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_existing_server_keeps_its_registration_mode(db: PgPool) {
    let stored = async || {
        let rows = AppSettingsRepository::load_all(&db).await.unwrap();
        rows.get(keys::REGISTRATION_MODE.as_str()).cloned()
    };
    let migrate = async || {
        sqlx::raw_sql(include_str!("../migrations/0041_registration_default.up.sql"))
            .execute(&db)
            .await
            .unwrap();
        stored().await
    };
    assert_eq!(migrate().await, None);
    let closed = test_settings_with(&[("REGISTRATION_MODE", "")]);
    assert_eq!(closed.get(keys::REGISTRATION_MODE), RegistrationMode::AdminInvite);
    common::seed_user(&db, "bob", "pw").await;
    assert_eq!(migrate().await, Some(json!("open")));
    settings::drop_shadowed_registration_mode(&closed, &db).await.unwrap();
    assert!(stored().await.is_some());

    let env = test_settings_with(&[("REGISTRATION_MODE", "invite")]);
    settings::drop_shadowed_registration_mode(&env, &db).await.unwrap();
    assert_eq!(stored().await, None);
}
