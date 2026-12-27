//! Helpers shared by the integration-test binaries.
//!
//! Every binary compiles this module whole but uses only the part it needs, so unused-item
//! warnings here say nothing about the helper being dead.
#![allow(dead_code)]

pub mod federation;

use archypix_back::clients::federation::FederationClient;
use archypix_back::clients::outbound::OutboundClient;
use archypix_back::clients::resolver::ResolverClient;
use archypix_back::domain::routine::UnannounceInput;
use archypix_back::domain::share::ShareStatus;
use archypix_back::domain::tag::encode_sender_label;
use archypix_back::domain::validation::MIN_PASSWORD_LEN;
use archypix_back::infra::crypto::JwtService;
use archypix_back::infra::redis::{Cache, RedisKey};
use archypix_back::infra::s3::{self, Storage, StoredObject};
use archypix_back::infra::settings::keys;
use archypix_back::repository::share::{IncomingShareRepository, OutgoingShareRepository};
use archypix_back::repository::share_announcement::ShareAnnouncementRepository;
use archypix_back::repository::tag::TagRepository;
use archypix_back::routines::unannounce::UnannounceRoutine;
use archypix_back::routines::{self, RoutineHandle};
use archypix_back::state::{AppState, RoutineRegistry, Routines};
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use async_trait::async_trait;
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use uuid::Uuid;
// ── InMemoryCache ─────────────────────────────────────────────────────────────

pub struct InMemoryCache {
    store: Mutex<HashMap<String, String>>,
}

impl InMemoryCache {
    pub fn new() -> Self {
        Self {
            store: Mutex::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl Cache for InMemoryCache {
    async fn get_str(&self, key: RedisKey<'_>) -> Result<Option<String>, AppError> {
        Ok(self.store.lock().unwrap().get(&key.build()).cloned())
    }

    async fn set_str_ex(
        &self,
        key: RedisKey<'_>,
        value: &str,
        _ttl_secs: u64,
    ) -> Result<(), AppError> {
        self.store
            .lock()
            .unwrap()
            .insert(key.build(), value.to_string());
        Ok(())
    }

    async fn del(&self, key: RedisKey<'_>) -> Result<(), AppError> {
        self.store.lock().unwrap().remove(&key.build());
        Ok(())
    }

    async fn set_str_nx_ex(
        &self,
        key: RedisKey<'_>,
        value: &str,
        _ttl_secs: u64,
    ) -> Result<bool, AppError> {
        use std::collections::hash_map::Entry;
        match self.store.lock().unwrap().entry(key.build()) {
            Entry::Occupied(_) => Ok(false),
            Entry::Vacant(e) => {
                e.insert(value.to_string());
                Ok(true)
            }
        }
    }

    async fn scan_keys(&self, pattern: &str) -> Result<Vec<String>, AppError> {
        // Support the trailing-`*` glob used in production (`prefix:*` → prefix match).
        let prefix = pattern.strip_suffix('*').unwrap_or(pattern);
        Ok(self
            .store
            .lock()
            .unwrap()
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect::<Vec<_>>())
    }

    async fn incr_ex(&self, key: RedisKey<'_>, _ttl_secs: u64) -> Result<u64, AppError> {
        let mut store = self.store.lock().unwrap();
        let k = key.build();
        let next = store
            .get(&k)
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
            + 1;
        store.insert(k, next.to_string());
        Ok(next)
    }

    async fn sum_int_by_prefix(&self, prefix: &str) -> Result<i64, AppError> {
        Ok(self
            .store
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .filter_map(|(_, v)| v.parse::<i64>().ok())
            .sum())
    }
}

// ── MockStorage ───────────────────────────────────────────────────────────────

/// In-memory object store keyed by `bucket/key`. Enough to exercise the WebDAV write/read
/// taxonomy (upload, overwrite, version snapshot copy, proxy read) without a real S3.
#[derive(Default)]
pub struct MockStorage {
    objects: Mutex<HashMap<String, Vec<u8>>>,
    /// Listing fails, as on a storage that cannot be reached.
    pub down: std::sync::atomic::AtomicBool,
    /// Whole reads so far.
    pub gets: std::sync::atomic::AtomicUsize,
}

impl MockStorage {
    pub fn new() -> Self {
        Self::default()
    }
    fn obj_key(bucket: &str, key: &str) -> String {
        format!("{bucket}/{key}")
    }
    /// Test helper: how many objects `bucket` holds.
    pub fn count(&self, bucket: &str) -> usize {
        let prefix = format!("{bucket}/");
        self.objects.lock().unwrap().keys().filter(|k| k.starts_with(&prefix)).count()
    }
    /// Test helper: bytes currently stored at `bucket/key`, if any.
    pub fn get(&self, bucket: &str, key: &str) -> Option<Vec<u8>> {
        self.objects
            .lock()
            .unwrap()
            .get(&Self::obj_key(bucket, key))
            .cloned()
    }
    pub fn at(&self, at: &archypix_back::infra::s3::Location) -> Option<Vec<u8>> {
        self.get(&at.bucket, &at.key)
    }
}

#[async_trait]
impl Storage for MockStorage {
    async fn presign_get(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        Ok(format!("http://mock-s3/{bucket}/{key}?sig=get"))
    }
    async fn presign_put(
        &self,
        bucket: &str,
        key: &str,
        size: Option<i64>,
    ) -> Result<String, AppError> {
        let size = size.map(|s| format!("&size={s}")).unwrap_or_default();
        Ok(format!("http://mock-s3/{bucket}/{key}?sig=put{size}"))
    }
    async fn presign_get_worker(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        Ok(format!("http://mock-s3-worker/{bucket}/{key}?sig=get"))
    }
    async fn presign_put_worker(&self, bucket: &str, key: &str) -> Result<String, AppError> {
        Ok(format!("http://mock-s3-worker/{bucket}/{key}?sig=put"))
    }
    async fn copy_object(
        &self,
        src_bucket: &str,
        src_key: &str,
        dst_bucket: &str,
        dst_key: &str,
    ) -> Result<(), AppError> {
        let mut store = self.objects.lock().unwrap();
        if let Some(bytes) = store.get(&Self::obj_key(src_bucket, src_key)).cloned() {
            store.insert(Self::obj_key(dst_bucket, dst_key), bytes);
        }
        Ok(())
    }
    async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), AppError> {
        self.objects
            .lock()
            .unwrap()
            .remove(&Self::obj_key(bucket, key));
        Ok(())
    }

    async fn get_object(&self, bucket: &str, key: &str) -> Result<StoredObject, AppError> {
        self.gets.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let data = self.get(bucket, key).ok_or(AppError::NotFound)?;
        Ok(StoredObject { size: data.len() as u64, body: data.into() })
    }

    async fn get_range(
        &self,
        bucket: &str,
        key: &str,
        start: u64,
        len: u64,
    ) -> Result<Vec<u8>, AppError> {
        let bytes = self.get(bucket, key).ok_or(AppError::NotFound)?;
        Ok(bytes.into_iter().skip(start as usize).take(len as usize).collect())
    }
    async fn object_size(&self, bucket: &str, key: &str) -> Result<i64, AppError> {
        self.objects
            .lock()
            .unwrap()
            .get(&Self::obj_key(bucket, key))
            .map(|b| b.len() as i64)
            .ok_or(AppError::NotFound)
    }

    async fn put_object(
        &self,
        bucket: &str,
        key: &str,
        body: Vec<u8>,
        _content_type: Option<&str>,
    ) -> Result<(), AppError> {
        self.objects
            .lock()
            .unwrap()
            .insert(Self::obj_key(bucket, key), body);
        Ok(())
    }

    async fn put_object_file(
        &self,
        bucket: &str,
        key: &str,
        path: &std::path::Path,
        _content_type: Option<&str>,
    ) -> Result<(), AppError> {
        let body = std::fs::read(path)
            .map_err(|e| AppError::InternalServerError(format!("read temp file: {e}")))?;
        self.objects
            .lock()
            .unwrap()
            .insert(Self::obj_key(bucket, key), body);
        Ok(())
    }

    async fn delete_prefix(&self, bucket: &str, prefix: &str) -> Result<(), AppError> {
        let full = format!("{bucket}/{prefix}");
        self.objects.lock().unwrap().retain(|k, _| !k.starts_with(&full));
        Ok(())
    }

    async fn prefix_usage(
        &self,
        bucket: &str,
        prefix: &str,
    ) -> Result<archypix_back::infra::s3::PrefixUsage, AppError> {
        if self.down.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(AppError::InternalServerError("unreachable".to_string()));
        }
        let full = format!("{bucket}/{prefix}");
        let store = self.objects.lock().unwrap();
        let mut usage = archypix_back::infra::s3::PrefixUsage::default();
        for (k, v) in store.iter() {
            if k.starts_with(&full) {
                usage.object_count += 1;
                usage.total_bytes += v.len() as i64;
            }
        }
        Ok(usage)
    }
}

// ── Federation helper ─────────────────────────────────────────────────────────

/// Build a FederationClient backed by a fresh InMemoryCache.
/// Returns the client and its underlying cache so tests can inspect/mutate it.
pub fn make_federation(settings: &Arc<Settings>) -> (FederationClient, Arc<InMemoryCache>) {
    let cache = Arc::new(InMemoryCache::new());
    let fed = FederationClient::new(
        OutboundClient::from_settings(settings).unwrap(),
        settings.clone(),
        JwtService::new(
            &settings.get(keys::JWT_SECRET),
            &settings.get(keys::BACK_DOMAIN),
        ),
        cache.clone(),
    );
    (fed, cache)
}

/// Build an `Unannounce` routine handle (with its runtime spawned) and a disconnected pipeline
/// handle for tests that exercise share announce/unannounce delivery. The routine executes
/// same-backend unannounces against the DB; cross-instance ones attempt HTTP and fail harmlessly
/// (errors are logged). The pipeline handle is disconnected — tests drive the pipeline explicitly
/// via `run_once_for_user`.
pub fn test_task_queue(
    db: &PgPool,
    settings: &Arc<Settings>,
) -> (RoutineHandle<UnannounceInput>, RoutineHandle<Uuid>) {
    let (fed, _cache) = make_federation(settings);
    test_task_queue_with_federation(db, settings, fed)
}

/// Like [`test_task_queue`] but uses the supplied `FederationClient` — pass one that shares a
/// server's cache (e.g. from `federation::make_client`) so cross-instance announce/unannounce
/// delivery can resolve the remote backend and reuse granted tokens.
pub fn test_task_queue_with_federation(
    db: &PgPool,
    settings: &Arc<Settings>,
    federation: FederationClient,
) -> (RoutineHandle<UnannounceInput>, RoutineHandle<Uuid>) {
    let pipeline = RoutineHandle::<Uuid>::disconnected();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (queue, runtime) = routines::spawn(
        UnannounceRoutine::new(db.clone(), federation, settings.clone(), pipeline.clone()),
        shutdown_rx,
    );
    // Keep the runtime alive for the test process and let same-backend / cross-instance unannounces run.
    std::mem::forget(_shutdown_tx);
    tokio::spawn(runtime);
    (queue, pipeline)
}

// ── Full AppState helper ──────────────────────────────────────────────────────

/// Build a test `AppState` with an externally supplied `cache`.
///
/// Useful when the test needs to inspect or pre-seed the cache before and after
/// requests (e.g., federation contract tests where backend URLs are pre-seeded
/// so resolver calls are bypassed).
pub fn test_app_state_with_cache(
    db: PgPool,
    settings: &Arc<Settings>,
    cache: Arc<dyn Cache>,
) -> AppState {
    test_app_state_with_storage(db, settings, cache, Arc::new(MockStorage::new()))
}

/// Like [`test_app_state_with_cache`] but with a caller-supplied storage backend, so a test can
/// hold an `Arc<MockStorage>` and inspect the bytes written (used by the WebDAV VFS tests).
pub fn test_app_state_with_storage(
    db: PgPool,
    settings: &Arc<Settings>,
    cache: Arc<dyn Cache>,
    storage: Arc<dyn Storage>,
) -> AppState {
    let jwt = JwtService::new(
        &settings.get(keys::JWT_SECRET),
        &settings.get(keys::BACK_DOMAIN),
    );
    let worker_jwt = JwtService::new(
        &settings.get(keys::WORKER_JWT_SECRET),
        &settings.get(keys::BACK_DOMAIN),
    );
    let resolver_jwt = JwtService::new(
        &settings.get(keys::RESOLVER_JWT_SECRET).unwrap_or_default(),
        &settings.get(keys::BACK_DOMAIN),
    );

    let federation = FederationClient::new(
        OutboundClient::from_settings(settings).unwrap(),
        settings.clone(),
        jwt.clone(),
        cache.clone(),
    );
    let resolver = ResolverClient::new(
        reqwest::Client::new(),
        settings.clone(),
        resolver_jwt,
        jwt.clone(),
    )
    .unwrap();

    // Run the unannounce routine so same-backend / cross-instance unannounce triggers execute.
    let (unannounce, pipeline) = test_task_queue_with_federation(&db, settings, federation.clone());
    let routines = Routines {
        pipeline,
        exif_drain: RoutineHandle::disconnected(),
        exif_recheck: RoutineHandle::disconnected(),
        incomplete_scan: RoutineHandle::disconnected(),
        tag_rename: RoutineHandle::disconnected(),
        unannounce,
        ml_drain: RoutineHandle::disconnected(),
        models: Default::default(),
    };

    AppState::new(
        settings.clone(),
        db,
        cache,
        jwt,
        worker_jwt,
        storage,
        federation,
        resolver,
        routines,
        RoutineRegistry::empty(),
        Arc::new(archypix_back::services::ml::text::TextEncoder::stub()),
    )
}

/// Build a test `AppState` with a fresh `InMemoryCache`.
///
/// Uses `MockStorage` (no S3). The task-queue runner is dropped immediately —
/// tasks submitted during tests are silently ignored.
pub fn test_app_state(db: PgPool, settings: &Arc<Settings>) -> AppState {
    let cache: Arc<dyn Cache> = Arc::new(InMemoryCache::new());
    test_app_state_with_cache(db, settings, cache)
}

/// The `ConnectInfo` production gets from `into_make_service_with_connect_info`, for `oneshot` requests
/// to routes that read the client address.
pub fn local_peer() -> axum::extract::ConnectInfo<std::net::SocketAddr> {
    axum::extract::ConnectInfo(([127, 0, 0, 1], 12345).into())
}

/// The authenticated API router acting as one user, for endpoint tests.
pub struct Api {
    app: axum::Router,
    token: String,
}

impl Api {
    pub fn new(db: &PgPool, username: &str, user_id: Uuid) -> Self {
        let settings = archypix_back::infra::settings::test_settings_with(&[]);
        let token = federation::user_jwt(&settings, username, user_id);
        Self::with(db, &settings, token)
    }

    /// The whole router on `settings`, sending `token` as the bearer.
    pub fn with(db: &PgPool, settings: &Arc<Settings>, token: String) -> Self {
        Self::on(test_app_state(db.clone(), settings), token)
    }

    pub fn on(state: AppState, token: String) -> Self {
        let app = archypix_back::api::routes(state.settings.clone()).with_state(state);
        Self { app, token }
    }

    /// `method /api/authenticated{uri}` with an optional JSON body: the status and the JSON reply
    /// (`Null` when the body is not JSON).
    pub async fn call(
        &self,
        method: &'static str,
        uri: String,
        body: Option<serde_json::Value>,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        self.request(method, &format!("/api/authenticated{uri}"), body)
            .await
    }

    /// `method {path}` (any route) with an optional JSON body.
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> (axum::http::StatusCode, serde_json::Value) {
        use axum::body::Body;
        use axum::http::{Request, header};
        use tower::ServiceExt;
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .header(header::CONTENT_TYPE, "application/json")
            .extension(local_peer())
            .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
            .unwrap();
        let resp = self.app.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }
}

/// Build an `AppState` whose storage is an inspectable `MockStorage`.
pub fn state_with_storage(db: PgPool) -> (AppState, Arc<MockStorage>) {
    let cfg = archypix_back::infra::settings::test_settings_with(&[]);
    let storage = Arc::new(MockStorage::new());
    let cache: Arc<dyn Cache> = Arc::new(InMemoryCache::new());
    let dyn_storage: Arc<dyn Storage> = storage.clone();
    let state = test_app_state_with_storage(db, &cfg, cache, dyn_storage);
    (state, storage)
}

/// Issue a short-lived worker JWT for `worker_id`.
pub fn worker_token(settings: &Settings) -> String {
    let jwt = JwtService::new(
        &settings.get(keys::WORKER_JWT_SECRET),
        &settings.get(keys::BACK_DOMAIN),
    );
    jwt.issue(
        "test-worker-01",
        None,
        &settings.get(keys::GLOBAL_DOMAIN),
        archypix_back::domain::auth::TokenType::Worker,
        false,
        &settings.get(keys::BACK_DOMAIN),
        3600,
    )
    .unwrap()
}

/// A mirror of `Photos` (keepDir=true) plus a writable `query` node `Lower` used for the
/// case-fold test. `safeDeleteMode` lets each test pick its delete semantics.
pub fn mirror_config(safe_delete: &str) -> serde_json::Value {
    serde_json::json!({
        "safeDeleteMode": safe_delete,
        "nodes": [
            {"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true}
        ]
    })
}

pub async fn make_hierarchy(db: &PgPool, user: Uuid, cfg: serde_json::Value) -> Uuid {
    archypix_back::services::hierarchy::create_hierarchy(db, user, "Photos", &cfg)
        .await
        .unwrap()
        .id
}

/// A WebDAV client of one hierarchy named `Photos`.
pub struct Mount {
    pub app: axum::Router,
    auth: String,
}

impl Mount {
    /// Mount `hierarchy` as alice, with its current token.
    pub async fn open(state: &AppState, user: Uuid, hierarchy: Uuid) -> Self {
        use base64::Engine as _;
        let info =
            archypix_back::services::hierarchy::get_webdav_info(&state.db, &state.settings, user, hierarchy)
                .await
                .unwrap();
        let credentials = format!("alice:{}", info.token);
        let auth = base64::engine::general_purpose::STANDARD.encode(credentials);
        Self {
            app: archypix_back::api::routes(state.settings.clone()).with_state(state.clone()),
            auth: format!("Basic {auth}"),
        }
    }

    pub async fn send(&self, method: &str, path: &str, body: Vec<u8>) -> axum::response::Response {
        self.send_with(method, path, &[], body).await
    }

    pub async fn send_with(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> axum::response::Response {
        use tower::ServiceExt;
        let req = headers
            .iter()
            .fold(axum::http::Request::builder(), |req, (name, value)| req.header(*name, *value))
            .method(method)
            .uri(format!("/webdav/photos/{path}"))
            .header("Authorization", &self.auth)
            .header("Depth", "0")
            .header("Destination", format!("/webdav/photos/{}", path.trim_end_matches(".tmp")))
            .body(axum::body::Body::from(body))
            .unwrap();
        self.app.clone().oneshot(req).await.unwrap()
    }

    pub async fn status(&self, method: &str, path: &str, body: &[u8]) -> u16 {
        self.send(method, path, body.to_vec()).await.status().as_u16()
    }
}

// ── DB helpers ────────────────────────────────────────────────────────────────

pub async fn seed_user(db: &PgPool, username: &str, password: &str) -> Uuid {
    // Pad short fixture passwords so they satisfy the production password policy. Login tests use
    // their own (already-compliant) passwords, so this only affects users that are never logged in.
    let password = if password.chars().count() < MIN_PASSWORD_LEN {
        format!("{password}_seedpw01")
    } else {
        password.to_string()
    };
    let new = archypix_back::services::users::NewUser {
        username,
        email: &format!("{username}@test.com"),
        display_name: username,
        password: &password,
        ..Default::default()
    };
    archypix_back::services::users::create_user(db, new)
    .await
    .unwrap()
    .id
}

/// Insert a bare user row and return its ID. Unlike [`seed_user`] this skips `create_user`, so
/// there is no password hash — use it when the test never logs the user in.
pub async fn seed_user_bare(db: &PgPool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query!(
        "INSERT INTO users (id, username, email, display_name) VALUES ($1, $2, $3, $4)",
        id,
        format!("u_{}", &id.to_string()[..8]),
        format!("{}@t.com", id),
        "T",
    )
    .execute(db)
    .await
    .unwrap();
    id
}

/// Insert a bare picture row for `user_id` and return its ID.
pub async fn seed_picture(db: &PgPool, user_id: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query!(
        "INSERT INTO pictures (id, local_user_id, exif_sync_status) VALUES ($1, $2, 'synced')",
        id,
        user_id,
    )
    .execute(db)
    .await
    .unwrap();
    id
}

/// Insert a fully-populated owned picture (filename, mime, size, hash) with `bytes` stored in the
/// pictures bucket, assign `tag`, and return its id.
pub async fn seed_full_picture(
    state: &AppState,
    user: Uuid,
    filename: &str,
    mime: &str,
    bytes: &[u8],
    tag: &str,
) -> Uuid {
    let id = Uuid::new_v4();
    let hash = archypix_common::hash::hash_bytes(&bytes.to_vec()).unwrap();
    sqlx::query!(
        "INSERT INTO pictures (id, local_user_id, filename, mime_type, file_size, file_hash, exif_sync_status) \
         VALUES ($1, $2, $3, $4, $5, $6, 'synced')",
        id,
        user,
        filename,
        mime,
        bytes.len() as i64,
        hash,
    )
    .execute(&state.db)
    .await
    .unwrap();
    TagRepository::batch_assign(&state.db, user, &[id], &[tag.to_string()])
        .await
        .unwrap();
    let at = s3::picture(&state.settings, s3::Kind::Original, user, id);
    state
        .storage
        .put_object(
            &at.bucket,
            &at.key,
            bytes.to_vec(),
            Some(mime),
        )
        .await
        .unwrap();
    id
}

/// Insert an owned picture with its thumbnails generated and `content_hash` set (so its `ml_key` is
/// `{content_hash}:1`).
pub async fn seed_thumbnailed_picture(db: &PgPool, user_id: Uuid, content_hash: &str) -> Uuid {
    let id = seed_picture(db, user_id).await;
    sqlx::query(
        "UPDATE pictures SET content_hash = $2, thumbnails_generated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(content_hash)
    .execute(db)
    .await
    .unwrap();
    id
}

/// A valid analysis under the current model set, with `faces` eligible faces (unit vectors).
pub fn stub_analysis(faces: usize) -> archypix_common::transfer::MlAnalysis {
    use archypix_common::transfer::{MlAnalysis, MlFace};
    let unit = |dim: usize, i: usize| {
        let mut v = vec![0.0; dim];
        v[i % dim] = 1.0;
        v
    };
    MlAnalysis {
        model_set: archypix_ml::MODEL_SET.into(),
        embedding: unit(archypix_ml::IMAGE_EMBEDDING_DIM, 0),
        faces: (0..faces)
            .map(|i| MlFace {
                bbox: [0.1, 0.2, 0.3, 0.4],
                landmarks: [0.5; 10],
                score: 0.9,
                eligible: true,
                embedding: unit(archypix_ml::FACE_EMBEDDING_DIM, i),
            })
            .collect(),
    }
}

/// Insert a picture for `user_id` and assign it `tag` (ltree format, e.g. `"vacation"`).
pub async fn seed_picture_with_tag(db: &PgPool, user_id: Uuid, tag: &str) -> Uuid {
    use archypix_back::repository::tag::TagRepository;
    let pic_id = seed_picture(db, user_id).await;
    TagRepository::batch_assign(db, user_id, &[pic_id], &[tag.to_string()])
        .await
        .unwrap();
    pic_id
}

/// Add a pipeline-sourced (`rule`) tag row. Unlike `batch_assign` it keeps a redundant ancestor
/// alongside a deeper manual tag, which is how the two rows coexist in practice.
pub async fn add_pipeline_tag(db: &PgPool, picture_id: Uuid, tag: &str) {
    sqlx::query(
        "INSERT INTO tags (picture_id, tag_path, source, source_id) \
         VALUES ($1, $2::text::ltree, 'rule'::tag_source, $3)",
    )
    .bind(picture_id)
    .bind(tag)
    .bind(Uuid::new_v4())
    .execute(db)
    .await
    .unwrap();
}

/// Count received (non-owned) picture rows for `user_id`.
pub async fn count_received_pictures(db: &PgPool, user_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM pictures WHERE local_user_id = $1 AND remote_picture_id IS NOT NULL",
    )
    .bind(user_id)
    .fetch_one(db)
    .await
    .unwrap()
}

/// Back a hand-seeded same-backend received row with its owner's grant: an active share on both sides
/// and one token. Each side is `(user id, username, picture id)`.
pub async fn grant_received(
    db: &PgPool,
    owner: (Uuid, &str, Uuid),
    recipient: (Uuid, &str, Uuid),
    domain: &str,
) {
    let share = OutgoingShareRepository::create(
        db, owner.0, "Shared", "Test share", None, recipient.1, domain, false, false, false, None,
    )
    .await
    .unwrap();
    let token = ShareAnnouncementRepository::insert(db, share.id, owner.2).await.unwrap();
    receive_from_peer(db, (recipient.0, recipient.2), owner.1, domain, token).await;
}

/// Tag a hand-seeded received row `(user id, picture id)` under an active incoming share, with `token`.
pub async fn receive_from_peer(
    db: &PgPool,
    recipient: (Uuid, Uuid),
    sender: &str,
    domain: &str,
    token: Uuid,
) {
    let incoming = IncomingShareRepository::create(
        db, recipient.0, sender, domain, "Test share", None, Uuid::new_v4(), false, false, false,
        None, None,
    )
    .await
    .unwrap();
    IncomingShareRepository::set_status(db, incoming.id, ShareStatus::Active).await.unwrap();
    let tag = shared_to_me_tag(sender, domain, "Shared");
    TagRepository::assign_incoming_share_tag(db, recipient.1, &tag, incoming.id, token)
        .await
        .unwrap();
}

/// Return all tag paths on all received pictures for `user_id`.
pub async fn received_picture_tags(db: &PgPool, user_id: Uuid) -> Vec<String> {
    let rows: Vec<Option<String>> = sqlx::query_scalar(
        r#"SELECT t.tag_path::text
           FROM tags t
           JOIN pictures p ON p.id = t.picture_id
           WHERE p.local_user_id = $1 AND p.remote_picture_id IS NOT NULL"#,
    )
    .bind(user_id)
    .fetch_all(db)
    .await
    .unwrap();
    rows.into_iter().flatten().collect()
}

/// The ltree path of a SharedToMe tag for a share from `sender@sender_instance` of `shared_tag`.
pub fn shared_to_me_tag(sender_username: &str, sender_instance: &str, shared_tag: &str) -> String {
    let label = encode_sender_label(sender_username, sender_instance);
    if shared_tag.is_empty() {
        format!("SharedToMe.{label}")
    } else {
        format!("SharedToMe.{label}.{shared_tag}")
    }
}

/// One full pipeline pass for `user` (stub text encoder, no model routine).
pub async fn run_pipeline(db: &PgPool, user_id: Uuid) {
    let settings = archypix_back::infra::settings::test_settings_with(&[]);
    let (fed, cache) = make_federation(&settings);
    let waker = RoutineHandle::<Uuid>::disconnected();
    archypix_back::routines::pipeline::run_once_for_user(
        db,
        &fed,
        cache.as_ref(),
        &settings,
        &waker,
        user_id,
    )
    .await
    .unwrap();
}

/// The stub text encoder's embedding of `text` (`archypix_ml::stub`).
pub fn text_vector(text: &str) -> Vec<f32> {
    archypix_ml::stub::hashed_unit_vector(text.as_bytes(), archypix_ml::IMAGE_EMBEDDING_DIM)
}

/// `normalise((1 - t)·a + t·b)`.
pub fn mix(a: &[f32], b: &[f32], t: f32) -> Vec<f32> {
    let v: Vec<f32> = a
        .iter()
        .zip(b)
        .map(|(a, b)| (1.0 - t) * a + t * b)
        .collect();
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.into_iter().map(|x| x / n).collect()
}

/// An owned, thumbnailed picture analysed with image `embedding` (no faces).
pub async fn seed_analysed_picture(
    db: &PgPool,
    user_id: Uuid,
    content_hash: &str,
    embedding: Vec<f32>,
) -> Uuid {
    let id = seed_thumbnailed_picture(db, user_id, content_hash).await;
    record_embedding(db, id, content_hash, embedding).await;
    id
}

/// Record an analysis with image `embedding` for the key `{content_hash}:1`.
pub async fn record_embedding(
    db: &PgPool,
    picture_id: Uuid,
    content_hash: &str,
    embedding: Vec<f32>,
) {
    record_analysis_for(db, picture_id, &format!("{content_hash}:1"), embedding, &[]).await;
}

/// A unit face embedding (512-d) from `(axis, weight)` parts.
pub fn face_vector(parts: &[(usize, f32)]) -> Vec<f32> {
    let mut v = vec![0.0; archypix_ml::FACE_EMBEDDING_DIM];
    parts.iter().for_each(|(a, w)| v[*a] = *w);
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter().map(|x| x / n).collect()
}

/// An owned, thumbnailed picture analysed with eligible `faces` (face `i` boxed at `x = 0.2·i`).
pub async fn seed_face_picture(
    db: &PgPool,
    user_id: Uuid,
    content_hash: &str,
    faces: &[Vec<f32>],
) -> Uuid {
    let id = seed_thumbnailed_picture(db, user_id, content_hash).await;
    record_analysis_for(
        db,
        id,
        &format!("{content_hash}:1"),
        text_vector("face"),
        faces,
    )
    .await;
    id
}

/// Record an analysis for `ml_key` with image `embedding` and eligible `faces`.
pub async fn record_analysis_for(
    db: &PgPool,
    picture_id: Uuid,
    ml_key: &str,
    embedding: Vec<f32>,
    faces: &[Vec<f32>],
) {
    let analysis = archypix_common::transfer::MlAnalysis {
        model_set: archypix_ml::MODEL_SET.into(),
        embedding,
        faces: faces
            .iter()
            .enumerate()
            .map(|(i, e)| archypix_common::transfer::MlFace {
                bbox: [0.2 * i as f32, 0.1, 0.15, 0.15],
                landmarks: [0.5; 10],
                score: 0.95,
                eligible: true,
                embedding: e.clone(),
            })
            .collect(),
    };
    let cfg = archypix_back::domain::job::MlAnalyzeConfig {
        picture_id,
        ml_key: ml_key.to_string(),
        orientation: 1,
        faces: true,
    };
    let mut conn = db.acquire().await.unwrap();
    archypix_back::services::ml::record_analysis(&mut conn, &cfg, Some(&analysis))
        .await
        .unwrap();
}

/// A concepts model with one top-level concept per `concepts` label (prompt = the label in lower
/// case, threshold 0.5) and its primary tree at `root`. Returns `(model_id, service_id)`.
pub async fn seed_concepts_tree(
    db: &PgPool,
    user_id: Uuid,
    root: &str,
    concepts: &[&str],
    unmatched: Option<&str>,
) -> (Uuid, Uuid) {
    use archypix_back::domain::grouping::concepts::ConceptData;
    use archypix_back::services::grouping::board;
    let model = board::create_model(
        db,
        user_id,
        board::NewModel {
            kind: archypix_back::domain::grouping::GroupingKind::Concepts,
            name: root.into(),
            requires: vec![],
            excludes: vec![],
            settings: None,
        },
    )
    .await
    .unwrap()
    .id;
    for c in concepts {
        let data = ConceptData {
            prompts: vec![c.to_lowercase()],
            threshold: Some(0.5),
            ..Default::default()
        };
        let group = board::NewGroup {
            slug: c.to_string(),
            parent_id: None,
            data,
        };
        board::create_group(db, user_id, model, group)
            .await
            .unwrap();
    }
    let extra = serde_json::json!({"unmatched": unmatched});
    let svc = seed_grouping_tree(db, user_id, model, root, extra)
        .await
        .unwrap();
    (model, svc)
}

/// A `grouping` tree of `model` at `root` (`extra` options), through the API's validation.
pub async fn seed_grouping_tree(
    db: &PgPool,
    user_id: Uuid,
    model: Uuid,
    root: &str,
    extra: serde_json::Value,
) -> Result<Uuid, archypix_common::error::AppError> {
    use archypix_back::domain::tagging::{NewService, ServiceConfig, ServiceType};
    use archypix_common::error::AppError;
    let mut raw = serde_json::json!({"model_id": model, "root": root});
    raw.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let ServiceConfig::Grouping(cfg) =
        ServiceConfig::parse(ServiceType::Grouping, &raw).map_err(AppError::BadRequest)?
    else {
        unreachable!()
    };
    let cfg = archypix_back::services::grouping::validate_tree(db, user_id, None, cfg).await?;
    let svc = archypix_back::repository::tagging::TaggingServiceRepository::create(
        db,
        user_id,
        ServiceType::Grouping,
        &NewService::default(),
        &serde_json::to_value(cfg).unwrap(),
    )
    .await?;
    Ok(svc.id)
}

/// `(path, source)` tag rows of a picture, sorted.
pub async fn tag_rows(db: &PgPool, picture: Uuid) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT tag_path::text, source::text FROM tags WHERE picture_id = $1 ORDER BY 1, 2",
    )
    .bind(picture)
    .fetch_all(db)
    .await
    .unwrap()
}

/// One `(path, source)` row, as [`tag_rows`] lists them.
pub fn tag_row(path: &str, source: &str) -> (String, String) {
    (path.into(), source.into())
}

/// Assign a manual tag.
pub async fn add_manual_tag(db: &PgPool, user: Uuid, picture: Uuid, tag: &str) {
    archypix_back::repository::tag::TagRepository::batch_assign(
        db,
        user,
        &[picture],
        &[tag.to_string()],
    )
    .await
    .unwrap();
}

/// Remove `tag` from `pictures` through the user-intent batch path (rejections, §10.3).
pub async fn remove_tag(
    db: &PgPool,
    user: Uuid,
    pictures: &[Uuid],
    tag: &str,
    dry_run: bool,
) -> archypix_back::services::tags::TagBatchOutcome {
    use archypix_back::repository::picture::ResolvedSelection;
    let cache = InMemoryCache::new();
    archypix_back::services::tags::batch_edit_tags(
        db,
        &cache as &dyn Cache,
        &RoutineHandle::disconnected(),
        user,
        &ResolvedSelection::explicit(pictures.to_vec()),
        &[],
        &[tag.to_string()],
        dry_run,
    )
    .await
    .unwrap()
}

/// A bare picture captured at `at` (`YYYY-MM-DD HH:MM:SS`), geotagged at `gps`.
pub async fn seed_dated_picture(
    db: &PgPool,
    user_id: Uuid,
    at: chrono::NaiveDateTime,
    gps: Option<(f64, f64)>,
) -> Uuid {
    let id = seed_picture(db, user_id).await;
    sqlx::query("UPDATE pictures SET captured_at = $2, gps_lat = $3, gps_lng = $4 WHERE id = $1")
        .bind(id)
        .bind(at)
        .bind(gps.map(|g| g.0))
        .bind(gps.map(|g| g.1))
        .execute(db)
        .await
        .unwrap();
    id
}
