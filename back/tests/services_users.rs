mod common;

use archypix_back::infra::settings::test_settings_with;
use archypix_back::repository::invite::InviteRepository;
use archypix_back::services::users;
use archypix_common::error::AppError;
use archypix_common::registration::RegistrationMode;
use sqlx::PgPool;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

fn new_user<'a>(
    username: &'a str,
    email: &'a str,
    display_name: &'a str,
    password: &'a str,
) -> users::NewUser<'a> {
    users::NewUser { username, email, display_name, password, ..Default::default() }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn create_user_rejects_uppercase_username(db: PgPool) {
    let result = users::create_user(&db, new_user("Alice", "alice@test.com", "Alice", "password"))
    .await;
    assert!(matches!(result, Err(AppError::BadRequest(_))));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn create_user_rejects_empty_password(db: PgPool) {
    let result = users::create_user(&db, new_user("alice", "alice@test.com", "Alice", ""))
        .await;
    assert!(matches!(result, Err(AppError::BadRequest(_))));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn create_user_fails_on_duplicate_username(db: PgPool) {
    users::create_user(&db, new_user("alice", "alice@test.com", "Alice", "password1"))
    .await
    .unwrap();
    let result = users::create_user(&db, new_user("alice", "alice2@test.com", "Alice2", "password2"))
    .await;
    assert!(
        matches!(result, Err(AppError::Conflict(_))),
        "duplicate username must return Conflict"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn find_local_user_id_returns_none_for_different_instance(db: PgPool) {
    let cache = common::InMemoryCache::new();
    let settings = test_settings_with(&[]);

    // Different instance → short-circuit before any DB hit
    let result = users::find_local_user_id(&cache, &db, &settings, "alice", "other.com")
        .await
        .unwrap();
    assert!(result.is_none());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn find_local_user_id_returns_some_for_existing_local_user(db: PgPool) {
    let cache = common::InMemoryCache::new();
    let settings = test_settings_with(&[]);
    let alice_id = common::seed_user(&db, "alice", "pass").await;

    let result = users::find_local_user_id(&cache, &db, &settings, "alice", "test.com")
        .await
        .unwrap();
    assert_eq!(result, Some(alice_id));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn find_local_user_id_returns_none_for_unknown_username(db: PgPool) {
    let cache = common::InMemoryCache::new();
    let settings = test_settings_with(&[]);

    let result = users::find_local_user_id(&cache, &db, &settings, "nobody", "test.com")
        .await
        .unwrap();
    assert!(result.is_none());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_public_profile_holds_names_only(db: PgPool) {
    use tower::ServiceExt;
    common::seed_user(&db, "alice", "pw").await;
    let settings = archypix_back::infra::settings::test_settings_with(&[]);
    let state = common::test_app_state(db, &settings);
    let req = axum::http::Request::get("/api/public/users/alice")
        .body(axum::body::Body::empty())
        .unwrap();
    let resp = archypix_back::api::routes(settings).with_state(state).oneshot(req).await.unwrap();
    let body = axum::body::to_bytes(resp.into_body(), 1 << 16).await.unwrap();
    let profile: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(&body).unwrap();
    let mut fields: Vec<_> = profile.keys().map(String::as_str).collect();
    fields.sort();
    assert_eq!(fields, ["display_name", "username"]);
}

/// A single-use invite makes one account, and a signup that fails does not use it.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_invite_is_used_by_the_account_it_makes(db: PgPool) {
    common::seed_user(&db, "alice", "pw").await;
    InviteRepository::create(&db, "one", Some(1), None, "alice").await.unwrap();
    let register = async |name: &str, code: Option<&str>| {
        let email = format!("{name}@test.com");
        let new = new_user(name, &email, "New", "secret123");
        users::register(&db, RegistrationMode::Invite, code, new).await
    };
    let uses = async || InviteRepository::find(&db, "one").await.unwrap().unwrap().uses;

    assert!(matches!(register("bob", None).await, Err(AppError::BadRequest(_))));
    assert!(matches!(register("alice", Some("one")).await, Err(AppError::Conflict(_))));
    assert!(matches!(register("Bad Name", Some("one")).await, Err(AppError::BadRequest(_))));
    assert_eq!(uses().await, 0);

    let (a, b) = tokio::join!(register("bob", Some("one")), register("carol", Some("one")));
    assert_eq!(a.is_ok() as u8 + b.is_ok() as u8, 1, "{a:?} {b:?}");
    let invited_by: Option<String> = sqlx::query_scalar("SELECT invited_by FROM users WHERE id = $1")
        .bind(a.or(b).unwrap().id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(invited_by.as_deref(), Some("alice"));
    assert_eq!(uses().await, 1);
}
