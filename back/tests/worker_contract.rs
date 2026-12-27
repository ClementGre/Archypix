//! Worker-backend HTTP contract test.
//!
//! Spins up the full Axum router (with a real Postgres DB, InMemoryCache, and
//! MockStorage) and drives the entire worker API via `tower::ServiceExt::oneshot`.
//! No network binding is needed — requests go through the in-process service.
//!
//! Covered scenarios:
//!  1. Claim a `gen_thumbnail` job  → correct job_id, claim_token, presigned URLs
//!  2. Second claim attempt         → `null` (job already claimed)
//!  3. Complete with correct token  → `204 No Content`; job row is `completed`
//!  4. Stale complete replay        → `409 Conflict`
//!  5. Fail path (permanent)        → `204`; job row is `failed`
//!  6. Fail with wrong token        → `409 Conflict`

mod common;

use archypix_back::domain::job::{FullExif, JobConfig, JobStatus, MlAnalyzeConfig};
use archypix_back::domain::picture::ExifSyncStatus;
use archypix_back::routines::{self, Routine, RoutineHandle};
use archypix_back::infra::settings::{keys, test_settings_with};
use archypix_back::repository::job::JobRepository;
use archypix_back::repository::picture::PictureRepository;
use archypix_back::services::jobs::enqueue_thumbnail_job;
use common::worker_token;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::Value;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

// ── helpers ───────────────────────────────────────────────────────────────────

/// Build a GET request with an optional JSON body to `/api/worker/…`.
fn get(uri: &str, bearer: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .body(Body::empty())
        .unwrap()
}

/// Build a POST request with a JSON body to `/api/worker/…`.
fn post_json(uri: &str, bearer: &str, body: &Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(body).unwrap()))
        .unwrap()
}

/// Collect and parse the response body as JSON.
async fn json_body(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

// ── contract tests ────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn worker_claim_complete_cycle(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);

    // Seed: user + picture + pending gen_thumbnail job
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    // The uploader declared another hash than the worker computes: logged, and no reason to fail.
    PictureRepository::set_file_hash(&db, pic_id, "declared", None).await.unwrap();
    let job = enqueue_thumbnail_job(&db, alice_id, pic_id, true, Some("declared"))
        .await
        .unwrap();

    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    // ── 1. Claim the job ──────────────────────────────────────────────────────
    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=gen_thumbnail", &token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "claim must succeed");

    let body = json_body(resp).await;
    assert_eq!(body["job_id"].as_str().unwrap(), job.id.to_string());
    let claim_token: Uuid = body["claim_token"]
        .as_str()
        .unwrap()
        .parse()
        .expect("claim_token must be a UUID");
    // MockStorage returns non-empty presigned URLs
    assert!(
        body["presigned_read"]
            .as_str()
            .unwrap_or("")
            .starts_with("http://"),
        "presigned_read must be populated"
    );

    // ── 2. Second claim on same job type → null (already processing) ──────────
    let resp2 = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=gen_thumbnail", &token))
        .await
        .unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    let body2 = json_body(resp2).await;
    assert!(
        body2.is_null(),
        "second claim must return null — job already processing"
    );

    // ── 3. Complete with correct claim_token → 204 ────────────────────────────
    // No `exif` in the body (e.g. a GIF) — decoded width/height must still be applied.
    let complete_body = serde_json::json!({
        "claim_token": claim_token,
        "outcome": "done",
        "job": "gen_thumbnail",
        "thumbnails_generated": true,
        "file_hash": "abc123deadbeef",
        "file_size": 204800,
        "width": 800,
        "height": 600
    });
    let resp3 = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{}/respond", job.id),
            &token,
            &complete_body,
        ))
        .await
        .unwrap();
    assert_eq!(
        resp3.status(),
        StatusCode::NO_CONTENT,
        "complete must return 204"
    );

    // DB: job must be completed
    let completed = JobRepository::find_by_id(&db, job.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(completed.status, JobStatus::Completed);
    let picture = PictureRepository::find_by_id(&db, pic_id).await.unwrap().unwrap();
    assert_eq!(picture.file_hash.as_deref(), Some("abc123deadbeef"));

    // DB: decoded dimensions applied even without an `exif` payload.
    let (w, h): (Option<i32>, Option<i32>) =
        sqlx::query_as("SELECT width, height FROM pictures WHERE id = $1")
            .bind(pic_id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(
        (w, h),
        (Some(800), Some(600)),
        "width/height set from decoded dims (no EXIF)"
    );

    // ── 4. Replay completion → 409 (claim_token already consumed) ────────────
    let resp4 = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{}/respond", job.id),
            &token,
            &complete_body,
        ))
        .await
        .unwrap();
    assert_eq!(
        resp4.status(),
        StatusCode::CONFLICT,
        "stale complete must return 409"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn worker_fail_permanent_marks_job_failed(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);

    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    let job = enqueue_thumbnail_job(&db, alice_id, pic_id, true, None)
        .await
        .unwrap();

    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    // Claim
    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next", &token))
        .await
        .unwrap();
    let body = json_body(resp).await;
    let claim_token: Uuid = body["claim_token"].as_str().unwrap().parse().unwrap();

    // Fail with permanent=true
    let fail_body = serde_json::json!({
        "claim_token": claim_token,
        "outcome": "failed",
        "job": "gen_thumbnail",
        "error": "unsupported image format",
    });
    let resp_fail = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{}/respond", job.id),
            &token,
            &fail_body,
        ))
        .await
        .unwrap();
    assert_eq!(resp_fail.status(), StatusCode::NO_CONTENT);

    let failed = JobRepository::find_by_id(&db, job.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.status, JobStatus::Failed);
    assert_eq!(
        failed.error_message.as_deref(),
        Some("unsupported image format")
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn worker_fail_wrong_token_returns_conflict(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);

    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    let job = enqueue_thumbnail_job(&db, alice_id, pic_id, false, None)
        .await
        .unwrap();

    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    // Claim (discard the real claim_token)
    app.clone()
        .oneshot(get("/api/worker/jobs/next", &token))
        .await
        .unwrap();

    // Fail with a random (wrong) claim_token
    let wrong_token = Uuid::new_v4();
    let fail_body = serde_json::json!({
        "claim_token": wrong_token,
        "outcome": "retry",
        "job": "gen_thumbnail",
        "error": "some error",
    });
    let resp = app
        .oneshot(post_json(
            &format!("/api/worker/jobs/{}/respond", job.id),
            &token,
            &fail_body,
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CONFLICT,
        "wrong claim_token must return 409"
    );
}

// ── Feature 31: state-based EXIF reconcile ────────────────────────────────────

/// Seed an owned, extracted JPEG carrying `gps_lat`, and enqueue an EXIF reconcile for it.
async fn seed_exif_edit(db: &PgPool, user_id: Uuid) -> (Uuid, Uuid) {
    let pic_id = common::seed_picture(db, user_id).await;
    sqlx::query!(
        "UPDATE pictures
         SET mime_type = 'image/jpeg', thumbnails_generated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1",
        pic_id,
    )
    .execute(db)
    .await
    .unwrap();
    let waker = RoutineHandle::<Uuid>::disconnected();
    let outcome = archypix_back::services::jobs::edit_pictures_exif(
        db,
        &common::InMemoryCache::new(),
        &waker,
        user_id,
        &[pic_id],
        FullExif {
            gps_lat: Some(48.8566),
            gps_lng: Some(2.3522),
            ..Default::default()
        },
        vec![],
    )
    .await
    .unwrap();
    (pic_id, outcome.jobs[0])
}

/// Stands for the pipeline: reports whom it is woken for.
struct RecordWakes(tokio::sync::mpsc::UnboundedSender<Uuid>);

#[async_trait::async_trait]
impl Routine for RecordWakes {
    type Input = Uuid;
    type Key = Uuid;

    fn name(&self) -> &'static str {
        "record_wakes"
    }

    fn key(input: &Uuid) -> Uuid {
        *input
    }

    async fn run(&self, user_id: Uuid) -> anyhow::Result<()> {
        self.0.send(user_id)?;
        Ok(())
    }
}

/// Claim the next `edit_picture` job, returning its `claim_token` and the config handed out.
async fn claim_edit(app: &axum::Router, token: &str) -> (Uuid, Value) {
    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=edit_picture", token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = json_body(resp).await;
    let claim_token: Uuid = body["claim_token"].as_str().unwrap().parse().unwrap();
    (claim_token, body["config"].clone())
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn exif_claim_binds_the_live_target_and_persists_it(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_exif_edit(&db, alice_id).await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    // A further edit lands before the worker claims: the claim must hand out the *latest* state.
    let waker = RoutineHandle::<Uuid>::disconnected();
    archypix_back::services::jobs::edit_pictures_exif(
        &db,
        &common::InMemoryCache::new(),
        &waker,
        alice_id,
        &[pic_id],
        FullExif {
            orientation: Some(6),
            ..Default::default()
        },
        vec![],
    )
    .await
    .unwrap();

    let (_claim_token, config) = claim_edit(&app, &token).await;
    let target = &config["exif"]["target"];
    assert_eq!(target["gps_lat"].as_f64(), Some(48.8566));
    assert_eq!(target["orientation"].as_i64(), Some(6), "latest DB state");

    // The bound target is persisted on the job row so completion knows what was written.
    let job = JobRepository::find_by_id(&db, job_id)
        .await
        .unwrap()
        .unwrap();
    let stored = job.config.0;
    assert_eq!(stored["exif"]["target"]["orientation"].as_i64(), Some(6));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn exif_completion_records_file_exif_and_syncs(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_exif_edit(&db, alice_id).await;
    let mut state = common::test_app_state(db.clone(), &settings);
    let (wake_tx, mut wakes) = tokio::sync::mpsc::unbounded_channel();
    let (_shutdown, shutdown_rx) = tokio::sync::watch::channel(false);
    state.routines.pipeline = routines::spawn(RecordWakes(wake_tx), shutdown_rx).0;
    let app = archypix_back::api::routes(settings.clone()).with_state(state);

    let (claim_token, _config) = claim_edit(&app, &token).await;

    // The read-back never returns the exact f64 it was handed — EXIF stores GPS as rationals.
    // Convergence is decided against the written target, so this must still land on `synced`.
    let complete_body = serde_json::json!({
        "claim_token": claim_token,
        "outcome": "done",
        "job": "edit_picture",
        "thumbnails_generated": false,
        "exif": {"extracted": {"gps_lat": 48.856599999, "gps_lng": 2.3522000001}},
    });
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &complete_body,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Synced);
    let file_exif = picture.file_exif.expect("read-back snapshot recorded");
    assert_eq!(file_exif.0.gps_lat, Some(48.856599999));
    assert_eq!(
        picture.gps_lat,
        Some(48.8566),
        "the DB keeps its own precise value"
    );

    let woken = tokio::time::timeout(std::time::Duration::from_secs(5), wakes.recv()).await;
    assert_eq!(woken, Ok(Some(alice_id)), "the write-back leaves the picture dirty");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_edit_during_processing_is_requeued_for_the_drain(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_exif_edit(&db, alice_id).await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    let (claim_token, _config) = claim_edit(&app, &token).await;

    // The user edits again while the worker is writing the claimed target.
    let waker = RoutineHandle::<Uuid>::disconnected();
    archypix_back::services::jobs::edit_pictures_exif(
        &db,
        &common::InMemoryCache::new(),
        &waker,
        alice_id,
        &[pic_id],
        FullExif {
            orientation: Some(3),
            ..Default::default()
        },
        vec![],
    )
    .await
    .unwrap();

    let complete_body = serde_json::json!({
        "claim_token": claim_token,
        "outcome": "done",
        "job": "edit_picture",
        "thumbnails_generated": false,
        "exif": {"extracted": {"gps_lat": 48.8566, "gps_lng": 2.3522}},
    });
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &complete_body,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        picture.exif_sync_status,
        ExifSyncStatus::PendingJobCreation,
        "the newer edit must not be lost — the drain owns the follow-up"
    );

    // And the drain does create it.
    let created = archypix_back::services::jobs::create_deferred_exif_jobs(&db, 10)
        .await
        .unwrap();
    assert_eq!(created, 1);
    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Pending);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn exif_permanent_failure_marks_write_failed(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_exif_edit(&db, alice_id).await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    let (claim_token, _config) = claim_edit(&app, &token).await;
    let fail_body = serde_json::json!({
        "claim_token": claim_token,
        "outcome": "failed",
        "job": "edit_picture",
        "error": "upload failed",
    });
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &fail_body,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::WriteFailed);
    assert_eq!(
        picture.gps_lat,
        Some(48.8566),
        "the DB edit is kept — the user decides whether to retry or revert"
    );
}

/// §4.4/§4.5: the write path's failure carries a verdict in the same vocabulary as the read path,
/// and each variant lands its own state. `Failed` is about these bytes, `UnsupportedMime` about the
/// format, and anything else opened fine so the write merely did not land.
#[sqlx::test(migrator = "MIGRATOR")]
async fn exif_write_failure_verdicts_land_their_states(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    for (exif, expected) in [
        (serde_json::json!("failed"), ExifSyncStatus::UnsupportedFile),
        (
            serde_json::json!("unsupported_mime"),
            ExifSyncStatus::UnsupportedMime,
        ),
        (
            serde_json::json!("not_attempted"),
            ExifSyncStatus::WriteFailed,
        ),
    ] {
        let (pic_id, job_id) = seed_exif_edit(&db, alice_id).await;
        let (claim_token, _config) = claim_edit(&app, &token).await;
        let resp = app
            .clone()
            .oneshot(post_json(
                &format!("/api/worker/jobs/{job_id}/respond"),
                &token,
                &serde_json::json!({
                    "claim_token": claim_token,
                    "outcome": "failed",
                    "job": "edit_picture",
                    "error": "write did not land",
                    "exif": exif,
                }),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);

        let picture = PictureRepository::find_by_id(&db, pic_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(picture.exif_sync_status, expected, "verdict {exif}");
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn extraction_overwrites_pending_edits_and_records_the_file(db: PgPool) {
    // §5: a WebDAV overwrite re-extracts; the new file becomes the source of truth.
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, _job_id) = seed_exif_edit(&db, alice_id).await;
    let extraction = enqueue_thumbnail_job(&db, alice_id, pic_id, true, None)
        .await
        .unwrap();
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=gen_thumbnail", &token))
        .await
        .unwrap();
    let claim_token: Uuid = json_body(resp).await["claim_token"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    let complete_body = serde_json::json!({
        "claim_token": claim_token,
        "outcome": "done",
        "job": "gen_thumbnail",
        "thumbnails_generated": true,
        "exif": {"extracted": {"gps_lat": 1.0, "gps_lng": 2.0, "camera_brand": "Nikon"}},
    });
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{}/respond", extraction.id),
            &token,
            &complete_body,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Synced);
    assert_eq!(picture.gps_lat, Some(1.0), "the file wins");
    assert_eq!(picture.exif_data.0.camera_brand.as_deref(), Some("Nikon"));
    assert_eq!(
        picture.file_exif.map(|f| f.0.gps_lat),
        Some(Some(1.0)),
        "file_exif tracks the newly extracted state"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn exif_write_back_moves_file_modified_at_only_when_the_hash_changes(db: PgPool) {
    // Feature 32: an EXIF write-through rewrites the file, so the WebDAV last-modified must move
    // with the ETag. A completion reporting the *same* hash (retry, no-op re-write) must not.
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_exif_edit(&db, alice_id).await;
    sqlx::query!("UPDATE pictures SET file_hash = 'h0' WHERE id = $1", pic_id)
        .execute(&db)
        .await
        .unwrap();
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    let mtime = |db: PgPool| async move {
        PictureRepository::find_by_id(&db, pic_id)
            .await
            .unwrap()
            .unwrap()
            .file_modified_at
    };
    let before = mtime(db.clone()).await;

    let complete = |job: Uuid, claim: Uuid, hash: &str| {
        let body = serde_json::json!({
            "claim_token": claim,
            "outcome": "done",
            "job": "edit_picture",
            "thumbnails_generated": false,
            "file_hash": hash,
            "exif": {"extracted": {"gps_lat": 48.8566, "gps_lng": 2.3522}},
        });
        let app = app.clone();
        let token = token.clone();
        async move {
            let resp = app
                .oneshot(post_json(
                    &format!("/api/worker/jobs/{job}/respond"),
                    &token,
                    &body,
                ))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        }
    };

    let (claim_token, _) = claim_edit(&app, &token).await;
    complete(job_id, claim_token, "h1").await;
    let after_write = mtime(db.clone()).await;
    assert!(
        after_write > before,
        "the worker rewrote the file (new hash) — the last-modified must move"
    );

    // A second reconcile whose read-back reports the same bytes leaves it alone.
    let waker = RoutineHandle::<Uuid>::disconnected();
    let outcome = archypix_back::services::jobs::edit_pictures_exif(
        &db,
        &common::InMemoryCache::new(),
        &waker,
        alice_id,
        &[pic_id],
        FullExif {
            orientation: Some(6),
            ..Default::default()
        },
        vec![],
    )
    .await
    .unwrap();
    let (claim_token, _) = claim_edit(&app, &token).await;
    complete(outcome.jobs[0], claim_token, "h1").await;
    assert_eq!(
        mtime(db.clone()).await,
        after_write,
        "an unchanged hash must not move the last-modified"
    );
}

// ── Feature 33: the read direction's outcomes ────────────────────────────────

/// Seed a picture mid-extraction: a `gen_thumbnail(is_initial)` job plus the `extracting` status the
/// insert paths stamp. Returns `(picture_id, job_id)`.
async fn seed_extraction(db: &PgPool, user_id: Uuid, mime: &str) -> (Uuid, Uuid) {
    let pic_id = common::seed_picture(db, user_id).await;
    sqlx::query!(
        "UPDATE pictures SET mime_type = $2 WHERE id = $1",
        pic_id,
        mime,
    )
    .execute(db)
    .await
    .unwrap();
    PictureRepository::set_exif_sync_status(db, pic_id, ExifSyncStatus::Extracting)
        .await
        .unwrap();
    let job = enqueue_thumbnail_job(db, user_id, pic_id, true, None)
        .await
        .unwrap();
    (pic_id, job.id)
}

/// Claim the next `gen_thumbnail` job, returning its `claim_token`.
async fn claim_thumbnail(app: &axum::Router, token: &str) -> Uuid {
    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=gen_thumbnail", token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    json_body(resp).await["claim_token"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

/// §6.1: each extraction outcome lands its own state, and none of them is the schema's opinion.
#[sqlx::test(migrator = "MIGRATOR")]
async fn each_extraction_outcome_lands_its_state(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    for (outcome, expected) in [
        (
            serde_json::json!({"extracted": {"gps_lat": 1.0}}),
            ExifSyncStatus::Synced,
        ),
        (
            serde_json::json!("unsupported_mime"),
            ExifSyncStatus::UnsupportedMime,
        ),
        (serde_json::json!("failed"), ExifSyncStatus::UnsupportedFile),
    ] {
        let (pic_id, job_id) = seed_extraction(&db, alice_id, "image/jpeg").await;
        let claim_token = claim_thumbnail(&app, &token).await;
        let resp = app
            .clone()
            .oneshot(post_json(
                &format!("/api/worker/jobs/{job_id}/respond"),
                &token,
                &serde_json::json!({
                    "claim_token": claim_token,
                    "outcome": "done",
                    "job": "gen_thumbnail",
                    "thumbnails_generated": true,
                    "exif": outcome,
                }),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);

        let picture = PictureRepository::find_by_id(&db, pic_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(picture.exif_sync_status, expected, "outcome {outcome}");
    }
}

/// Feature 36 §5 end to end: the `synced` sweep's job is claimed with no thumbnail write URLs, and
/// its read lands the newly-extracted field while the stored thumbnails and dimensions stay put.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_metadata_only_re_extraction_keeps_the_thumbnails(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let pic_id = common::seed_picture(&db, alice_id).await;
    sqlx::query!(
        "UPDATE pictures SET mime_type = 'image/jpeg', width = 4000, height = 3000, file_exif = '{}'::jsonb,
                             thumbnails_generated_at = '2024-01-01T00:00:00', blurhash = 'LKO2?U%2Tw=w'
         WHERE id = $1",
        pic_id,
    )
    .execute(&db)
    .await
    .unwrap();
    archypix_back::services::jobs::recheck_exif_batch(
        &db,
        archypix_back::domain::routine::RecheckScope::Synced,
        None,
        Uuid::new_v4(),
        None,
        10,
    )
    .await
    .unwrap();

    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=gen_thumbnail", &token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let claim = json_body(resp).await;
    let writes = &claim["presigned_writes"];
    for variant in ["small", "medium", "large"] {
        assert!(writes.get(variant).is_none(), "no {variant} thumbnail URL: {writes}");
    }

    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{}/respond", claim["job_id"].as_str().unwrap()),
            &token,
            &serde_json::json!({
                "claim_token": claim["claim_token"],
                "outcome": "done",
                "job": "gen_thumbnail",
                "thumbnails_generated": false,
                "exif": {"extracted": {"gps_lat": 48.85, "gps_lng": 2.29, "gps_accuracy_m": 4.74}},
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id).await.unwrap().unwrap();
    assert_eq!(picture.gps_accuracy_m, Some(4.74));
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Synced);
    assert_eq!(picture.blurhash.as_deref(), Some("LKO2?U%2Tw=w"));
    assert_eq!((picture.width, picture.height), (Some(4000), Some(3000)));
    assert_eq!(
        picture.thumbnails_generated_at.map(|t| t.to_string()),
        Some("2024-01-01 00:00:00".into()),
    );
}

/// §6.5: a permanently failed extraction job never reaches `complete_job` and the watchdog only
/// rescues budget exhaustion, so `fail_job` has to settle the row — otherwise it stays `extracting`
/// forever with no job left to move it, and every edit is refused.
#[sqlx::test(migrator = "MIGRATOR")]
async fn each_failed_extraction_outcome_settles_the_row(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    for (outcome, expected) in [
        (
            serde_json::json!({"extracted": {"gps_lat": 1.0}}),
            ExifSyncStatus::Synced,
        ),
        (
            serde_json::json!("unsupported_mime"),
            ExifSyncStatus::UnsupportedMime,
        ),
        (serde_json::json!("failed"), ExifSyncStatus::UnsupportedFile),
        // The job died before it got a verdict — an absence of one, not a verdict.
        (
            serde_json::json!("not_attempted"),
            ExifSyncStatus::ExtractFailed,
        ),
    ] {
        let (pic_id, job_id) = seed_extraction(&db, alice_id, "image/jpeg").await;
        let claim_token = claim_thumbnail(&app, &token).await;
        let resp = app
            .clone()
            .oneshot(post_json(
                &format!("/api/worker/jobs/{job_id}/respond"),
                &token,
                &serde_json::json!({
                    "claim_token": claim_token,
                    "outcome": "failed",
                    "job": "gen_thumbnail",
                    "error": "thumbnailer: codec failure",
                    "exif": outcome,
                }),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);

        let picture = PictureRepository::find_by_id(&db, pic_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(picture.exif_sync_status, expected, "outcome {outcome}");
    }
}

/// The read direction succeeded even though the job did not: the EXIF lands, but
/// `thumbnails_generated_at` must not — the thumbnails are exactly what failed, and stamping it
/// would serve a missing thumbnail and hide the row from the regeneration sweep.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_failed_thumbnail_job_still_records_what_it_read(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_extraction(&db, alice_id, "image/jpeg").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    let claim_token = claim_thumbnail(&app, &token).await;
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &serde_json::json!({
                "claim_token": claim_token,
                "outcome": "failed",
                "job": "gen_thumbnail",
                "error": "thumbnailer: codec failure",
                "exif": {"extracted": {"gps_lat": 48.8566, "gps_lng": 2.3522}},
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Synced);
    assert_eq!(picture.gps_lat, Some(48.8566));
    assert!(
        picture.file_exif.is_some(),
        "the file snapshot lands, so Revert-to-file works on a picture whose thumbnails failed"
    );
    assert!(
        picture.thumbnails_generated_at.is_none(),
        "the thumbnails failed — the row must stay visible to the regeneration sweep"
    );
}

/// A retriable failure is not a verdict: the job will be retried, so the row stays `extracting`.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_retriable_job_failure_leaves_the_row_extracting(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_extraction(&db, alice_id, "image/jpeg").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    let claim_token = claim_thumbnail(&app, &token).await;
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &serde_json::json!({
                "claim_token": claim_token,
                "outcome": "retry",
                "job": "gen_thumbnail",
                "error": "connection reset",
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Extracting);
}

/// A retriable extraction failure never completes the job, so it must leave the status alone —
/// the retry budget and the watchdog own the row from here (§6.1).
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_retriable_extraction_failure_leaves_the_status_alone(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let (pic_id, job_id) = seed_extraction(&db, alice_id, "image/jpeg").await;

    let claim_token = claim_thumbnail(&app, &token).await;
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &serde_json::json!({
                "claim_token": claim_token,
                "outcome": "retry",
                "job": "gen_thumbnail",
                "error": "connection reset while downloading",
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Extracting);
}

/// §4.2: an extraction whose retry budget is exhausted never reaches `fail_job`, so the watchdog
/// records the absence of a verdict itself.
#[sqlx::test(migrator = "MIGRATOR")]
async fn watchdog_exhaustion_marks_the_extraction_failed(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_extraction(&db, alice_id, "image/jpeg").await;
    // A claimed job whose next retry is its last, stalled well past the processing timeout.
    sqlx::query!(
        "UPDATE jobs
         SET status = 'processing', retry_count = max_retries - 1,
             started_at = (now() AT TIME ZONE 'utc') - INTERVAL '1 day'
         WHERE id = $1",
        job_id,
    )
    .execute(&db)
    .await
    .unwrap();

    let settings = test_settings_with(&[]);
    archypix_back::routines::Routine::run(
        &archypix_back::routines::job_watchdog::JobWatchdogRoutine::new(
            db.clone(),
            settings,
            archypix_back::routines::RoutineHandle::disconnected(),
            archypix_back::routines::RoutineHandle::disconnected(),
            Default::default(),
        ),
        (),
    )
    .await
    .unwrap();

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::ExtractFailed);
}

/// §6.3: extraction only ever runs on new bytes, so a success is direct evidence against a stale
/// verdict — the old `CASE` that preserved it would strand a file the user replaced with a good one.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_successful_re_extraction_clears_unsupported_file(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let (pic_id, job_id) = seed_extraction(&db, alice_id, "image/jpeg").await;
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::UnsupportedFile)
        .await
        .unwrap();

    let claim_token = claim_thumbnail(&app, &token).await;
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &serde_json::json!({
                "claim_token": claim_token,
                "outcome": "done",
                "job": "gen_thumbnail",
                "thumbnails_generated": true,
                "exif": {"extracted": {"gps_lat": 7.5}},
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Synced);
    assert_eq!(picture.gps_lat, Some(7.5));
}

/// §6.4: a WebDAV overwrite landing mid-edit sets `extracting`; the edit's completion must not write
/// `synced` over it, nor overwrite the fresh state with its read-back of the pre-overwrite bytes.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_edit_completion_never_leaves_extracting(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let (pic_id, job_id) = seed_exif_edit(&db, alice_id).await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));

    let (claim_token, _config) = claim_edit(&app, &token).await;
    // The overwrite lands while the reconcile is in flight.
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::Extracting)
        .await
        .unwrap();

    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &serde_json::json!({
                "claim_token": claim_token,
                "outcome": "done",
                "job": "edit_picture",
                "thumbnails_generated": false,
                "exif": {"extracted": {"gps_lat": 48.8566, "gps_lng": 2.3522}},
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Extracting);
    assert!(
        picture.file_exif.is_none(),
        "the stale read-back must not describe the new bytes"
    );
}

// ── Feature 40 phase 1: `ml_analyze` ─────────────────────────────────────────

/// Enqueue an `ml_analyze` job with a placeholder binding (the claim rebinds it).
async fn enqueue_ml(db: &PgPool, owner_id: Uuid, pic_id: Uuid) -> Uuid {
    let config = JobConfig::MlAnalyze(MlAnalyzeConfig {
        picture_id: pic_id,
        ml_key: String::new(),
        orientation: 1,
        faces: false,
    });
    JobRepository::create(db, owner_id, Some(pic_id), &config)
        .await
        .unwrap()
        .id
}

async fn claim_ml(app: &axum::Router, token: &str) -> Value {
    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=ml_analyze", token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    json_body(resp).await
}

/// Seed alice with an owned, thumbnailed picture (`content_hash` c0ffee, orientation 6).
async fn seed_ml_owner(db: &PgPool) -> (Uuid, Uuid) {
    let alice_id = common::seed_user(db, "alice", "pass").await;
    let owned = common::seed_thumbnailed_picture(db, alice_id, "c0ffee").await;
    sqlx::query("UPDATE pictures SET orientation = 6 WHERE id = $1")
    .bind(owned)
    .execute(db)
    .await
    .unwrap();
    (alice_id, owned)
}

/// Claim `job_id`, check its binding and read URL, then respond with an `Ml` product.
async fn claim_and_record_ml(
    app: &axum::Router,
    db: &PgPool,
    token: &str,
    job_id: Uuid,
    ml_key: &str,
    orientation: u8,
    read_url: &str,
) {
    let body = claim_ml(app, token).await;
    assert_eq!(body["job_id"], job_id.to_string());
    assert_eq!(body["presigned_read"], read_url);
    assert!(body.get("peer_read").is_none(), "this backend's own storage");
    assert!(
        body["mime_type"].is_null(),
        "the read is the WebP thumbnail"
    );
    assert_eq!(body["config"]["ml_key"], ml_key);
    assert_eq!(body["config"]["orientation"], orientation);
    assert_eq!(body["config"]["faces"], true, "ml_faces_enabled is bound at claim");
    let persisted = JobRepository::find_by_id(db, job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(persisted.config.0["ml_key"], ml_key, "binding persisted");

    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            token,
            &serde_json::json!({
                "claim_token": body["claim_token"],
                "outcome": "done",
                "job": "ml",
                "analysis": common::stub_analysis(1),
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let done = JobRepository::find_by_id(db, job_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.status, JobStatus::Completed);
    let result = done.result.unwrap().0;
    assert_eq!(result["product"]["analysis"]["faces"][0]["eligible"], true);
    let (status, faces): (String, i64) = sqlx::query_as(
        "SELECT p.ml_status::text, (SELECT count(*) FROM ml_faces f
                JOIN ml_analyses a ON a.id = f.analysis_id WHERE a.ml_key = p.ml_key)
           FROM pictures p JOIN jobs j ON j.picture_id = p.id WHERE j.id = $1",
    )
    .bind(job_id)
    .fetch_one(db)
    .await
    .unwrap();
    assert_eq!((status.as_str(), faces), ("analyzed", 1), "the analysis is recorded");
}

/// The claim binds the live `ml_key` / orientation, hands out the `large` thumbnail through the
/// worker endpoint, and the `Ml` product is accepted.
#[sqlx::test(migrator = "MIGRATOR")]
async fn ml_analyze_claims_the_large_thumbnail_and_accepts_an_analysis(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let large = settings.get(keys::S3_BUCKET_LARGE);
    let (alice_id, owned) = seed_ml_owner(&db).await;

    let job_id = enqueue_ml(&db, alice_id, owned).await;
    let url = format!("http://mock-s3-worker/{large}/{alice_id}/{owned}?sig=get");
    claim_and_record_ml(&app, &db, &token, job_id, "c0ffee:6", 6, &url).await;
}

/// A picture received from a user of this same backend reads the **owner's** thumbnail, still
/// through the worker endpoint, keyed by the recipient row's own `ml_key`.
#[sqlx::test(migrator = "MIGRATOR")]
async fn ml_analyze_claim_of_a_same_backend_received_picture(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let large = settings.get(keys::S3_BUCKET_LARGE);
    let (alice_id, owned) = seed_ml_owner(&db).await;
    let bob_id = common::seed_user(&db, "bob", "pass").await;
    let received = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO pictures (id, local_user_id, remote_picture_id, owner_username,
                owner_instance_domain, file_hash, thumbnails_generated_at, exif_sync_status)
         VALUES ($1, $2, $3, 'alice', $4, 'f11e', now(), 'synced')",
    )
    .bind(received)
    .bind(bob_id)
    .bind(owned.to_string())
    .bind(settings.get(keys::GLOBAL_DOMAIN))
    .execute(&db)
    .await
    .unwrap();

    let domain = settings.get(keys::GLOBAL_DOMAIN);
    common::grant_received(&db, (alice_id, "alice", owned), (bob_id, "bob", received), &domain)
        .await;

    let job_id = enqueue_ml(&db, bob_id, received).await;
    let url = format!("http://mock-s3-worker/{large}/{alice_id}/{owned}?sig=get");
    claim_and_record_ml(&app, &db, &token, job_id, "f11e:1", 1, &url).await;
}

/// A picture of another instance is read at the URL that instance gave: the claim says so and carries
/// the rules, or the worker would fetch it unguarded.
#[sqlx::test(migrator = "MIGRATOR")]
async fn ml_analyze_claim_of_a_peers_picture_carries_the_read_rules(db: PgPool) {
    let peer = axum::Router::new().fallback(async |axum::Json(body): axum::Json<Value>| {
        let token = &body["pictures"][0]["picture_token"];
        let url = "http://127.0.0.1:1/large";
        axum::Json(serde_json::json!({
            "urls": [{ "picture_token": token, "url": url, "expires_at": null }]
        }))
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, peer).await });

    let settings = test_settings_with(&[
        ("FEDERATION_ALLOWED_PRIVATE_NETWORKS", "127.0.0.1,10.0.0.0/8"),
        ("FEDERATION_USE_HTTPS", "false"),
    ]);
    let cache = std::sync::Arc::new(common::InMemoryCache::new());
    common::federation::seed_backend_url(&cache, "alice", "a.test", &peer_url).await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state_with_cache(db.clone(), &settings, cache));
    let bob = common::seed_user(&db, "bob", "pass").await;
    let received = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO pictures (id, local_user_id, remote_picture_id, owner_username,
                owner_instance_domain, thumbnails_generated_at, exif_sync_status)
         VALUES ($1, $2, $3, 'alice', 'a.test', now(), 'synced')",
    )
    .bind(received)
    .bind(bob)
    .bind(Uuid::new_v4().to_string())
    .execute(&db)
    .await
    .unwrap();
    common::receive_from_peer(&db, (bob, received), "alice", "a.test", Uuid::new_v4()).await;
    enqueue_ml(&db, bob, received).await;

    let claim = claim_ml(&app, &worker_token(&settings)).await;
    assert_eq!(claim["presigned_read"], "http://127.0.0.1:1/large");
    assert_eq!(
        claim["peer_read"],
        serde_json::json!({ "allowed_networks": ["127.0.0.1", "10.0.0.0/8"], "https_only": false })
    );
}

/// No thumbnail → no read URL (the worker fails the job), and a mismatched product is refused.
#[sqlx::test(migrator = "MIGRATOR")]
async fn ml_analyze_without_a_thumbnail_has_no_read_url(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let pic_id = common::seed_picture(&db, alice_id).await;
    let job_id = enqueue_ml(&db, alice_id, pic_id).await;

    let body = claim_ml(&app, &token).await;
    assert!(body["presigned_read"].is_null());
    assert_eq!(body["config"]["ml_key"], format!("pic:{pic_id}:1"));

    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &serde_json::json!({
                "claim_token": body["claim_token"],
                "outcome": "done",
                "job": "gen_thumbnail",
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // The job dies; an owned row without thumbnails was never eligible, so it is left for the
    // drain to settle as `unsupported`.
    let resp = app
        .clone()
        .oneshot(post_json(
            &format!("/api/worker/jobs/{job_id}/respond"),
            &token,
            &serde_json::json!({
                "claim_token": body["claim_token"],
                "outcome": "failed",
                "error": "no thumbnail",
                "job": "ml",
                "analysis": null,
            }),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let status: String = sqlx::query_scalar("SELECT ml_status::text FROM pictures WHERE id = $1")
        .bind(pic_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(status, "pending");
}

/// `ml_analyze` (priority 10) waits behind older-or-newer interactive work (priority 0).
#[sqlx::test(migrator = "MIGRATOR")]
async fn claims_follow_priority_then_age(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    let ml = enqueue_ml(&db, alice_id, pic_id).await;
    let thumb = enqueue_thumbnail_job(&db, alice_id, pic_id, true, None)
        .await
        .unwrap()
        .id;
    let next = |db: PgPool| async move {
        JobRepository::claim_next(&db, "w", &[])
            .await
            .unwrap()
            .map(|j| j.id)
    };
    assert_eq!(next(db.clone()).await, Some(thumb));
    assert_eq!(next(db.clone()).await, Some(ml));
    assert_eq!(next(db.clone()).await, None);
}

/// A demo reset deletes users while a worker holds one of their jobs (feature 42 §12): the late
/// response is a plain 404, nothing is left to retry.
#[sqlx::test(migrator = "MIGRATOR")]
async fn response_for_a_deleted_user_is_a_plain_not_found(db: PgPool) {
    let settings = test_settings_with(&[]);
    let token = worker_token(&settings);
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    let job = enqueue_thumbnail_job(&db, alice_id, pic_id, true, None)
        .await
        .unwrap();
    let state = common::test_app_state(db.clone(), &settings);
    let app = archypix_back::api::routes(settings.clone()).with_state(state.clone());

    let resp = app
        .clone()
        .oneshot(get("/api/worker/jobs/next?types=gen_thumbnail", &token))
        .await
        .unwrap();
    let claim_token = json_body(resp).await["claim_token"].as_str().unwrap().to_string();

    archypix_back::services::users::delete_user(
        &db,
        state.cache.as_ref(),
        state.storage.as_ref(),
        &settings,
        alice_id,
    )
    .await
    .unwrap();

    let body = serde_json::json!({
        "claim_token": claim_token,
        "outcome": "done",
        "job": "gen_thumbnail",
        "thumbnails_generated": true,
    });
    let resp = app
        .clone()
        .oneshot(post_json(&format!("/api/worker/jobs/{}/respond", job.id), &token, &body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    assert!(JobRepository::find_by_id(&db, job.id).await.unwrap().is_none());
    let next = app
        .oneshot(get("/api/worker/jobs/next?types=gen_thumbnail", &token))
        .await
        .unwrap();
    assert!(json_body(next).await.is_null(), "nothing is left to claim");
}
