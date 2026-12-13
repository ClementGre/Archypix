//! Demo mode (feature 42): the read-only gate, the fixture seed and resets.

mod common;

use archypix_back::infra::settings::test_settings_with;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

fn demo_api(db: &PgPool, admin: bool) -> common::Api {
    let settings = test_settings_with(&[("DEMO_FIXTURE_DIR", "/nonexistent")]);
    let id = uuid::Uuid::new_v4();
    let token = if admin {
        common::federation::admin_jwt(&settings, "root", id)
    } else {
        common::federation::user_jwt(&settings, "visitor", id)
    };
    common::Api::with(db, &settings, token)
}

fn refused(status: StatusCode, body: &Value) -> bool {
    status == StatusCode::FORBIDDEN && body["error"] == "demo_read_only"
}

/// Every write family is refused, for an admin as for anyone (no bypass, §4).
#[sqlx::test(migrator = "MIGRATOR")]
async fn writes_are_refused_admins_included(db: PgPool) {
    let id = uuid::Uuid::nil();
    let writes = [
        ("POST", "/api/public/register".to_string()),
        ("POST", "/api/resolver/users".to_string()),
        ("POST", "/api/federation/auth/request".to_string()),
        ("POST", "/api/federation/auth/grant".to_string()),
        ("POST", "/api/federation/message".to_string()),
        ("POST", "/api/federation/pictures/presign".to_string()),
        ("POST", "/api/admin/users".to_string()),
        ("PATCH", "/api/admin/settings".to_string()),
        ("PATCH", format!("/api/admin/users/{id}")),
        ("DELETE", format!("/api/admin/users/{id}")),
        ("POST", "/api/admin/routines/demo_seed/trigger".to_string()),
        ("POST", "/api/authenticated/pictures/uploads".to_string()),
        ("POST", format!("/api/authenticated/pictures/{id}/trash")),
        ("POST", "/api/authenticated/pictures/trash".to_string()),
        ("PATCH", "/api/authenticated/tags".to_string()),
        ("PATCH", "/api/authenticated/settings".to_string()),
        ("POST", "/api/authenticated/me/starter".to_string()),
        ("POST", "/api/authenticated/me/password".to_string()),
        ("POST", "/api/authenticated/shares/outgoing".to_string()),
        ("POST", "/api/authenticated/tagging-services".to_string()),
        ("POST", "/api/authenticated/grouping-models".to_string()),
        ("PUT", "/api/authenticated/tags/meta".to_string()),
        ("POST", "/api/public/shares/tok/uploads".to_string()),
        ("PUT", "/webdav/slug/Library/a.jpg".to_string()),
        ("DELETE", "/webdav/slug/Library/a.jpg".to_string()),
        ("MOVE", "/webdav/slug/Library/a.jpg".to_string()),
        ("MKCOL", "/webdav/slug/Library/x".to_string()),
        ("PROPPATCH", "/webdav/slug/Library/a.jpg".to_string()),
        ("LOCK", "/webdav/slug/Library/a.jpg".to_string()),
    ];
    for admin in [false, true] {
        let api = demo_api(&db, admin);
        for (method, path) in &writes {
            let (status, body) = api.request(method, path, Some(json!({}))).await;
            assert!(refused(status, &body), "{method} {path} (admin {admin}): {status} {body}");
        }
    }
}

/// Reads, read-only POSTs, dry runs and worker routes pass the gate.
#[sqlx::test(migrator = "MIGRATOR")]
async fn reads_and_dry_runs_pass(db: PgPool) {
    let api = demo_api(&db, false);
    let passing = [
        ("GET", "/api/authenticated/tags", None),
        ("POST", "/api/auth/login", Some(json!({ "username": "x", "password": "y" }))),
        ("POST", "/api/auth/refresh", Some(json!({ "refresh_token": "x" }))),
        ("POST", "/api/authenticated/pictures/aggregate", Some(json!({}))),
        ("POST", "/api/public/shares/tok/unlock", Some(json!({ "password": "x" }))),
        ("PATCH", "/api/authenticated/tags", Some(json!({ "dry_run": true, "add_tags": ["A"] }))),
        ("POST", "/api/authenticated/pictures/trash", Some(json!({ "dry_run": true }))),
        ("GET", "/api/worker/jobs/next", None),
        ("POST", "/api/worker/jobs/00000000-0000-0000-0000-000000000000/respond", Some(json!({}))),
    ];
    for (method, path, body) in passing {
        let (status, reply) = api.request(method, path, body).await;
        assert!(!refused(status, &reply), "{method} {path} was refused");
    }
    // `dry_run: false` on the same route is a write.
    let (status, reply) = api
        .request("PATCH", "/api/authenticated/tags", Some(json!({ "dry_run": false })))
        .await;
    assert!(refused(status, &reply));
}

/// Without demo mode nothing is gated.
#[sqlx::test(migrator = "MIGRATOR")]
async fn no_gate_outside_demo_mode(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = common::federation::user_jwt(&settings, "visitor", uuid::Uuid::new_v4());
    let api = common::Api::with(&db, &settings, token);
    let (status, reply) = api
        .request("PATCH", "/api/authenticated/settings", Some(json!({})))
        .await;
    assert!(!refused(status, &reply));
}

// ── Seed ─────────────────────────────────────────────────────────────────────

use archypix_back::repository::demo::DemoRepository;
use archypix_back::repository::user::UserRepository;
use archypix_back::routines::demo::DemoSeedRoutine;
use archypix_back::services::demo::{DemoStatus, new_handle};
use archypix_back::state::AppState;
use std::path::Path;

const MANIFEST: &str = r#"
hemisphere = "north"
[users.main]
username = "demo"
password = "archypix-demo"
display_name = "Alex Martin"
[users.friend]
username = "sam"
display_name = "Sam Rivera"
[files."a.jpg"]
credit = "Jane Doe · CC BY 4.0"
source = "https://commons.wikimedia.org/wiki/File:A.jpg"
[files."b.jpg"]
owner = "friend"
tags = ["Trips"]
credit = "John Doe · CC0"
[files."receipt.jpg"]
tags = ["Papers"]
credit = "Archypix contributors · CC0"
[[shares]]
from = "friend"
to = "main"
tag = "Trips"
name = "Kyoto"
[[public_shares]]
owner = "main"
tag = "Papers"
name = "Papers"
token = "lpUrS8uEIU7Yw9e_Ive5HJ-ZTWcEidprCOlLBs59OVE"
[[remote_shares]]
direction = "outgoing"
user = "main"
peer = "@marie:example.org"
tag = "Papers"
name = "Iceland"
[[remote_shares]]
direction = "incoming"
user = "main"
peer = "@jules:example.org"
name = "Wedding"
[sensitive]
main = ["Papers"]
[people]
Alice = "a.jpg"
[tag_display.main]
Papers = { grouping = { captured_at = { kind = "year" } } }
"#;

fn write_fixture(dir: &Path, manifest: &str) {
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    for (name, bytes) in [("a.jpg", "aaa"), ("b.jpg", "bbb"), ("receipt.jpg", "ccc")] {
        std::fs::write(dir.join(name), bytes).unwrap();
    }
}

fn seed_state(db: &PgPool, dir: &Path, timeout: &str) -> AppState {
    let settings = test_settings_with(&[
        ("DEMO_FIXTURE_DIR", dir.to_str().unwrap()),
        ("DEMO_NAMING_TIMEOUT_SECS", timeout),
    ]);
    let mut state = common::test_app_state(db.clone(), &settings);
    state.demo = Some(new_handle());
    state
}

async fn tick(state: &AppState, dir: &Path) {
    let routine = DemoSeedRoutine::new(state.clone(), dir.to_path_buf());
    archypix_back::routines::run_once(&routine, ()).await.unwrap();
}

async fn user_id(db: &PgPool, username: &str) -> uuid::Uuid {
    UserRepository::find_by_username(db, username).await.unwrap().unwrap().id
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn seed_builds_the_demo_accounts(db: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path(), MANIFEST);
    let state = seed_state(&db, dir.path(), "1800");
    tick(&state, dir.path()).await;

    let row = DemoRepository::get(&db).await.unwrap().unwrap();
    assert_eq!(row.phase, "naming", "{:?}", row.error);
    let (demo, sam) = (user_id(&db, "demo").await, user_id(&db, "sam").await);
    assert_eq!(row.user_ids.len(), 2);

    let creators: Vec<(String, Option<String>, bool)> = sqlx::query_as(
        "SELECT filename, creator, local_user_id = $1 FROM pictures WHERE remote_picture_id IS NULL ORDER BY filename",
    )
    .bind(demo)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(creators.len(), 3);
    assert_eq!(creators[0].1.as_deref(), Some("Jane Doe · CC BY 4.0"));
    assert!(creators[0].2 && !creators[1].2, "b.jpg belongs to the friend");

    let settings: (bool, bool) =
        sqlx::query_as("SELECT onboarded_at IS NOT NULL, faces_enabled FROM user_settings WHERE user_id = $1")
            .bind(demo)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(settings, (true, true));
    let starter: i64 = sqlx::query_scalar("SELECT count(*) FROM tagging_services WHERE owner_id = $1")
        .bind(demo)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(starter > 0, "the starter pack was seeded");

    let sensitive: bool = sqlx::query_scalar(
        "SELECT sensitive FROM tag_metadata WHERE user_id = $1 AND tag_path = 'Papers'",
    )
    .bind(demo)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(sensitive);

    let incoming: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT sender_username, sender_instance, status::text FROM incoming_shares WHERE recipient_id = $1 ORDER BY sender_username",
    )
    .bind(demo)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(incoming[0], ("jules".into(), "example.org".into(), "pending".into()));
    assert_eq!(incoming[1].0, "sam");
    assert_ne!(incoming[1].2, "pending", "the local share was accepted");
    let outgoing: Vec<(String, String)> = sqlx::query_as(
        "SELECT recipient_username, status::text FROM outgoing_shares WHERE owner_id = $1",
    )
    .bind(demo)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(outgoing, vec![("marie".into(), "active".into())]);
    let link: i64 = sqlx::query_scalar("SELECT count(*) FROM public_shares WHERE owner_id = $1 AND token = $2")
        .bind(demo)
        .bind("lpUrS8uEIU7Yw9e_Ive5HJ-ZTWcEidprCOlLBs59OVE")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(link, 1);
    let _ = sam;

    let info = state.demo.as_ref().unwrap().read().unwrap().clone();
    assert_eq!(info.status, DemoStatus::Seeding);
    assert_eq!((info.username.as_str(), info.password.as_str()), ("demo", "archypix-demo"));

    // Same fixture: a later tick keeps waiting for the people model, it never reseeds.
    tick(&state, dir.path()).await;
    assert_eq!(user_id(&db, "demo").await, demo);
}

/// A timed-out anchor leaves its person unnamed and the run still finishes (§5 step 6).
#[sqlx::test(migrator = "MIGRATOR")]
async fn naming_timeout_finishes_with_a_warning(db: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path(), MANIFEST);
    let state = seed_state(&db, dir.path(), "0");
    tick(&state, dir.path()).await;
    tick(&state, dir.path()).await;
    let row = DemoRepository::get(&db).await.unwrap().unwrap();
    assert_eq!(row.phase, "done");
    assert_eq!(row.warnings.len(), 1, "{:?}", row.warnings);
    assert!(row.warnings[0].starts_with("Alice"));
    let info = state.demo.as_ref().unwrap().read().unwrap().clone();
    assert_eq!(info.warnings, row.warnings);
    assert_ne!(info.status, DemoStatus::Failed);

    // `[tag_display]` merges onto the row the seed already wrote (`sensitive`).
    let (sensitive, grouping): (bool, serde_json::Value) = sqlx::query_as(
        "SELECT sensitive, grouping FROM tag_metadata WHERE user_id = $1 AND tag_path = 'Papers'",
    )
    .bind(user_id(&db, "demo").await)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(sensitive);
    assert_eq!(grouping, serde_json::json!({"captured_at": {"kind": "year"}}));
}

/// A new fixture replaces the demo accounts.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_changed_fixture_reseeds(db: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path(), MANIFEST);
    let state = seed_state(&db, dir.path(), "1800");
    tick(&state, dir.path()).await;
    let first = user_id(&db, "demo").await;

    write_fixture(dir.path(), &MANIFEST.replace("Alex Martin", "Alex M."));
    tick(&state, dir.path()).await;
    let second = user_id(&db, "demo").await;
    let row = DemoRepository::get(&db).await.unwrap().unwrap();
    assert_ne!(first, second, "{:?}", row.error);
    assert!(UserRepository::find_by_id(&db, first).await.unwrap().is_none());
    let row = DemoRepository::get(&db).await.unwrap().unwrap();
    assert_eq!(row.phase, "naming");
    assert!(row.user_ids.contains(&second));
}

/// Demo mode set on a real instance by mistake never deletes an account it did not create.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_existing_account_is_never_reset(db: PgPool) {
    let real = common::seed_user(&db, "demo", "a-real-password").await;
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path(), MANIFEST);
    let state = seed_state(&db, dir.path(), "1800");
    tick(&state, dir.path()).await;
    let row = DemoRepository::get(&db).await.unwrap().unwrap();
    assert_eq!(row.phase, "failed");
    assert!(row.error.unwrap().contains("not a demo account"));
    assert_eq!(user_id(&db, "demo").await, real);
    assert_eq!(state.demo.as_ref().unwrap().read().unwrap().status, DemoStatus::Failed);
}

/// A fixture that does not match its manifest fails before anything is written.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_invalid_fixture_fails_without_writing(db: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path(), MANIFEST);
    std::fs::remove_file(dir.path().join("b.jpg")).unwrap();
    std::fs::write(dir.path().join("extra.jpg"), "aaa").unwrap();
    let state = seed_state(&db, dir.path(), "1800");
    tick(&state, dir.path()).await;
    let row = DemoRepository::get(&db).await.unwrap().unwrap();
    assert_eq!(row.phase, "failed");
    let error = row.error.unwrap();
    assert!(error.contains("b.jpg: missing") && error.contains("extra.jpg: not listed"), "{error}");
    assert!(error.contains("identical"), "{error}");
    assert!(UserRepository::find_by_username(&db, "demo").await.unwrap().is_none());
}


/// An account created by an interrupted seed is recorded, so the next start resets it instead of
/// failing on "not a demo account" (feature 42 §5 step 3).
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_interrupted_seed_is_retried_on_restart(db: PgPool) {
    let dir = tempfile::tempdir().unwrap();
    write_fixture(dir.path(), MANIFEST);
    let state = seed_state(&db, dir.path(), "1800");
    tick(&state, dir.path()).await;
    let first = user_id(&db, "demo").await;
    // Simulate a crash mid-seed: the row is back to `seeding`, the accounts exist.
    let mut row = DemoRepository::get(&db).await.unwrap().unwrap();
    row.phase = "seeding".into();
    DemoRepository::put(&db, &row).await.unwrap();

    tick(&state, dir.path()).await; // a new routine = a restart
    let row = DemoRepository::get(&db).await.unwrap().unwrap();
    assert_eq!(row.phase, "naming", "{:?}", row.error);
    assert_ne!(user_id(&db, "demo").await, first);
}
