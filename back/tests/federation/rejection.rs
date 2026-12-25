//! Security boundary tests for federation API handlers.
//!
//! Each test injects a malformed or unauthorised request directly into a single
//! in-process router via `oneshot` and asserts the correct rejection status.
//! No second server is needed — these paths are purely receiver-side.
//!
//! Invariants covered:
//!   • wrong `recipient_instance`        → 400
//!   • JWT `sub` ≠ `sender_instance`     → 401
//!   • JWT `sub` ≠ share recipient       → 401
//!   • unknown share / user              → 404
//!   • pictures on a Pending share       → 404

use crate::common;
use crate::{post_fed, settings_a, settings_b};

use archypix_back::domain::share::ShareStatus;
use archypix_back::repository::share_announcement::ShareAnnouncementRepository;
use archypix_back::repository::share::{IncomingShareRepository, OutgoingShareRepository};
use axum::http::StatusCode;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

pub(crate) static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Wrap a verb body in the feature-28 message envelope (`{ msg_version, type, ...fields }`).
fn env(type_name: &str, mut body: serde_json::Value) -> serde_json::Value {
    let obj = body.as_object_mut().expect("envelope body must be object");
    obj.insert("msg_version".to_string(), json!(1));
    obj.insert("type".to_string(), json!(type_name));
    body
}

const MSG: &str = "/api/federation/message";

// ── share_announce ───────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn announce_share_rejects_wrong_recipient_instance(db: PgPool) {
    let cfg = settings_b();
    common::seed_user(&db, "bob", "pass").await;
    let token = common::federation::federation_jwt(&cfg, "a.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &env(
                "share_announce",
                json!({
                    "sender_username": "alice",   "sender_instance":    "a.test",
                    "recipient_username": "bob",  "recipient_instance": "wrong.com",
                    "outgoing_share_id": Uuid::new_v4(), "tag_path": "vacation",
                    "name": "Test share", "message": null,
                    "allow_share_back": false, "future": false,
                    "shareback_of": null
                }),
            ),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn announce_share_rejects_sender_instance_mismatch(db: PgPool) {
    let cfg = settings_b();
    common::seed_user(&db, "bob", "pass").await;
    // JWT sub is "c.test" but payload claims sender_instance "a.test".
    let token = common::federation::federation_jwt(&cfg, "c.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &env(
                "share_announce",
                json!({
                    "sender_username": "alice",  "sender_instance":    "a.test",
                    "recipient_username": "bob", "recipient_instance": "b.test",
                    "outgoing_share_id": Uuid::new_v4(), "tag_path": "vacation",
                    "name": "Test share", "message": null,
                    "allow_share_back": false, "future": false,
                    "shareback_of": null
                }),
            ),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn announce_share_rejects_unknown_recipient(db: PgPool) {
    let cfg = settings_b();
    let token = common::federation::federation_jwt(&cfg, "a.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &env(
                "share_announce",
                json!({
                    "sender_username": "alice",    "sender_instance":    "a.test",
                    "recipient_username": "nobody", "recipient_instance": "b.test",
                    "outgoing_share_id": Uuid::new_v4(), "tag_path": "vacation",
                    "name": "Test share", "message": null,
                    "allow_share_back": false, "future": false,
                    "shareback_of": null
                }),
            ),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// ── /api/federation/shares/revoke ────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn revoke_share_not_found_for_unknown_id(db: PgPool) {
    let cfg = settings_b();
    let token = common::federation::federation_jwt(&cfg, "a.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &env(
                "share_revoke",
                json!({ "outgoing_share_id": Uuid::new_v4() }),
            ),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// ── /api/federation/shares/reject ────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn reject_share_rejects_instance_mismatch(db: PgPool) {
    let cfg = settings_a();
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let share = OutgoingShareRepository::create(
        &db,
        alice_id,
        "vacation",
        "Test share",
        None,
        "bob",
        "b.test",
        true,
        false,
        false,
        None,
    )
    .await
    .unwrap();

    // JWT sub "c.test" ≠ share.recipient_instance "b.test".
    let token = common::federation::federation_jwt(&cfg, "c.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &env("share_reject", json!({ "outgoing_share_id": share.id })),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

// ── /api/federation/shares/accept ────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn accept_share_rejects_instance_mismatch(db: PgPool) {
    let cfg = settings_a();
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let share = OutgoingShareRepository::create(
        &db,
        alice_id,
        "vacation",
        "Test share",
        None,
        "bob",
        "b.test",
        true,
        false,
        false,
        None,
    )
    .await
    .unwrap();

    // JWT sub "c.test" ≠ share.recipient_instance "b.test".
    let token = common::federation::federation_jwt(&cfg, "c.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &env("share_accept", json!({ "outgoing_share_id": share.id })),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

// ── /api/federation/pictures/announce ────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn announce_pictures_rejects_pending_share(db: PgPool) {
    let cfg = settings_b();
    let bob_id = common::seed_user(&db, "bob", "pass").await;
    let outgoing_id = Uuid::new_v4();

    // Share is still Pending — pictures must be refused until Bob accepts.
    IncomingShareRepository::create(
        &db,
        bob_id,
        "alice",
        "a.test",
        "Test share",
        None,
        outgoing_id,
        false,
        false,
        false,
        None,
        None,
    )
    .await
    .unwrap();

    let token = common::federation::federation_jwt(&cfg, "a.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &env(
                "pictures_announce",
                json!({
                    "outgoing_share_id": outgoing_id,
                    "tag_path": "vacation",
                    "sender_username": "alice", "sender_instance": "a.test",
                    "pictures": [{
                        "picture_id": Uuid::new_v4().to_string(),
                        "owner_username": "alice", "owner_instance_domain": "a.test",
                        "picture_token": Uuid::new_v4(),
                        "filename": null, "mime_type": null,
                        "file_size": null, "width": null, "height": null, "captured_at": null
                    }]
                }),
            ),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// A peer may relay a local user's picture only with the token that user issued for it.
#[sqlx::test(migrator = "MIGRATOR")]
async fn announced_pictures_need_their_local_owners_grant(db: PgPool) {
    let cfg = settings_b();
    let bob = common::seed_user(&db, "bob", "pass").await;
    let carol = common::seed_user(&db, "carol", "pass").await;
    let granted = common::seed_picture(&db, carol).await;
    let private = common::seed_picture(&db, carol).await;

    // Carol shares one picture with alice@a.test, who shares it on with Bob.
    let to_alice = OutgoingShareRepository::create(
        &db, carol, "vacation", "Test share", None, "alice", "a.test", true, false, false, None,
    )
    .await
    .unwrap();
    let grant = ShareAnnouncementRepository::insert(&db, to_alice.id, granted).await.unwrap();
    let outgoing_id = Uuid::new_v4();
    let incoming = IncomingShareRepository::create(
        &db, bob, "alice", "a.test", "Test share", None, outgoing_id, false, false, false, None,
        None,
    )
    .await
    .unwrap();
    IncomingShareRepository::set_status(&db, incoming.id, ShareStatus::Active).await.unwrap();

    let token = common::federation::federation_jwt(&cfg, "a.test");
    let app =
        archypix_back::api::routes(cfg.clone()).with_state(common::test_app_state(db.clone(), &cfg));
    let item = |id: Uuid, owner: &str, picture_token: Uuid| {
        json!({
            "picture_id": id.to_string(), "picture_token": picture_token,
            "owner_username": owner, "owner_instance_domain": "b.test",
            "filename": null, "mime_type": null, "file_size": null, "width": null,
            "height": null, "captured_at": null
        })
    };
    common::seed_user(&db, "dave", "pass").await;
    let body = env(
        "pictures_announce",
        json!({
            "outgoing_share_id": outgoing_id, "tag_path": "vacation",
            "sender_username": "alice", "sender_instance": "a.test",
            "pictures": [
                item(private, "carol", Uuid::new_v4()),
                item(private, "carol", grant),
                item(granted, "dave", grant),
                item(granted, "carol", grant),
            ]
        }),
    );
    let resp = app.oneshot(post_fed(MSG, &token, &body)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let received: Vec<(String, String)> = sqlx::query_as(
        "SELECT remote_picture_id, owner_username FROM pictures WHERE local_user_id = $1",
    )
    .bind(bob)
    .fetch_all(&db)
    .await
    .unwrap();
    assert_eq!(received, [(granted.to_string(), "carol".to_string())]);
}

// ── message envelope: version + unknown type (feature 28 §5) ─────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn message_wrong_version_returns_426_with_receiver_version(db: PgPool) {
    let cfg = settings_b();
    let token = common::federation::federation_jwt(&cfg, "a.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            // Deliberately-wrong version on a well-formed body.
            &json!({
                "msg_version": 999,
                "type": "share_revoke",
                "outgoing_share_id": Uuid::new_v4()
            }),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::UPGRADE_REQUIRED);
    let body = crate::body_json(resp).await;
    assert_eq!(body["receiver_version"], 1);
    assert_eq!(body["message_type"], "share_revoke");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn message_unknown_type_returns_400(db: PgPool) {
    let cfg = settings_b();
    let token = common::federation::federation_jwt(&cfg, "a.test");
    let app = archypix_back::api::routes(archypix_back::infra::settings::test_settings_with(&[]))
        .with_state(common::test_app_state(db.clone(), &cfg));

    let resp = app
        .oneshot(post_fed(
            MSG,
            &token,
            &json!({ "msg_version": 1, "type": "not_a_verb" }),
        ))
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}
