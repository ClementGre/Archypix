//! Requests this backend makes to a URL or domain a peer named (07_security_audit.md §2.13). The
//! client's own rules are unit-tested in `clients::outbound`; here, the paths that must use it.

use crate::common::federation::{seed_backend_url, user_jwt};
use crate::common::{self, InMemoryCache, MockStorage};
use crate::{body_json, post_no_auth};

use archypix_back::infra::settings::{keys, test_settings_with};
use archypix_back::repository::picture::PictureRepository;
use archypix_back::repository::user_storage::UserStorageRepository;
use archypix_back::services::pictures::{self, PictureVariant, PresignFor};
use archypix_back::state::AppState;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tower::ServiceExt;
use uuid::Uuid;

pub(crate) static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A peer whose presigned URLs point at `file_host`, on its own port. Counts the file fetches.
async fn spawn_peer(file_host: &'static str) -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let fetches = Arc::new(AtomicUsize::new(0));
    let counter = fetches.clone();
    let app = Router::new()
        .route(
            "/api/federation/pictures/presign",
            post(move |Json(body): Json<Value>| async move {
                let urls: Vec<Value> = body["pictures"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| {
                        json!({ "picture_token": p["picture_token"],
                                "url": format!("http://{file_host}:{port}/file"), "expires_at": null })
                    })
                    .collect();
                Json(json!({ "urls": urls }))
            }),
        )
        .route(
            "/file",
            get(move || async move {
                counter.fetch_add(1, Ordering::SeqCst);
                "0123456789"
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await });
    (SocketAddr::from(([127, 0, 0, 1], port)), fetches)
}

/// Bob, holding a picture received from alice@a.test, declared as 1 byte. `peer` is Alice's backend.
struct Bob {
    id: Uuid,
    received: Uuid,
    state: AppState,
    storage: Arc<MockStorage>,
}

async fn bob_receiving_from(db: &PgPool, peer: SocketAddr) -> Bob {
    let settings = test_settings_with(&[
        ("GLOBAL_DOMAIN", "b.test"),
        ("FEDERATION_ALLOWED_PRIVATE_NETWORKS", "127.0.0.1"),
    ]);
    let bob = common::seed_user(db, "bob", "pass").await;
    let received = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO pictures (id, local_user_id, remote_picture_id, owner_username,
                owner_instance_domain, file_size, thumbnails_generated_at, exif_sync_status)
         VALUES ($1, $2, $3, 'alice', 'a.test', 1, now(), 'synced')",
    )
    .bind(received)
    .bind(bob)
    .bind(Uuid::new_v4().to_string())
    .execute(db)
    .await
    .unwrap();
    common::receive_from_peer(db, (bob, received), "alice", "a.test", Uuid::new_v4()).await;

    let cache = Arc::new(InMemoryCache::new());
    seed_backend_url(&cache, "alice", "a.test", &format!("http://{peer}")).await;
    let storage = Arc::new(MockStorage::new());
    let state =
        common::test_app_state_with_storage(db.clone(), &settings, cache, storage.clone());
    Bob { id: bob, received, state, storage }
}

/// Bob copies the picture. Returns the status, his stored bytes and their recorded size.
async fn copy_from(
    db: &PgPool,
    peer: SocketAddr,
    quota: Option<i64>,
) -> (StatusCode, Option<(Vec<u8>, i64)>) {
    let Bob { id: bob, received, state, storage } = bob_receiving_from(db, peer).await;
    UserStorageRepository::set_quota(db, bob, quota).await.unwrap();
    let settings = state.settings.clone();
    let app = archypix_back::api::routes(settings.clone()).with_state(state);
    let req = Request::post(format!("/api/authenticated/pictures/{received}/copy"))
        .header(header::AUTHORIZATION, format!("Bearer {}", user_jwt(&settings, "bob", bob)))
        .body(Body::empty())
        .unwrap();
    let resp = app.oneshot(req).await.unwrap();
    let status = resp.status();
    let copy: Option<(Uuid, i64)> = sqlx::query_as(
        "SELECT id, file_size FROM pictures WHERE local_user_id = $1 AND remote_picture_id IS NULL",
    )
    .bind(bob)
    .fetch_optional(db)
    .await
    .unwrap();
    let stored = copy.map(|(id, size)| {
        let key = archypix_back::infra::s3::picture_key(bob, id);
        (storage.get(&settings.get(keys::S3_BUCKET_PICTURES), &key).unwrap(), size)
    });
    (status, stored)
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_copy_from_a_peer_records_the_real_size(db: PgPool) {
    let (peer, _) = spawn_peer("127.0.0.1").await;
    let (status, stored) = copy_from(&db, peer, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored, Some((b"0123456789".to_vec(), 10)));
}

/// The declared size passes the quota, the real one does not.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_copy_from_a_peer_is_held_to_the_quota(db: PgPool) {
    let (peer, _) = spawn_peer("127.0.0.1").await;
    let (status, stored) = copy_from(&db, peer, Some(5)).await;
    assert_eq!((status, stored), (StatusCode::INSUFFICIENT_STORAGE, None));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_copy_does_not_fetch_from_a_private_address(db: PgPool) {
    let (peer, fetches) = spawn_peer("127.0.0.2").await;
    let (status, stored) = copy_from(&db, peer, None).await;
    assert_eq!((status, stored), (StatusCode::BAD_REQUEST, None));
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
}

/// Nor is such a URL handed to a worker.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_worker_is_not_given_a_private_address(db: PgPool) {
    for (host, given) in [("127.0.0.1", true), ("127.0.0.2", false)] {
        let (peer, _) = spawn_peer(host).await;
        sqlx::query("DELETE FROM users").execute(&db).await.unwrap();
        let Bob { received, state, .. } = bob_receiving_from(&db, peer).await;
        let pic = PictureRepository::find_by_id(&db, received).await.unwrap().unwrap();
        let url = pictures::presign_variant_for_picture(
            &db,
            state.cache.as_ref(),
            state.storage.as_ref(),
            &state.settings,
            &state.federation,
            &pic,
            PictureVariant::Large,
            PresignFor::Worker,
        )
        .await;
        assert_eq!(url.is_ok_and(|u| u.is_some()), given, "{host}");
    }
}

/// `auth/request` is open to anyone: it accepts plain domains only, does not relay what the named
/// host answered, and is limited per client.
#[sqlx::test(migrator = "MIGRATOR")]
async fn auth_request_is_guarded(db: PgPool) {
    let settings = test_settings_with(&[("FEDERATION_AUTH_RATE_MAX", "6")]);
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let ask = async |instance: &str| {
        let body = json!({ "requester_instance": instance, "username": "x", "scope": "federation",
                           "nonce": "n" });
        let resp = app
            .clone()
            .oneshot(post_no_auth("/api/federation/auth/request", &body))
            .await
            .unwrap();
        (resp.status(), body_json(resp).await["error"].to_string())
    };
    for instance in ["127.0.0.1", "localhost", "a.test:22", "u@a.test", "a.test/x?"] {
        assert_eq!(ask(instance).await.0, StatusCode::BAD_REQUEST, "{instance}");
    }
    let (status, error) = ask("nowhere.invalid").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(error.contains("could not be reached"), "{error}");
    assert_eq!(ask("nowhere.invalid").await.0, StatusCode::TOO_MANY_REQUESTS);
}
