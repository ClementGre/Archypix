//! Analyses in the backend (feature 40 phase 2): recording, the drain steps, GC and the status
//! endpoints. Vectors are stubs (`common::stub_analysis`).

mod common;

use archypix_back::domain::job::MlAnalyzeConfig;
use archypix_back::domain::ml::{MlStatusCounts, job_key};
use archypix_back::infra::settings::{keys, test_settings_with};
use archypix_back::services::ml;
use archypix_common::settings::Settings;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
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

/// `(ml_status, dirty)` of a picture.
async fn state(db: &PgPool, picture_id: Uuid) -> (String, bool) {
    sqlx::query_as(
        "SELECT ml_status::text, last_pipeline_run_at IS NULL FROM pictures WHERE id = $1",
    )
    .bind(picture_id)
    .fetch_one(db)
    .await
    .unwrap()
}

async fn mark_clean(db: &PgPool) {
    sqlx::query("UPDATE pictures SET last_pipeline_run_at = now()")
        .execute(db)
        .await
        .unwrap();
}

async fn seed_received(db: &PgPool, user_id: Uuid, content_hash: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO pictures (id, local_user_id, remote_picture_id, owner_username,
                owner_instance_domain, content_hash, exif_sync_status)
         VALUES ($1, $2, $3, 'carol', 'elsewhere.test', $4, 'synced')",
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

fn settings(batch: &str) -> Arc<Settings> {
    test_settings_with(&[("ML_DRAIN_BATCH", batch)])
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn recording_sets_every_sharing_row_analyzed_and_dirty(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let bob = common::seed_user_bare(&db).await;
    let owned = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let copy = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let received = seed_received(&db, bob, "aa").await;
    let other = common::seed_thumbnailed_picture(&db, alice, "bb").await;
    mark_clean(&db).await;

    let mut woken = record(&db, owned, "aa:1", 2).await;
    woken.sort();
    let mut expected = vec![alice, bob];
    expected.sort();
    assert_eq!(woken, expected);
    for id in [owned, copy, received] {
        assert_eq!(state(&db, id).await, ("analyzed".into(), true));
    }
    assert_eq!(state(&db, other).await, ("pending".into(), false));
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 2);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_second_job_for_the_same_key_reuses(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let pic = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    record(&db, pic, "aa:1", 2).await;
    mark_clean(&db).await;

    // A concurrent job lost the race: the stored analysis is kept and nothing is re-dirtied.
    assert!(record(&db, pic, "aa:1", 5).await.is_empty());
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 2);
    assert_eq!(state(&db, pic).await, ("analyzed".into(), false));

    // A new row with the same content is reused by the drain, without a job.
    let dup = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let report = ml::drain(&db, &settings("500")).await.unwrap();
    assert_eq!((report.reused, report.enqueued), (1, 0));
    assert_eq!(report.users, [alice]);
    assert_eq!(state(&db, dup).await, ("analyzed".into(), true));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_orientation_change_makes_the_row_stale_then_pending(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let pic = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    record(&db, pic, "aa:1", 0).await;
    sqlx::query("UPDATE pictures SET orientation = 6 WHERE id = $1")
        .bind(pic)
        .execute(&db)
        .await
        .unwrap();
    mark_clean(&db).await;

    let report = ml::drain(&db, &settings("500")).await.unwrap();
    assert_eq!((report.stale, report.enqueued), (1, 1));
    assert_eq!(state(&db, pic).await, ("pending".into(), true));
    assert_eq!(ml_jobs(&db).await, [(alice, pic, "aa:6".to_string())]);
    let key: String = sqlx::query_scalar("SELECT idempotency_key FROM jobs")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(key, job_key("aa:6"));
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

    let report = ml::drain(&db, &settings("500")).await.unwrap();
    assert_eq!(report.unsupported, 1);
    assert_eq!(state(&db, finished).await.0, "unsupported");
    assert_eq!(state(&db, in_flight).await.0, "pending");
    // Received rows need no local thumbnail: the claim reads the owner's.
    assert_eq!(ml_jobs(&db).await, [(alice, received, "cc:1".to_string())]);

    sqlx::query("UPDATE pictures SET thumbnails_generated_at = now() WHERE id = $1")
        .bind(finished)
        .execute(&db)
        .await
        .unwrap();
    let report = ml::drain(&db, &settings("500")).await.unwrap();
    assert_eq!((report.stale, report.enqueued), (1, 1));
    assert_eq!(state(&db, finished).await.0, "pending");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_dead_job_fails_its_pending_rows(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let pic = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let mut conn = db.acquire().await.unwrap();
    ml::record_analysis(&mut conn, &cfg(pic, "aa:1"), None)
        .await
        .unwrap();
    assert_eq!(state(&db, pic).await.0, "failed");
    // An invalid analysis is refused outright.
    let mut bad = common::stub_analysis(1);
    bad.faces[0].score = f32::NAN;
    assert!(
        ml::record_analysis(&mut conn, &cfg(pic, "aa:1"), Some(&bad))
            .await
            .is_err()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn gc_deletes_analyses_no_row_carries(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let kept = common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let gone = common::seed_thumbnailed_picture(&db, alice, "bb").await;
    record(&db, kept, "aa:1", 1).await;
    record(&db, gone, "bb:1", 3).await;
    // Trash keeps the analysis; only a row's disappearance orphans it.
    sqlx::query("UPDATE pictures SET deleted_at = now() WHERE id = $1")
        .bind(kept)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM pictures WHERE id = $1")
        .bind(gone)
        .execute(&db)
        .await
        .unwrap();

    assert_eq!(ml::collect_garbage(&db, 1).await.unwrap(), 1);
    let keys: Vec<String> = sqlx::query_scalar("SELECT ml_key FROM ml_analyses")
        .fetch_all(&db)
        .await
        .unwrap();
    assert_eq!(keys, ["aa:1"]);
    assert_eq!(count(&db, "SELECT count(*) FROM ml_faces").await, 1);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn drain_interleaves_users_and_caps_live_jobs(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    let bob = common::seed_user_bare(&db).await;
    for hash in ["a1", "a2", "a3"] {
        common::seed_thumbnailed_picture(&db, alice, hash).await;
    }
    let b = common::seed_thumbnailed_picture(&db, bob, "b1").await;
    // Trashed rows are skipped; a duplicate key is enqueued once.
    let trashed = common::seed_thumbnailed_picture(&db, bob, "b2").await;
    sqlx::query("UPDATE pictures SET deleted_at = now() WHERE id = $1")
        .bind(trashed)
        .execute(&db)
        .await
        .unwrap();
    common::seed_thumbnailed_picture(&db, bob, "a1").await;

    let s = settings("2");
    assert_eq!(ml::drain(&db, &s).await.unwrap().enqueued, 2);
    let first = ml_jobs(&db).await;
    let mut keys: Vec<&str> = first.iter().map(|j| j.2.as_str()).collect();
    keys.sort();
    assert_eq!(
        keys,
        ["a1:1", "b1:1"],
        "one job per user before alice's second"
    );
    assert!(first.iter().any(|j| j.1 == b));

    // Two live jobs = the cap: nothing more until they finish.
    assert_eq!(ml::drain(&db, &s).await.unwrap().enqueued, 0);
    for (_, pic, key) in &first {
        record(&db, *pic, key, 0).await;
    }
    sqlx::query("UPDATE jobs SET status = 'completed'")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(ml::drain(&db, &s).await.unwrap().enqueued, 2);
    let mut keys: Vec<String> = ml_jobs(&db).await.into_iter().map(|j| j.2).collect();
    keys.sort();
    assert_eq!(
        keys,
        ["a1:1", "a2:1", "a3:1", "b1:1"],
        "every live key once, b2 trashed"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn ml_disabled_enqueues_nothing(db: PgPool) {
    let alice = common::seed_user_bare(&db).await;
    common::seed_thumbnailed_picture(&db, alice, "aa").await;
    let s = test_settings_with(&[("ML_ENABLED", "false")]);
    assert!(!s.get(keys::ML_ENABLED));
    ml::drain(&db, &s).await.unwrap();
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
