//! Analyses in the backend (feature 40 phase 2): recording, the drain steps, GC and the status
//! endpoints. Vectors are stubs (`common::stub_analysis`).

mod common;

use archypix_back::domain::job::MlAnalyzeConfig;
use archypix_back::domain::ml::{MlStatusCounts, job_key};
use archypix_back::infra::settings::{keys, test_settings_with};
use archypix_back::repository::job::JobRepository;
use archypix_back::services::ml;
use archypix_common::settings::Settings;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use chrono::NaiveDateTime;
use serde_json::Value;
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

fn cfg(picture_id: Uuid, ml_key: &str) -> MlAnalyzeConfig {
    MlAnalyzeConfig {
        picture_id,
        ml_key: ml_key.into(),
        orientation: 1,
        faces: true,
    }
}

async fn record(db: &PgPool, picture_id: Uuid, ml_key: &str, faces: usize) -> Vec<Uuid> {
    let mut conn = db.acquire().await.unwrap();
    let analysis = common::stub_analysis(faces);
    ml::record_analysis(&mut conn, &cfg(picture_id, ml_key), Some(&analysis))
        .await
        .unwrap()
}

async fn status(db: &PgPool, picture_id: Uuid) -> String {
    sqlx::query_scalar("SELECT ml_status::text FROM pictures WHERE id = $1")
        .bind(picture_id)
        .fetch_one(db)
        .await
        .unwrap()
}

/// `(last_pipeline_run_at, updated_at)`: what an ML-only flip must leave alone.
async fn stamps(db: &PgPool, picture_id: Uuid) -> (Option<NaiveDateTime>, NaiveDateTime) {
    sqlx::query_as("SELECT last_pipeline_run_at, updated_at FROM pictures WHERE id = $1")
        .bind(picture_id)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn exec(db: &PgPool, sql: &'static str, id: Uuid) {
    sqlx::query(sql).bind(id).execute(db).await.unwrap();
}

/// A received row whose owner pull already decided on a local analysis.
async fn seed_received(db: &PgPool, user_id: Uuid, content_hash: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO pictures (id, local_user_id, remote_picture_id, owner_username,
                owner_instance_domain, content_hash, exif_sync_status, ml_pull_since)
         VALUES ($1, $2, $3, 'carol', 'elsewhere.test', $4, 'synced', now())",
    )
    .bind(id)
    .bind(user_id)
    .bind(Uuid::new_v4().to_string())
    .bind(content_hash)
    .execute(db)
    .await
    .unwrap();
    id
}

/// The `ml_analyze` jobs' `(owner, picture, ml_key)` in claim order.
async fn ml_jobs(db: &PgPool) -> Vec<(Uuid, Uuid, String)> {
    sqlx::query_as(
        "SELECT owner_id, picture_id, config->>'ml_key' FROM jobs
          WHERE job_type = 'ml_analyze' ORDER BY created_at, id",
    )
    .fetch_all(db)
    .await
    .unwrap()
}

async fn count(db: &PgPool, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(db).await.unwrap()
}

fn settings() -> Arc<Settings> {
    test_settings_with(&[])
}

/// One drain pass; the owner pull of received rows is the federation suite's (`ml_pull`).
async fn drain(
    db: &PgPool,
    s: &Arc<Settings>,
) -> Result<ml::DrainReport, archypix_common::error::AppError> {
    let (fed, cache) = common::make_federation(s);
    ml::drain(db, cache.as_ref(), s, &fed).await
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn recording_sets_every_sharing_row_analyzed(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let bob = common::seed_user_bare(&db).await;
    let owned = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let copy = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let received = seed_received(&db, bob, "aa").await;
    let other = common::seed_thumbnailed_picture(&db, alice, "bb").await;
    sqlx::query("UPDATE pictures SET last_pipeline_run_at = now()")
        .execute(&db)
        .await
        .unwrap();
    let before = stamps(&db, owned).await;

    let mut woken = record(&db, owned, "aa:1", 2).await;
    woken.sort();
    let mut expected = vec![alice, bob];
    expected.sort();
    assert_eq!(woken, expected);
    for id in [owned, copy, received] {
        assert_eq!(status(&db, id).await, "analyzed");
    }
    assert_eq!(status(&db, other).await, "pending");
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 2);
    // Neither dirty (no grouping service before phase 3) nor re-announced.
    assert_eq!(stamps(&db, owned).await, before);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_second_job_for_the_same_key_reuses(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let pic = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    record(&db, pic, "aa:1", 2).await;

    // A concurrent job lost the race: the stored analysis is kept and nothing flips.
    assert!(record(&db, pic, "aa:1", 5).await.is_empty());
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 2);

    // A new row with the same content is reused by the drain, without a job.
    let dup = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let report = drain(&db, &settings()).await.unwrap();
    assert_eq!((report.reused, report.enqueued), (1, 0));
    assert_eq!(report.users, [alice]);
    assert_eq!(status(&db, dup).await, "analyzed");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_orientation_change_makes_the_row_stale_then_pending(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let pic = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    record(&db, pic, "aa:1", 0).await;
    exec(
        &db,
        "UPDATE pictures SET orientation = 6 WHERE id = $1",
        pic,
    )
    .await;

    let report = drain(&db, &settings()).await.unwrap();
    assert_eq!((report.stale, report.enqueued), (1, 1));
    assert_eq!(status(&db, pic).await, "pending");
    assert_eq!(ml_jobs(&db).await, [(alice, pic, "aa:6".to_string())]);
    let key: String = sqlx::query_scalar("SELECT idempotency_key FROM jobs")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(key, job_key("aa:6"));
    // Rotating back finds the first analysis again.
    exec(
        &db,
        "UPDATE pictures SET orientation = 1 WHERE id = $1",
        pic,
    )
    .await;
    drain(&db, &settings()).await.unwrap();
    assert_eq!(status(&db, pic).await, "analyzed");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn rows_without_thumbnails_become_unsupported_until_they_get_one(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let finished = common::seed_picture(&db, alice).await;
    let in_flight = common::seed_picture(&db, alice).await;
    archypix_back::services::jobs::enqueue_thumbnail_job(&db, alice, in_flight, true, None)
        .await
        .unwrap();
    let received = seed_received(&db, alice, "cc").await;

    let report = drain(&db, &settings()).await.unwrap();
    assert_eq!(report.unsupported, 1);
    assert_eq!(status(&db, finished).await, "unsupported");
    assert_eq!(status(&db, in_flight).await, "pending");
    // Received rows need no local thumbnail: the claim reads the owner's.
    assert_eq!(ml_jobs(&db).await, [(alice, received, "cc:1".to_string())]);

    exec(
        &db,
        "UPDATE pictures SET thumbnails_generated_at = now() WHERE id = $1",
        finished,
    )
    .await;
    let report = drain(&db, &settings()).await.unwrap();
    assert_eq!((report.stale, report.enqueued), (1, 1));
    assert_eq!(status(&db, finished).await, "pending");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_dead_job_fails_only_its_eligible_rows_and_failed_rows_recover(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let received = seed_received(&db, alice, "aa").await;
    // An owned sibling still waiting for its thumbnails is not what the job was for.
    let waiting = common::seed_picture(&db, alice).await;
    exec(
        &db,
        "UPDATE pictures SET content_hash = 'aa' WHERE id = $1",
        waiting,
    )
    .await;
    let mut conn = db.acquire().await.unwrap();
    ml::record_analysis(&mut conn, &cfg(received, "aa:1"), None)
        .await
        .unwrap();
    assert_eq!(status(&db, received).await, "failed");
    assert_eq!(status(&db, waiting).await, "pending");

    // An invalid analysis is refused outright.
    let mut bad = common::stub_analysis(1);
    bad.faces[0].score = f32::NAN;
    assert!(
        ml::record_analysis(&mut conn, &cfg(received, "aa:1"), Some(&bad))
            .await
            .is_err()
    );

    // A failed row whose key changes is re-analysed…
    exec(
        &db,
        "UPDATE pictures SET orientation = 3 WHERE id = $1",
        received,
    )
    .await;
    drain(&db, &settings()).await.unwrap();
    assert_eq!(status(&db, received).await, "pending");
    // …and one whose key gains an analysis elsewhere reuses it.
    let other = seed_received(&db, alice, "bb").await;
    ml::record_analysis(&mut conn, &cfg(other, "bb:1"), None)
        .await
        .unwrap();
    assert_eq!(status(&db, other).await, "failed");
    let owned = common::seed_thumbnailed_picture(&db, alice, "bb").await;
    record(&db, owned, "bb:1", 0).await;
    assert_eq!(status(&db, other).await, "analyzed");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_admin_retry_re_enqueues_failed_rows_only(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let failed = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let unsupported = common::seed_picture(&db, alice).await;
    let analysed = common::seed_thumbnailed_picture(&db, alice, "bb").await;
    record(&db, analysed, "bb:1", 0).await;
    for (id, s) in [(failed, "failed"), (unsupported, "unsupported")] {
        sqlx::query("UPDATE pictures SET ml_status = $2::ml_status, ml_status_key = ml_key WHERE id = $1")
            .bind(id)
            .bind(s)
            .execute(&db)
            .await
            .unwrap();
    }

    assert_eq!(ml::retry_failed(&db, &settings()).await.unwrap(), 1);
    let report = drain(&db, &settings()).await.unwrap();
    assert_eq!(report.enqueued, 1);
    assert_eq!(ml_jobs(&db).await, [(alice, failed, "aa:1".to_string())]);
    assert_eq!(status(&db, unsupported).await, "unsupported");
    assert_eq!(status(&db, analysed).await, "analyzed");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn gc_deletes_analyses_no_row_carries(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let kept = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let gone = common::seed_thumbnailed_picture(&db, alice, "bb").await;
    record(&db, kept, "aa:1", 1).await;
    record(&db, gone, "bb:1", 3).await;
    // Trash keeps the analysis; only a row's disappearance orphans it.
    exec(
        &db,
        "UPDATE pictures SET deleted_at = now() WHERE id = $1",
        kept,
    )
    .await;
    exec(&db, "DELETE FROM pictures WHERE id = $1", gone).await;

    assert_eq!(ml::collect_garbage(&db, 1, 30).await.unwrap(), (1, 0));
    let keys: Vec<String> = sqlx::query_scalar("SELECT ml_key FROM ml_analyses")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(keys, ["aa:1"]);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 1);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn drain_interleaves_users_in_claim_order(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let bob = common::seed_user_bare(&db).await;
    for hash in ["a1", "a2", "a3"] {
        common::seed_thumbnailed_picture(&db, alice, hash).await;
    }
    common::seed_thumbnailed_picture(&db, bob, "b1").await;
    // Trashed rows are skipped; a duplicate key is enqueued once.
    let trashed = common::seed_thumbnailed_picture(&db, bob, "b2").await;
    exec(
        &db,
        "UPDATE pictures SET deleted_at = now() WHERE id = $1",
        trashed,
    )
    .await;
    common::seed_thumbnailed_picture(&db, bob, "a1").await;

    // One burst: the claim order still alternates users.
    assert_eq!(drain(&db, &settings()).await.unwrap().enqueued, 4);
    let mut owners = Vec::new();
    while let Some(job) = JobRepository::claim_next(&db, "w", &[]).await.unwrap() {
        owners.push(job.owner_id);
    }
    assert_eq!(owners.len(), 4);
    assert_ne!(owners[0], owners[1], "{owners:?}: one job per user first");
    assert_eq!(owners[2..], [alice, alice]);
    assert!(owners[..2].contains(&bob));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn drain_tops_up_once_half_the_queue_is_done(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let mut pics = Vec::new();
    for hash in ["a1", "a2", "a3", "a4", "a5"] {
        pics.push(common::seed_thumbnailed_picture(&db, alice, hash).await);
    }
    let s = test_settings_with(&[("ML_QUEUE_CAP", "4")]);
    assert_eq!(drain(&db, &s).await.unwrap().enqueued, 4);

    let finish = |n: usize| {
        let db = db.clone();
        async move {
            for (_, pic, key) in ml_jobs(&db).await.into_iter().take(n) {
                record(&db, pic, &key, 0).await;
                exec(
                    &db,
                    "UPDATE jobs SET status = 'completed' WHERE picture_id = $1",
                    pic,
                )
                .await;
            }
        }
    };
    finish(1).await;
    assert_eq!(
        drain(&db, &s).await.unwrap().enqueued,
        0,
        "3 of 4 still live"
    );
    finish(3).await;
    assert_eq!(
        drain(&db, &s).await.unwrap().enqueued,
        1,
        "the last key"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn ml_disabled_enqueues_nothing(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let s = test_settings_with(&[("ML_ENABLED", "false")]);
    assert!(!s.get(keys::ML_ENABLED));
    drain(&db, &s).await.unwrap();
    assert!(ml_jobs(&db).await.is_empty());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn status_endpoints_count_by_status(db: PgPool) {
    let settings = test_settings_with(&[]);
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let alice = common::seed_user(&db, "alice", "pass").await;
    let analyzed = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    common::seed_thumbnailed_picture(&db, alice, "bb").await;
    record(&db, analyzed, "aa:1", 1).await;

    let get = |uri: &str, token: &str| {
        let req = Request::builder()
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap();
        let app = app.clone();
        async move {
            let resp = app.oneshot(req).await.unwrap();
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
            )
        }
    };
    let user = common::federation::user_jwt(&settings, "alice", alice);
    let (status, body) = get("/api/authenticated/ml/status", &user).await;
    assert_eq!(status, StatusCode::OK);
    let counts: MlStatusCounts = serde_json::from_value(body).unwrap();
    assert_eq!((counts.pending, counts.analyzed), (1, 1));

    assert_eq!(
        get("/api/admin/ml", &user).await.0,
        StatusCode::UNAUTHORIZED
    );
    let admin = common::federation::admin_jwt(&settings, "alice", alice);
    let (status, body) = get("/api/admin/ml", &admin).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"]["pending"], 1);
    assert_eq!(
        (body["analyses"].as_i64(), body["faces"].as_i64()),
        (Some(1), Some(1))
    );
    assert_eq!(body["model_set"], archypix_ml::MODEL_SET);
}

/// An analysis with one face per bbox.
fn analysis_with(bboxes: &[[f32; 4]]) -> archypix_common::transfer::MlAnalysis {
    let mut a = common::stub_analysis(bboxes.len());
    for (f, b) in a.faces.iter_mut().zip(bboxes) {
        f.bbox = *b;
    }
    a
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_forced_re_analysis_replaces_the_analysis_and_carries_face_corrections(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let pic = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let mut conn = db.acquire().await.unwrap();
    let first = analysis_with(&[[0.1, 0.1, 0.2, 0.2], [0.6, 0.6, 0.2, 0.2]]);
    ml::record_analysis(&mut conn, &cfg(pic, "aa:1"), Some(&first))
        .await
        .unwrap();
    let face = |index: i16| {
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM ml_faces WHERE face_index = $1")
            .bind(index)
            .fetch_one(&db)
    };
    let (kept, gone) = (face(0).await.unwrap(), face(1).await.unwrap());
    let model = archypix_back::services::grouping::board::people_model(&db, alice)
        .await
        .unwrap()
        .id;
    sqlx::query("INSERT INTO face_pins (model_id, face_id, state) VALUES ($1, $2, 'hold')")
        .bind(model)
        .bind(kept)
        .execute(&db)
        .await
        .unwrap();
    for f in [kept, gone] {
        sqlx::query("INSERT INTO face_flags (user_id, face_id) VALUES ($1, $2)")
            .bind(alice)
            .bind(f)
            .execute(&db)
            .await
            .unwrap();
    }

    // Flagged: the analysed row is enqueued, and a dead job keeps the old analysis.
    assert_eq!(ml::request_reanalysis(&db).await.unwrap(), 1);
    let report = drain(&db, &settings()).await.unwrap();
    assert_eq!(report.enqueued, 1);
    assert_eq!(status(&db, pic).await, "analyzed");
    ml::record_analysis(&mut conn, &cfg(pic, "aa:1"), None)
        .await
        .unwrap();
    assert_eq!(status(&db, pic).await, "analyzed");
    assert_eq!(count(&db, "SELECT count(*) FROM ml_analyses WHERE reanalyze").await, 0);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 2);

    // Re-flagged, the result replaces it: the shifted face keeps its hold and flag, the vanished
    // one's flag is dropped.
    ml::request_reanalysis(&db).await.unwrap();
    let second = analysis_with(&[[0.11, 0.1, 0.2, 0.2], [0.3, 0.7, 0.1, 0.1]]);
    let woken = ml::record_analysis(&mut conn, &cfg(pic, "aa:1"), Some(&second))
        .await
        .unwrap();
    assert_eq!(woken, [alice]);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_analyses").await, 1);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_analyses WHERE reanalyze").await, 0);
    let new_face = face(0).await.unwrap();
    assert!(new_face != kept);
    let pinned: Vec<Uuid> = sqlx::query_scalar("SELECT face_id FROM face_pins")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(pinned, [new_face]);
    let flagged: Vec<Uuid> = sqlx::query_scalar("SELECT face_id FROM face_flags")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(flagged, [new_face]);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 2);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces WHERE face_index < 0").await, 0);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn only_reachable_local_analyses_are_flagged_and_stranded_flags_clear(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let live = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let trashed = common::seed_thumbnailed_picture(&db, alice, "bb").await;
    let received = seed_received(&db, alice, "cc").await;
    record(&db, live, "aa:1", 0).await;
    record(&db, trashed, "bb:1", 0).await;
    record(&db, received, "cc:1", 0).await;
    exec(&db, "UPDATE pictures SET deleted_at = now() WHERE id = $1", trashed).await;
    // The owner's analysis: §14's, never re-run here.
    sqlx::query("UPDATE ml_analyses SET origin = 'remote' WHERE ml_key = 'cc:1'")
        .execute(&db)
        .await
        .unwrap();

    assert_eq!(ml::request_reanalysis(&db).await.unwrap(), 1);
    // Its only row trashed, a flag is stranded: the drain clears it.
    exec(&db, "UPDATE pictures SET deleted_at = now() WHERE id = $1", live).await;
    let report = drain(&db, &settings()).await.unwrap();
    assert_eq!(report.enqueued, 0);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_analyses WHERE reanalyze").await, 0);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_analysis_landing_during_a_pipeline_run_keeps_the_picture_dirty(db: PgPool) {
    use archypix_back::repository::pipeline::PipelineRepository;
    let alice = common::seed_user_bare(&db).await;
    // A grouping service reads analyses, so recording one re-dirties the picture.
    exec(&db, "INSERT INTO tagging_services (owner_id, service_type) VALUES ($1, 'grouping')", alice).await;
    let pic = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let loaded = PipelineRepository::find_dirty_for_user(&db, alice).await.unwrap();
    let seen: Vec<_> = loaded.iter().map(|p| p.pipeline_dirty_at).collect();
    let run_at = PipelineRepository::now(&db).await.unwrap();
    // The ML flip does not bump `updated_at`, but it does move the dirty marker.
    record(&db, pic, "aa:1", 1).await;
    PipelineRepository::mark_run(&db, &[pic], &seen, run_at).await.unwrap();
    let dirty = PipelineRepository::find_dirty_for_user(&db, alice).await.unwrap();
    assert_eq!(dirty.iter().map(|p| p.id).collect::<Vec<_>>(), vec![pic]);
}
