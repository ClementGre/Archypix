//! Both bucket layouts through the paths that store, read and delete files: upload, worker, versions, copy,
//! WebDAV, purge and account deletion. In memory, or on a real server named by `TEST_S3_ENDPOINT`
//! (credentials `minioadmin`); there, each run leaves its buckets behind.

mod common;

use archypix_back::domain::auth::TokenType;
use archypix_back::domain::user_settings::{UserSettingsPatch, VersioningMode};
use archypix_back::infra::crypto::JwtService;
use archypix_back::infra::s3::{self, Kind, Storage};
use archypix_back::infra::settings::{demo_mode, keys, test_settings_with};
use archypix_back::repository::tag::TagRepository;
use archypix_back::repository::user_settings::UserSettingsRepository;
use archypix_back::routines::Routine;
use archypix_back::routines::purge_sweep::PurgeSweepRoutine;
use archypix_back::services::{hierarchy, pictures, storage, users};
use archypix_back::state::AppState;
use archypix_common::error::AppError;
use common::{Api, InMemoryCache, MockStorage, Mount, federation::admin_jwt};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A state on fresh buckets, laid out in one or in six.
async fn state(db: &PgPool, single: bool) -> AppState {
    let run = &Uuid::new_v4().simple().to_string()[..12];
    let named = |name: &str| format!("t{run}-{name}");
    let mut env = vec![("S3_BUCKET_STAGING", named("staging"))];
    if single {
        env.push(("S3_BUCKET", named("main")));
    } else {
        env.extend([
            ("S3_BUCKET_PICTURES", named("pictures")),
            ("S3_BUCKET_VERSIONS", named("versions")),
            ("S3_BUCKET_SMALL", named("small")),
            ("S3_BUCKET_MEDIUM", named("medium")),
            ("S3_BUCKET_LARGE", named("large")),
        ]);
    }
    let endpoint = std::env::var("TEST_S3_ENDPOINT").ok();
    env.extend(endpoint.iter().map(|e| ("S3_ENDPOINT", e.clone())));
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let settings = test_settings_with(&env);
    assert!(!demo_mode(&settings));
    let storage: Arc<dyn Storage> = match endpoint {
        Some(_) => Arc::new(s3::connect(&settings).await.unwrap()),
        None => Arc::new(MockStorage::new()),
    };
    let cache = Arc::new(InMemoryCache::new());
    common::test_app_state_with_storage(db.clone(), &settings, cache, storage)
}

/// The bucket and the key of a URL that [`MockStorage`] made.
fn mock_target(url: &str) -> Option<(&str, &str)> {
    let path = url.strip_prefix("http://mock-s3")?.split_once('/')?.1;
    path.split_once('?')?.0.split_once('/')
}

async fn stored(state: &AppState, bucket: &str, key: &str) -> Vec<u8> {
    let object = state.storage.get_object(bucket, key).await.unwrap();
    axum::body::to_bytes(object.body, 1024).await.unwrap().to_vec()
}

async fn put(state: &AppState, url: &str, bytes: &[u8]) {
    if let Some((bucket, key)) = mock_target(url) {
        state.storage.put_object(bucket, key, bytes.to_vec(), None).await.unwrap();
        return;
    }
    let sent = reqwest::Client::new().put(url).body(bytes.to_vec()).send().await.unwrap();
    let status = sent.status();
    assert!(status.is_success(), "{status}: {}", sent.text().await.unwrap());
}

async fn get(state: &AppState, url: &str) -> Vec<u8> {
    if let Some((bucket, key)) = mock_target(url) {
        return stored(state, bucket, key).await;
    }
    let sent = reqwest::get(url).await.unwrap();
    assert!(sent.status().is_success(), "{}", sent.status());
    sent.bytes().await.unwrap().to_vec()
}

/// Claim the next job of `kind`: what the worker is handed.
async fn claim(state: &AppState, kind: &str) -> Value {
    let s = &state.settings;
    let (back, global) = (s.get(keys::BACK_DOMAIN), s.get(keys::GLOBAL_DOMAIN));
    let token = JwtService::new(&s.get(keys::WORKER_JWT_SECRET), &back)
        .issue("worker", None, &global, TokenType::Worker, false, &back, 60)
        .unwrap();
    let worker = Api::on(state.clone(), token);
    let (status, job) =
        worker.request("GET", &format!("/api/worker/jobs/next?types={kind}"), None).await;
    assert_eq!(status, 200, "{job}");
    assert!(job["claim_token"].is_string(), "{job}");
    job
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn files_find_their_place_in_both_layouts(db: PgPool) {
    for single in [false, true] {
        let state = state(&db, single).await;
        files_find_their_place(&state, single).await;
    }
}

async fn files_find_their_place(state: &AppState, single: bool) {
    let (db, s) = (&state.db, &state.settings);
    let user = common::seed_user(db, "alice", "pw").await;
    let jwt = common::federation::user_jwt(s, "alice", user);
    let api = Api::on(state.clone(), jwt.clone());
    // Another user's files must survive all of this.
    let bob = Uuid::new_v4();
    for kind in Kind::ALL {
        let at = s3::picture(s, kind, bob, bob);
        state.storage.put_object(&at.bucket, &at.key, b"bob".to_vec(), None).await.unwrap();
    }
    let audit = async || {
        let admin = Api::on(state.clone(), admin_jwt(s, "admin", Uuid::new_v4()));
        let _ = state.cache.del(archypix_back::infra::redis::RedisKey::StorageAudit(user)).await;
        let uri = format!("/api/admin/users/{user}/storage-audit");
        let (status, body) = admin.request("GET", &uri, None).await;
        assert_eq!(status, 200, "{body}");
        let count = |kind: &str| body["buckets"][kind]["object_count"].as_i64().unwrap();
        [
            "pictures", "versions", "thumbnails_small", "thumbnails_medium", "thumbnails_large", "staging",
        ]
        .map(count)
    };

    // Upload.
    let slot = json!({ "filename": "a.jpg", "size": 5 });
    let (_, slot) = api.call("POST", "/pictures/uploads".into(), Some(slot)).await;
    let id: Uuid = slot["picture_id"].as_str().unwrap().parse().unwrap();
    let url = slot["presigned_url"].as_str().unwrap();
    if mock_target(url).is_none() {
        let longer = reqwest::Client::new().put(url).body("sixsix").send().await.unwrap();
        assert_eq!(longer.status(), 403, "the URL accepts the announced size only");
    }
    put(state, url, b"photo").await;
    assert_eq!(audit().await, [0, 0, 0, 0, 0, 1]);
    let done = json!({ "mime_type": "image/jpeg" });
    let (status, body) =
        api.call("POST", format!("/pictures/uploads/{id}/complete"), Some(done)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(audit().await, [1, 0, 0, 0, 0, 0]);
    storage::check_layout(db, state.storage.as_ref(), s).await.unwrap();

    // Fewer bytes than announced, on a storage that let them in.
    if mock_target(url).is_some() {
        let slot = json!({ "filename": "short.jpg", "size": 5 });
        let (_, slot) = api.call("POST", "/pictures/uploads".into(), Some(slot)).await;
        let id = slot["picture_id"].as_str().unwrap().to_string();
        put(state, slot["presigned_url"].as_str().unwrap(), b"phot").await;
        let done = json!({ "mime_type": "image/jpeg" });
        let (status, _) =
            api.call("POST", format!("/pictures/uploads/{id}/complete"), Some(done)).await;
        assert_eq!(status, 400);
        assert_eq!(audit().await, [1, 0, 0, 0, 0, 0]);
    }

    // The worker reads the original and writes the thumbnails, each read back as itself.
    let job = claim(state, "gen_thumbnail").await;
    assert_eq!(get(state, job["presigned_read"].as_str().unwrap()).await, b"photo");
    for size in ["small", "medium", "large"] {
        put(state, job["presigned_writes"][size].as_str().unwrap(), size.as_bytes()).await;
    }
    sqlx::query("UPDATE pictures SET thumbnails_generated_at = now(), exif_sync_status = 'synced' WHERE id = $1")
        .bind(id)
        .execute(db)
        .await
        .unwrap();
    let read = async |id: Uuid, variant: &str| {
        let url = pictures::presign_picture_variant(
            db,
            state.cache.as_ref(),
            state.storage.as_ref(),
            s,
            &state.federation,
            user,
            id,
            variant.parse().unwrap(),
        );
        get(state, &url.await.unwrap().unwrap()).await
    };
    for (variant, bytes) in
        [("original", "photo"), ("small", "small"), ("medium", "medium"), ("large", "large")]
    {
        assert_eq!(read(id, variant).await, bytes.as_bytes(), "{variant}");
    }
    assert_eq!(audit().await, [1, 0, 1, 1, 1, 0]);

    // An edit keeps the original as a version, then replaces it.
    let versioned =
        UserSettingsPatch { versioning_mode: Some(VersioningMode::FullVersioning), ..Default::default() };
    UserSettingsRepository::upsert(db, user, &versioned).await.unwrap();
    let edit = json!({ "exif": { "gps_lat": 48.8, "gps_lng": 2.3 } });
    let (status, body) = api.call("POST", format!("/pictures/{id}/edit"), Some(edit)).await;
    assert!(status.is_success(), "{status} {body}");
    let job = claim(state, "edit_picture").await;
    put(state, job["presigned_writes"]["output"].as_str().unwrap(), b"edited").await;
    assert_eq!(read(id, "original").await, b"edited");
    let version: Uuid = sqlx::query_scalar("SELECT id FROM picture_versions WHERE picture_id = $1")
        .bind(id)
        .fetch_one(db)
        .await
        .unwrap();
    let at = s3::version(s, user, id, version);
    assert_eq!(stored(state, &at.bucket, &at.key).await, b"photo");
    assert_eq!(audit().await, [1, 1, 1, 1, 1, 0]);

    // A copy has its own file.
    let (status, copy) = api.call("POST", format!("/pictures/{id}/copy"), None).await;
    assert_eq!(status, 200, "{copy}");
    let copy: Uuid = copy["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(read(copy, "original").await, b"edited");
    assert_eq!(audit().await, [2, 1, 1, 1, 1, 0]);

    // WebDAV: a new file, a save through a temporary one, and reading it.
    TagRepository::batch_assign(db, user, &[id], &["Photos".to_string()]).await.unwrap();
    let config = json!({ "safeDeleteMode": "singleBranch", "nodes": [
        { "id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true }
    ]});
    let mount = hierarchy::create_hierarchy(db, user, "Photos", &config).await.unwrap().id;
    let mount = Mount::open(state, user, mount).await;
    assert_eq!(mount.status("PUT", "Photos/w.jpg", b"first").await, 201);
    assert_eq!(audit().await[0], 3);
    assert_eq!(mount.status("PUT", "Photos/w.jpg.tmp", b"second").await, 201);
    assert_eq!(mount.status("MOVE", "Photos/w.jpg.tmp", b"").await, 204);
    let read_back = mount.send("GET", "Photos/w.jpg", vec![]).await;
    if let Some(url) = read_back.headers().get("location") {
        assert_eq!(get(state, url.to_str().unwrap()).await, b"second");
    } else {
        let bytes = axum::body::to_bytes(read_back.into_body(), 1024).await.unwrap();
        assert_eq!(&bytes[..], b"second");
    }

    assert_eq!(audit().await[5], 0);

    // Purged for good, then the account.
    sqlx::query("UPDATE pictures SET deleted_at = now() - INTERVAL '400 days' WHERE id = $1")
        .bind(id)
        .execute(db)
        .await
        .unwrap();
    let before = audit().await;
    let (unannounce, _) = common::test_task_queue(db, s);
    PurgeSweepRoutine::new(
        db.clone(),
        state.storage.clone(),
        state.cache.clone(),
        unannounce,
        s.clone(),
    )
    .run(())
    .await
    .unwrap();
    let after = audit().await;
    assert_eq!(after, [before[0] - 1, before[1] - 1, 0, 0, 0, 0]);
    users::delete_user(db, state.cache.as_ref(), state.storage.as_ref(), s, user).await.unwrap();
    for kind in Kind::ALL {
        let of = async |user| {
            let at = kind.of_user(s, user);
            state.storage.prefix_usage(&at.bucket, &at.key).await.unwrap().object_count
        };
        assert_eq!((of(user).await, of(bob).await), (0, 1), "{kind:?}");
    }
    let main = s.get(keys::S3_BUCKET);
    assert_eq!(main.is_some(), single);
    if let Some(main) = main {
        assert_eq!(state.storage.prefix_usage(&main, "").await.unwrap().object_count, 5);
    }
}

/// A server that has pictures does not start on settings that do not lead to them.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_layout_without_the_pictures_is_refused(db: PgPool) {
    let six = test_settings_with(&[]);
    let one = test_settings_with(&[("S3_BUCKET", "archypix-pictures")]);
    let forced =
        test_settings_with(&[("S3_BUCKET", "photos"), ("S3_ALLOW_MISSING_PICTURES", "true")]);
    let store = MockStorage::new();
    let check = async |s| storage::check_layout(&db, &store, s).await;
    let user = common::seed_user(&db, "alice", "pw").await;
    let seed = async || {
        let id = common::seed_picture(&db, user).await;
        sqlx::query("UPDATE pictures SET file_size = 5 WHERE id = $1").bind(id).execute(&db).await.unwrap();
        id
    };

    assert!(check(&one).await.is_ok(), "nothing to lose");
    let trashed = seed().await;
    sqlx::query("UPDATE pictures SET deleted_at = now() WHERE id = $1")
        .bind(trashed)
        .execute(&db)
        .await
        .unwrap();
    assert!(check(&one).await.is_ok(), "pictures in the trash are not looked for");

    let kept = seed().await;
    let at = s3::picture(&six, Kind::Original, user, kept);
    store.put_object(&at.bucket, &at.key, b"photo".to_vec(), None).await.unwrap();
    seed().await; // whose file is missing
    assert!(check(&six).await.is_ok());
    let refused = check(&one).await;
    assert!(matches!(&refused, Err(AppError::InternalServerError(e)) if e.contains("S3_BUCKET")));
    assert!(check(&forced).await.is_ok());

    store.down.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(check(&one).await.is_ok(), "a storage that does not answer proves nothing");
}

/// A bucket that was the staging one keeps its rule: pictures would not survive a day there.
#[tokio::test]
async fn a_bucket_with_the_staging_rule_is_refused() {
    use axum::http::{Method, StatusCode, Uri};
    // Just what `connect` asks of a store.
    let store = async |method: Method, uri: Uri| {
        let (code, body) = match (method, uri.path().trim_matches('/'), uri.query()) {
            (Method::GET, "", _) => (200, "<ListAllMyBucketsResult><Buckets/></ListAllMyBucketsResult>"),
            (Method::GET, "old-staging", Some(q)) if q.contains("lifecycle") => (
                200,
                "<LifecycleConfiguration><Rule><ID>expire-staging</ID><Status>Enabled</Status><Filter><Prefix/>\
                 </Filter><Expiration><Days>1</Days></Expiration></Rule></LifecycleConfiguration>",
            ),
            (Method::GET, "own-rule", Some(q)) if q.contains("lifecycle") => (
                200,
                "<LifecycleConfiguration><Rule><ID>versions</ID><Status>Enabled</Status><Filter><Prefix/>\
                 </Filter><Expiration><Days>1</Days></Expiration></Rule></LifecycleConfiguration>",
            ),
            (Method::GET, _, _) => (404, "<Error><Code>NoSuchLifecycleConfiguration</Code></Error>"),
            _ => (200, ""),
        };
        (StatusCode::from_u16(code).unwrap(), body)
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().fallback(store)).await });
    let connect = async |bucket: &str| {
        s3::connect(&test_settings_with(&[("S3_ENDPOINT", &url), ("S3_BUCKET", bucket)])).await.map(|_| ())
    };
    let refused = connect("old-staging").await.unwrap_err().to_string();
    assert!(refused.contains("old-staging") && refused.contains("expire-staging"), "{refused}");
    connect("photos").await.unwrap();
    connect("own-rule").await.unwrap();
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn ranged_reads_give_the_asked_bytes(db: PgPool) {
    let state = state(&db, true).await;
    let at = s3::picture(&state.settings, Kind::Original, Uuid::nil(), Uuid::nil());
    let bytes: Vec<u8> = (0..=255).collect();
    state.storage.put_object(&at.bucket, &at.key, bytes.clone(), None).await.unwrap();
    for (start, len, expected) in [(0, 10, 0..10), (200, 56, 200..256), (250, 100, 250..256)] {
        let read = state.storage.get_range(&at.bucket, &at.key, start, len).await.unwrap();
        assert_eq!(read, bytes[expected]);
    }
}
