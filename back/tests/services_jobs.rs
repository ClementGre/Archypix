mod common;

use archypix_back::domain::job::{ExifField, FullExif, GenThumbnailConfig, JobConfig};
use archypix_back::domain::picture::ExifSyncStatus;
use archypix_back::domain::routine::RecheckScope;
use archypix_back::routines::RoutineHandle;
use archypix_back::repository::picture::PictureRepository;
use archypix_back::routines::Routine;
use archypix_back::routines::job_watchdog::JobCleanupRoutine;
use archypix_back::services::jobs;
use archypix_common::error::AppError;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Mark a seeded picture as fully extracted and EXIF-capable so it passes the edit preflight.
async fn make_editable(db: &PgPool, picture_id: Uuid) {
    sqlx::query!(
        "UPDATE pictures
         SET mime_type = 'image/jpeg', thumbnails_generated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1",
        picture_id,
    )
    .execute(db)
    .await
    .unwrap();
}

fn gps_edit() -> (FullExif, Vec<ExifField>) {
    (
        FullExif {
            gps_lat: Some(45.0),
            gps_lng: Some(6.0),
            ..Default::default()
        },
        vec![],
    )
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn list_picture_jobs_rejects_wrong_owner(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let bob_id = common::seed_user(&db, "bob", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;

    let result = jobs::list_picture_jobs(&db, pic_id, bob_id).await;
    assert!(
        matches!(result, Err(AppError::NotFound)),
        "bob must not see alice's picture jobs"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn enqueue_edit_rejects_received_picture(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let bob_id = common::seed_user(&db, "bob", "pass").await;
    let alice_pic_id = common::seed_picture(&db, alice_id).await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    // Create a received picture for Bob that points at Alice's picture.
    let received = PictureRepository::create_received(
        &db,
        bob_id,
        &alice_pic_id.to_string(),
        "alice",
        "test.com",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None, // content_hash
        &FullExif::default(),
        None,
        None,
        None, // creator
        None, // remote_updated_at
    )
    .await
    .unwrap();

    let (set, clear) = gps_edit();
    let result = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, bob_id, &[received.id], set, clear).await;
    assert!(
        matches!(result, Err(AppError::BadRequest(_))),
        "editing a received picture must return BadRequest"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn enqueue_edit_rejects_picture_not_owned_by_user(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let bob_id = common::seed_user(&db, "bob", "pass").await;
    let alice_pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, alice_pic_id).await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    let result = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, bob_id, &[alice_pic_id], set, clear).await;
    assert!(
        matches!(result, Err(AppError::NotFound)),
        "bob must not enqueue edit for alice's picture"
    );
}

/// Feature 33 §4.1: `extracting` is the only state that refuses edits.
#[sqlx::test(migrator = "MIGRATOR")]
async fn enqueue_edit_rejects_still_processing_picture(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::Extracting)
        .await
        .unwrap();
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    let result = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear).await;
    assert!(
        matches!(result, Err(AppError::Conflict(_))),
        "editing a still-extracting picture must return Conflict (409)"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn edit_for_owned_picture_creates_job_and_marks_pending(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    let outcome = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear)
        .await
        .unwrap();

    assert_eq!(outcome.updated, vec![pic_id]);
    assert_eq!(outcome.jobs.len(), 1, "one reconcile job enqueued");
    assert!(outcome.unsupported.is_empty());

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Pending);
    assert_eq!(picture.gps_lat, Some(45.0));
    // The edit re-dirties the picture for pipeline re-evaluation.
    let last_run: Option<chrono::NaiveDateTime> = sqlx::query_scalar!(
        "SELECT last_pipeline_run_at FROM pictures WHERE id = $1",
        pic_id
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(last_run.is_none(), "edit must reset last_pipeline_run_at");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn edit_unsupported_format_is_db_only_no_job(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    sqlx::query!(
        "UPDATE pictures
         SET mime_type = 'image/bmp', thumbnails_generated_at = (now() AT TIME ZONE 'utc')
         WHERE id = $1",
        pic_id,
    )
    .execute(&db)
    .await
    .unwrap();
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    let outcome = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear)
        .await
        .unwrap();

    assert!(
        outcome.jobs.is_empty(),
        "no reconcile job for unsupported format"
    );
    assert_eq!(outcome.unsupported, vec![pic_id]);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::UnsupportedMime);
    assert_eq!(picture.gps_lat, Some(45.0), "DB still updated");
}

/// An unknown MIME is attempted, not pre-judged: it is a gap in our metadata, not evidence about
/// the file. The edit path must agree with `ingest_exif_status` and the worker's read, all three of
/// which treat `None` as "try it" — stamping the terminal `unsupported_mime` from missing
/// information would suppress every future job on a guess (feature 33 §10).
#[sqlx::test(migrator = "MIGRATOR")]
async fn edit_of_unknown_mime_is_attempted_not_pre_judged(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    sqlx::query!(
        "UPDATE pictures
         SET mime_type = NULL, thumbnails_generated_at = (now() AT TIME ZONE 'utc'),
             exif_sync_status = 'synced'
         WHERE id = $1",
        pic_id,
    )
    .execute(&db)
    .await
    .unwrap();
    assert_eq!(
        archypix_back::services::jobs::ingest_exif_status(None),
        ExifSyncStatus::Extracting,
        "ingest attempts an unknown MIME",
    );
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    let outcome = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear)
        .await
        .unwrap();

    assert_eq!(
        outcome.jobs.len(),
        1,
        "the write is attempted so the worker can return a real verdict"
    );
    assert!(outcome.unsupported.is_empty());

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Pending);
}

/// A worker verdict of `unsupported` is terminal (feature 31 §6): re-editing such a picture must
/// not flip it back to `pending` and enqueue a job that can only fail the same way.
#[sqlx::test(migrator = "MIGRATOR")]
async fn edit_of_worker_marked_unsupported_enqueues_no_job(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    // A jpeg: the MIME preflight alone would call this supported.
    sqlx::query!(
        "UPDATE pictures
         SET mime_type = 'image/jpeg',
             thumbnails_generated_at = (now() AT TIME ZONE 'utc'),
             exif_sync_status = 'unsupported_mime'::picture_exif_sync_status
         WHERE id = $1",
        pic_id,
    )
    .execute(&db)
    .await
    .unwrap();
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    let outcome = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear)
        .await
        .unwrap();

    assert!(
        outcome.jobs.is_empty(),
        "terminal state must not re-enqueue"
    );
    assert_eq!(outcome.unsupported, vec![pic_id]);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::UnsupportedMime);
    assert_eq!(picture.gps_lat, Some(45.0), "DB still updated");
}

/// A format the worker touches for neither EXIF nor thumbnails never gets `thumbnails_generated_at`
/// stamped, so the still-processing gate must not block its DB-only edit (regression: previously
/// permanently rejected with 409).
#[sqlx::test(migrator = "MIGRATOR")]
async fn edit_unsupported_format_without_thumbnails_is_allowed(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    // image/svg+xml: not EXIF-capable and not thumbnailable → thumbnails_generated_at stays NULL.
    sqlx::query!(
        "UPDATE pictures SET mime_type = 'image/svg+xml' WHERE id = $1",
        pic_id,
    )
    .execute(&db)
    .await
    .unwrap();
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    let outcome = jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear)
        .await
        .unwrap();

    assert_eq!(outcome.unsupported, vec![pic_id]);
    assert!(
        outcome.jobs.is_empty(),
        "no reconcile job for unsupported format"
    );

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::UnsupportedMime);
    assert_eq!(picture.gps_lat, Some(45.0), "DB still updated");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn set_and_clear_conflict_is_rejected(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    let set = FullExif {
        gps_lat: Some(45.0),
        gps_lng: Some(6.0),
        ..Default::default()
    };
    // Clearing GPS expands to lat+lng+alt, colliding with the set above.
    let result = jobs::edit_pictures_exif(
        &db,
        &common::InMemoryCache::new(),
        &waker,
        alice_id,
        &[pic_id],
        set,
        vec![ExifField::GpsAlt],
    )
    .await;
    assert!(
        matches!(result, Err(AppError::BadRequest(_))),
        "a field in both set and clear must be rejected"
    );
}

// ── Feature 31: revert to the physical file state ─────────────────────────────

/// Record a physical-file EXIF snapshot for `picture_id` (what a worker read back from S3).
async fn set_file_exif(db: &PgPool, picture_id: Uuid, snapshot: serde_json::Value) {
    sqlx::query!(
        "UPDATE pictures SET file_exif = $2 WHERE id = $1",
        picture_id,
        snapshot,
    )
    .execute(db)
    .await
    .unwrap();
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn revert_to_file_restores_the_snapshot_and_syncs(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    set_file_exif(
        &db,
        pic_id,
        serde_json::json!({"gps_lat": 10.0, "gps_lng": 20.0, "camera_brand": "Canon"}),
    )
    .await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    // The DB has moved on (a failed write left it diverged from the file).
    let (set, clear) = gps_edit();
    jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear)
        .await
        .unwrap();
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::WriteFailed)
        .await
        .unwrap();
    // …and no job is in flight any more (the failed one is terminal).
    sqlx::query!(
        "UPDATE jobs SET status = 'failed' WHERE picture_id = $1",
        pic_id
    )
    .execute(&db)
    .await
    .unwrap();

    let reverted = jobs::revert_picture_exif_to_file(&db, &common::InMemoryCache::new(), &waker, alice_id, pic_id)
        .await
        .unwrap();

    assert_eq!(reverted.exif_sync_status, ExifSyncStatus::Synced);
    assert_eq!(reverted.gps_lat, Some(10.0));
    assert_eq!(reverted.gps_lng, Some(20.0));
    assert_eq!(
        reverted.exif_data.0.camera_brand.as_deref(),
        Some("Canon"),
        "camera keys come back from the snapshot too"
    );
    // The reverted row keeps its file snapshot and is re-dirtied for the pipeline.
    assert!(reverted.file_exif.is_some());
    let last_run: Option<chrono::NaiveDateTime> = sqlx::query_scalar!(
        "SELECT last_pipeline_run_at FROM pictures WHERE id = $1",
        pic_id
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(last_run.is_none(), "revert must reset last_pipeline_run_at");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn revert_without_a_file_snapshot_conflicts(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    let result = jobs::revert_picture_exif_to_file(&db, &common::InMemoryCache::new(), &waker, alice_id, pic_id).await;
    assert!(matches!(result, Err(AppError::Conflict(_))));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn revert_while_a_reconcile_is_in_flight_conflicts(db: PgPool) {
    // The in-flight job would write its pre-revert target back to the file and re-diverge the row.
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    set_file_exif(&db, pic_id, serde_json::json!({"gps_lat": 10.0})).await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    let (set, clear) = gps_edit();
    jobs::edit_pictures_exif(&db, &common::InMemoryCache::new(), &waker, alice_id, &[pic_id], set, clear)
        .await
        .unwrap();

    let result = jobs::revert_picture_exif_to_file(&db, &common::InMemoryCache::new(), &waker, alice_id, pic_id).await;
    assert!(matches!(result, Err(AppError::Conflict(_))));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn revert_rejects_a_foreign_picture(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let bob_id = common::seed_user(&db, "bob", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    set_file_exif(&db, pic_id, serde_json::json!({"gps_lat": 10.0})).await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    let result = jobs::revert_picture_exif_to_file(&db, &common::InMemoryCache::new(), &waker, bob_id, pic_id).await;
    assert!(matches!(result, Err(AppError::NotFound)));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn resync_is_allowed_from_write_failed(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::WriteFailed)
        .await
        .unwrap();
    let waker = RoutineHandle::<Uuid>::disconnected();

    let job = jobs::resync_picture_exif(&db, &waker, alice_id, pic_id)
        .await
        .unwrap();
    assert_eq!(job.picture_id, Some(pic_id));
    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        picture.exif_sync_status,
        ExifSyncStatus::Pending,
        "retry puts the picture back in the sync queue"
    );
}

// ── Feature 33 §8: re-extraction ─────────────────────────────────────────────

/// Re-extraction makes the **file** authoritative (31 §5), so a row holding an unsynced DB edit is
/// refused rather than silently losing it.
#[sqlx::test(migrator = "MIGRATOR")]
async fn reextract_refuses_rows_with_unsynced_edits(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let waker = RoutineHandle::<Uuid>::disconnected();

    for status in [
        ExifSyncStatus::Pending,
        ExifSyncStatus::PendingJobCreation,
        ExifSyncStatus::WriteFailed,
    ] {
        let pic_id = common::seed_picture(&db, alice_id).await;
        make_editable(&db, pic_id).await;
        PictureRepository::set_exif_sync_status(&db, pic_id, status)
            .await
            .unwrap();
        let result = jobs::reextract_picture_exif(&db, &waker, alice_id, pic_id).await;
        assert!(
            matches!(result, Err(AppError::Conflict(_))),
            "{status:?} must be refused"
        );
    }
}

/// `extract_failed` is exactly the state a re-extract exists to settle.
#[sqlx::test(migrator = "MIGRATOR")]
async fn reextract_is_allowed_from_extract_failed(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::ExtractFailed)
        .await
        .unwrap();
    let waker = RoutineHandle::<Uuid>::disconnected();

    let job = jobs::reextract_picture_exif(&db, &waker, alice_id, pic_id)
        .await
        .unwrap();
    assert_eq!(job.picture_id, Some(pic_id));
    assert!(
        job.idempotency_key.is_none(),
        "a re-extract reads whatever is on disk now — there is no content to key on (§8)"
    );
    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Extracting);

    // The in-flight guard takes the key's place: a second call conflicts.
    let again = jobs::reextract_picture_exif(&db, &waker, alice_id, pic_id).await;
    assert!(matches!(again, Err(AppError::Conflict(_))));
}

// ── gen_thumbnail idempotency ─────────────────────────────────────────────────

/// Two enqueues for the same bytes collapse into the job already in flight instead of raising a
/// 409, so an upload-complete retry is a no-op.
#[sqlx::test(migrator = "MIGRATOR")]
async fn enqueue_thumbnail_dedupes_the_same_bytes_while_live(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;

    let first = jobs::enqueue_thumbnail_job(&db, alice_id, pic_id, true, Some("hash-a"))
        .await
        .unwrap();
    let retry = jobs::enqueue_thumbnail_job(&db, alice_id, pic_id, true, Some("hash-a"))
        .await
        .unwrap();
    assert_eq!(retry.id, first.id, "the retry must return the live job");
}

/// New bytes are new work: a WebDAV overwrite gets its own extraction even while the previous one is
/// still in flight on the old bytes (feature 06 §7).
#[sqlx::test(migrator = "MIGRATOR")]
async fn enqueue_thumbnail_for_new_bytes_is_a_new_job(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;

    let first = jobs::enqueue_thumbnail_job(&db, alice_id, pic_id, true, Some("hash-a"))
        .await
        .unwrap();
    let overwrite = jobs::enqueue_thumbnail_job(&db, alice_id, pic_id, true, Some("hash-b"))
        .await
        .unwrap();
    assert_ne!(overwrite.id, first.id);
}

/// The key guards the queue, not all of history: once the extraction is terminal the same bytes can
/// be re-enqueued, with no dependency on `JobCleanupRoutine`'s retention window.
#[sqlx::test(migrator = "MIGRATOR")]
async fn enqueue_thumbnail_after_completion_is_a_new_job(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;

    let first = jobs::enqueue_thumbnail_job(&db, alice_id, pic_id, true, Some("hash-a"))
        .await
        .unwrap();
    sqlx::query!(
        "UPDATE jobs SET status = 'completed', completed_at = (now() AT TIME ZONE 'utc') WHERE id = $1",
        first.id,
    )
        .execute(&db)
        .await
        .unwrap();

    let again = jobs::enqueue_thumbnail_job(&db, alice_id, pic_id, true, Some("hash-a"))
        .await
        .unwrap();
    assert_ne!(again.id, first.id, "a terminal job must release its key");
}

// ── admin EXIF recheck sweep ──────────────────────────────────────────────────

/// One sweep tick enqueues an extraction per matching row and stamps each `extracting`, so an edit
/// cannot race the re-read (feature 33 §8).
#[sqlx::test(migrator = "MIGRATOR")]
async fn recheck_sweep_enqueues_and_stamps_extracting(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::UnsupportedMime)
        .await
        .unwrap();

    let pass =
        jobs::recheck_exif_batch(&db, RecheckScope::Mime, None, Uuid::new_v4(), None, 10)
            .await
            .unwrap();
    assert_eq!(pass.enqueued, 1);

    let picture = PictureRepository::find_by_id(&db, pic_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Extracting);
    assert_eq!(
        jobs::list_picture_jobs(&db, pic_id, alice_id)
            .await
            .unwrap()
            .len(),
        1
    );
}

/// A tick that re-sees a row within the same sweep (the cursor is the first guard; here it is
/// bypassed) reuses the live job instead of failing on the key.
#[sqlx::test(migrator = "MIGRATOR")]
async fn recheck_sweep_repeating_within_one_sweep_is_a_no_op(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    let sweep = Uuid::new_v4();

    for _ in 0..2 {
        PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::UnsupportedMime)
            .await
            .unwrap();
        sqlx::query!(
            "UPDATE jobs SET picture_id = NULL WHERE picture_id = $1",
            pic_id
        )
        .execute(&db)
        .await
        .unwrap();
        jobs::recheck_exif_batch(&db, RecheckScope::Mime, None, sweep, None, 10)
            .await
            .unwrap();
    }

    let live = sqlx::query_scalar!(
        "SELECT count(*) FROM jobs WHERE owner_id = $1 AND idempotency_key IS NOT NULL",
        alice_id,
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        live,
        Some(1),
        "the sweep-scoped key must collapse the repeat"
    );
}

/// Mark `picture_id` as having observed its own file — what a real extraction leaves behind.
async fn set_file_snapshot(db: &PgPool, picture_id: Uuid) {
    sqlx::query!(
        "UPDATE pictures SET file_exif = '{}'::jsonb WHERE id = $1",
        picture_id
    )
    .execute(db)
    .await
    .unwrap();
}

/// The job config the sweep enqueued for `picture_id`.
async fn gen_thumbnail_config(db: &PgPool, picture_id: Uuid) -> GenThumbnailConfig {
    let config = sqlx::query_scalar!(
        "SELECT config FROM jobs WHERE picture_id = $1 AND job_type = 'gen_thumbnail'",
        picture_id,
    )
    .fetch_one(db)
    .await
    .unwrap();
    match serde_json::from_value(config).unwrap() {
        JobConfig::GenThumbnail(cfg) => cfg,
        other => panic!("expected gen_thumbnail, got {other:?}"),
    }
}

/// The `synced` scope (feature 36 §5): a re-read row lands back in `synced`, so only the keyset
/// cursor ends the sweep; an already-thumbnailed row is re-read without regenerating thumbnails.
#[sqlx::test(migrator = "MIGRATOR")]
async fn synced_sweep_reads_metadata_only_and_terminates(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;
    set_file_snapshot(&db, pic_id).await;
    let sweep = Uuid::new_v4();

    let pass = jobs::recheck_exif_batch(&db, RecheckScope::Synced, None, sweep, None, 10)
        .await
        .unwrap();
    assert_eq!(pass.enqueued, 1);
    let cfg = gen_thumbnail_config(&db, pic_id).await;
    assert!(cfg.is_initial && cfg.metadata_only);

    // The job lands: the row is `synced` again and has no job in flight.
    sqlx::query!(
        "UPDATE jobs SET status = 'completed', completed_at = (now() AT TIME ZONE 'utc') WHERE picture_id = $1",
        pic_id,
    )
    .execute(&db)
    .await
    .unwrap();
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::Synced)
        .await
        .unwrap();

    let again = jobs::recheck_exif_batch(&db, RecheckScope::Synced, None, sweep, pass.cursor, 10)
        .await
        .unwrap();
    assert_eq!(again.enqueued, 0, "the cursor must not revisit a row the sweep already re-read");
}

/// A `synced` row that never observed its own file (a physical copy seeded from a received
/// picture's effective EXIF) would lose the recipient's overrides to a re-read — it is skipped.
#[sqlx::test(migrator = "MIGRATOR")]
async fn synced_sweep_skips_rows_without_a_file_snapshot(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    make_editable(&db, pic_id).await;

    let pass = jobs::recheck_exif_batch(&db, RecheckScope::Synced, None, Uuid::new_v4(), None, 10)
        .await
        .unwrap();
    assert_eq!(pass.enqueued + pass.skipped, 0);
    let picture = PictureRepository::find_by_id(&db, pic_id).await.unwrap().unwrap();
    assert_eq!(picture.exif_sync_status, ExifSyncStatus::Synced, "left untouched");
}

/// A row that never got thumbnails (its extraction job failed before them) still gets them.
#[sqlx::test(migrator = "MIGRATOR")]
async fn recheck_of_an_unthumbnailed_row_is_a_full_job(db: PgPool) {
    let alice_id = common::seed_user(&db, "alice", "pass").await;
    let pic_id = common::seed_picture(&db, alice_id).await;
    PictureRepository::set_exif_sync_status(&db, pic_id, ExifSyncStatus::ExtractFailed)
        .await
        .unwrap();

    jobs::recheck_exif_batch(&db, RecheckScope::Failed, None, Uuid::new_v4(), None, 10)
        .await
        .unwrap();
    assert!(!gen_thumbnail_config(&db, pic_id).await.metadata_only);
}

/// The state left by a worker that took a refused write for done: only pictures whose file really lacks
/// an edit are found, never re-read, and written again with the library's values (feature 31 §3.5).
#[sqlx::test(migrator = "MIGRATOR")]
async fn edits_taken_for_written_are_found_spared_and_written(db: PgPool) {
    let settings = archypix_back::infra::settings::test_settings_with(&[]);
    let alice = common::seed_user(&db, "alice", "pass").await;
    let library = "captured_at = '2024-06-01 12:00:00.5', gps_lat = 48.858370123, gps_lng = -2.294481,
                   exif_data = '{\"iso_speed\":100000,\"focal_length_mm\":26.4}'";
    let rounded = r#"{"captured_at":"2024-06-01T12:00:00","gps_lat":48.85837,"gps_lng":-2.29448,
                      "iso_speed":100000,"focal_length_mm":26.0}"#;
    let add = async |mime: Option<&str>, file: Option<String>, then: &str| {
        let id = common::seed_picture(&db, alice).await;
        make_editable(&db, id).await;
        let first = format!("UPDATE pictures SET {library}, mime_type = $2, file_exif = $3::jsonb WHERE id = $1");
        sqlx::query(sqlx::AssertSqlSafe(first)).bind(id).bind(mime).bind(file).execute(&db).await.unwrap();
        if !then.is_empty() {
            let then = format!("UPDATE pictures SET {then} WHERE id = $1");
            sqlx::query(sqlx::AssertSqlSafe(then)).bind(id).execute(&db).await.unwrap();
        }
        id
    };
    let jpeg = Some("image/jpeg");
    let without = |field: &str| {
        let mut file: serde_json::Value = serde_json::from_str(rounded).unwrap();
        file.as_object_mut().unwrap().remove(field).unwrap();
        Some(file.to_string())
    };

    // Nothing to report: rounded by its tags, never read, a video, in the trash, still pending.
    let same = add(jpeg, Some(rounded.into()), "").await;
    let never_read = add(jpeg, None, "").await;
    add(Some("video/mp4"), without("iso_speed"), "").await;
    add(jpeg, without("iso_speed"), "deleted_at = now()").await;
    let pending = add(jpeg, without("iso_speed"), "exif_sync_status = 'pending'").await;
    // A value the file lacks, a location removed from the library only, a type nobody recorded.
    let lacks = add(jpeg, without("iso_speed"), "").await;
    let kept_gps = add(jpeg, Some(rounded.into()), "gps_lat = NULL, gps_lng = NULL").await;
    let untyped = add(None, without("captured_at"), "").await;

    let admin = common::Api::with(
        &db,
        &settings,
        common::federation::admin_jwt(&settings, "admin", Uuid::new_v4()),
    );
    let uri = "/api/admin/pictures/unwritten-edits";
    let (status, body) = admin.request("GET", &format!("{uri}?limit=2&offset=1"), None).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["total"], 3);
    assert_eq!(body["pictures"].as_array().unwrap().len(), 2);
    let (_, body) = admin.request("GET", uri, None).await;
    let found = |i: usize| (body["pictures"][i]["picture_id"].clone(), body["pictures"][i]["fields"].clone());
    let mut all = [found(0), found(1), found(2)];
    let mut expected = [
        (json!(lacks), json!(["iso_speed"])),
        (json!(kept_gps), json!(["gps_lat", "gps_lng"])),
        (json!(untyped), json!(["captured_at"])),
    ];
    all.sort_by_key(|f| f.0.to_string());
    expected.sort_by_key(|f| f.0.to_string());
    assert_eq!(all, expected);
    assert_eq!(body["pictures"][0]["owner_username"], "alice");
    assert!(!body.to_string().contains("48.85"), "no value: {body}");
    let user = common::Api::new(&db, "alice", alice);
    assert_eq!(user.request("GET", uri, None).await.0, 401);

    // Their owner sees the same fields on the picture itself.
    let details = async |id: Uuid| {
        let (_, body) = user.request("GET", &format!("/api/authenticated/pictures/{id}"), None).await;
        body["exif_fields_differing_from_file"].clone()
    };
    assert_eq!(details(lacks).await, json!(["iso_speed"]));
    assert_eq!(details(kept_gps).await, json!(["gps_lat", "gps_lng"]));
    assert_eq!(details(pending).await, json!(["iso_speed"]), "whatever the status");
    assert_eq!(details(same).await, json!([]));
    assert_eq!(details(never_read).await, json!([]));

    // No path re-reads them.
    let waker = RoutineHandle::<Uuid>::disconnected();
    let reread = jobs::reextract_picture_exif(&db, &waker, alice, lacks).await;
    assert!(matches!(reread, Err(AppError::Conflict(_))));
    let pass = jobs::recheck_exif_batch(&db, RecheckScope::Synced, None, Uuid::new_v4(), None, 10)
        .await
        .unwrap();
    assert_eq!((pass.enqueued, pass.skipped), (2, 3), "the rounded one and the video are read");
    jobs::regenerate_thumbnails(&db, false, true, 100).await.unwrap();
    let status_of = async |id| PictureRepository::find_by_id(&db, id).await.unwrap().unwrap().exif_sync_status;
    assert_eq!(status_of(same).await, ExifSyncStatus::Extracting);
    assert_eq!(status_of(pending).await, ExifSyncStatus::Pending);
    for id in [lacks, kept_gps, untyped] {
        assert_eq!(status_of(id).await, ExifSyncStatus::Synced);
    }

    // Their owner can have one written; the admin, the others.
    jobs::resync_picture_exif(&db, &waker, alice, lacks).await.unwrap();
    let (status, body) = admin.request("POST", &format!("{uri}/write"), None).await;
    assert_eq!((status.as_u16(), &body["queued"]), (200, &json!(2)));
    assert_eq!(jobs::create_deferred_exif_jobs(&db, 10).await.unwrap(), 2);
    let row = PictureRepository::find_by_id(&db, kept_gps).await.unwrap().unwrap();
    assert_eq!((row.exif_sync_status, row.gps_lat), (ExifSyncStatus::Pending, None));
    let (_, body) = admin.request("GET", uri, None).await;
    assert_eq!(body["total"], 0);
}

// ── Job cleanup routine (was src/routines/job_watchdog.rs::tests) ─────────────



#[sqlx::test(migrator = "MIGRATOR")]
async fn cleanup_task_tick_deletes_old_terminal_jobs(db: PgPool) {
    let user_id = uuid::Uuid::new_v4();
    sqlx::query!(
        "INSERT INTO users (id, username, email, display_name) VALUES ($1, $2, $3, $4)",
        user_id,
        "cleanup_user",
        "cleanup@test.com",
        "Cleanup User",
    )
    .execute(&db)
    .await
    .unwrap();

    // Old completed job — should be pruned.
    sqlx::query!(
        "INSERT INTO jobs (owner_id, job_type, status, completed_at)
         VALUES ($1, 'gen_thumbnail', 'completed', (now() AT TIME ZONE 'utc') - INTERVAL '40 days')",
        user_id,
    )
        .execute(&db)
        .await
        .unwrap();
    // Recent completed job — should remain.
    sqlx::query!(
        "INSERT INTO jobs (owner_id, job_type, status, completed_at)
         VALUES ($1, 'gen_thumbnail', 'completed', (now() AT TIME ZONE 'utc'))",
        user_id,
    )
    .execute(&db)
    .await
    .unwrap();
    // Pending job — never touched.
    sqlx::query!(
        "INSERT INTO jobs (owner_id, job_type, status) VALUES ($1, 'gen_thumbnail', 'pending')",
        user_id,
    )
    .execute(&db)
    .await
    .unwrap();

    let settings = archypix_back::infra::settings::test_settings_with(&[]);
    let task = JobCleanupRoutine::new(db.clone(), settings);
    task.run(()).await.unwrap();

    let remaining: i64 = sqlx::query_scalar!("SELECT COUNT(*) FROM jobs")
        .fetch_one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remaining, 2, "only the old completed job should be deleted");
}

/// Run `work` on a picture whose status another transaction, not committed yet, changes to `to`. Returns its
/// result, the status left and the number of extraction jobs.
async fn racing<T>(
    db: &PgPool,
    pic_id: Uuid,
    to: ExifSyncStatus,
    work: impl Future<Output = T>,
) -> (T, ExifSyncStatus, i64) {
    let mut other = db.begin().await.unwrap();
    PictureRepository::set_exif_sync_status(&mut *other, pic_id, to).await.unwrap();
    let (result, ()) = tokio::join!(work, async {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        other.commit().await.unwrap();
    });
    let picture = PictureRepository::find_by_id(db, pic_id).await.unwrap().unwrap();
    let extractions =
        sqlx::query_scalar("SELECT COUNT(*) FROM jobs WHERE picture_id = $1 AND job_type = 'gen_thumbnail'")
            .bind(pic_id)
            .fetch_one(db)
            .await
            .unwrap();
    (result, picture.exif_sync_status, extractions)
}

/// An edit saved while a re-extraction is being queued wins, and one that comes later is refused.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_edit_and_a_reextraction_exclude_each_other(db: PgPool) {
    let alice = common::seed_user(&db, "alice", "pass").await;
    let pic = common::seed_picture(&db, alice).await;
    make_editable(&db, pic).await;
    set_file_exif(&db, pic, json!({})).await;
    let waker = RoutineHandle::<Uuid>::disconnected();
    let cache = common::InMemoryCache::new();
    let synced = async || {
        PictureRepository::set_exif_sync_status(&db, pic, ExifSyncStatus::Synced).await.unwrap()
    };
    let pending = ExifSyncStatus::Pending;

    let sweep = jobs::recheck_exif_batch(&db, RecheckScope::Synced, None, Uuid::new_v4(), None, 10);
    let (pass, status, extractions) = racing(&db, pic, pending, sweep).await;
    assert_eq!((pass.unwrap().enqueued, status, extractions), (0, pending, 0));

    synced().await;
    let regeneration = jobs::regenerate_thumbnails(&db, false, true, 10);
    let (queued, status, extractions) = racing(&db, pic, pending, regeneration).await;
    assert_eq!((queued.unwrap(), status, extractions), (0, pending, 0));

    synced().await;
    let reading = jobs::reextract_picture_exif(&db, &waker, alice, pic);
    let (job, status, extractions) = racing(&db, pic, pending, reading).await;
    assert!(matches!(job, Err(AppError::Conflict(_))));
    assert_eq!((status, extractions), (pending, 0));

    synced().await;
    let (set, clear) = gps_edit();
    let pics = [pic];
    let edit = jobs::edit_pictures_exif(&db, &cache, &waker, alice, &pics, set, clear);
    let (edited, status, _) = racing(&db, pic, ExifSyncStatus::Extracting, edit).await;
    assert!(matches!(edited, Err(AppError::Conflict(_))));
    assert_eq!(status, ExifSyncStatus::Extracting);

    PictureRepository::set_exif_sync_status(&db, pic, ExifSyncStatus::WriteFailed).await.unwrap();
    let resync = jobs::resync_picture_exif(&db, &waker, alice, pic);
    let (job, status, _) = racing(&db, pic, ExifSyncStatus::Extracting, resync).await;
    assert!(job.is_err());
    assert_eq!(status, ExifSyncStatus::Extracting);
}

/// Only a job queued for the bytes the picture still claims to have can say that they are others.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_file_that_is_not_the_one_hashed_is_noticed(db: PgPool) {
    let alice = common::seed_user(&db, "alice", "pass").await;
    let pic = common::seed_picture(&db, alice).await;
    let job = jobs::enqueue_thumbnail_job(&db, alice, pic, true, Some("AA")).await.unwrap();
    let other = |recorded: &str, computed: &str| jobs::read_other_bytes(&job, pic, recorded, computed);
    assert!(other("AA", "bb"));
    assert!(!other("AA", "aa"));
    assert!(!other("cc", "aa"), "overwritten since");
    let regenerated = jobs::enqueue_thumbnail_job(&db, alice, pic, false, None).await.unwrap();
    assert!(!jobs::read_other_bytes(&regenerated, pic, "AA", "bb"));
}

/// `GET /activity`: the caller's waiting work only, each count leaving once its work is done.
#[sqlx::test(migrator = "MIGRATOR")]
async fn activity_counts_the_waiting_work_of_one_user(db: PgPool) {
    use archypix_back::repository::activity::{Activity, ActivityRepository};
    let user = common::seed_user_bare(&db).await;
    let other = common::seed_user(&db, "other", "password").await;
    let picture = common::seed_picture(&db, user).await;
    common::seed_picture(&db, other).await;
    let counts = || async { ActivityRepository::counts(&db, user).await.unwrap() };
    let run = |sql: &'static str| {
        let db = db.clone();
        async move { sqlx::query(sql).bind(user).execute(&db).await.unwrap() }
    };
    let analysis = counts().await.analysis;
    let of = |tagging, metadata_writes, thumbnails| Activity { tagging, metadata_writes, thumbnails, analysis };

    assert_eq!(counts().await.tagging, 1, "never run");
    common::run_pipeline(&db, user).await;
    run("UPDATE pictures SET exif_sync_status = 'synced' WHERE local_user_id = $1").await;
    assert_eq!(counts().await, of(0, 0, 0));

    run("INSERT INTO tagging_services (owner_id, service_type) VALUES ($1, 'rule')").await;
    assert_eq!(counts().await.tagging, 1, "a service changed since");
    run("UPDATE tagging_services SET enabled = false WHERE owner_id = $1").await;
    run("UPDATE pictures SET exif_sync_status = 'pending_job_creation' WHERE local_user_id = $1").await;
    run("INSERT INTO jobs (owner_id, job_type) VALUES ($1, 'gen_thumbnail'), ($1, 'ml_analyze')").await;
    assert_eq!(counts().await, of(0, 1, 1));
    run("UPDATE jobs SET status = 'completed' WHERE owner_id = $1").await;
    sqlx::query("UPDATE pictures SET ml_status = 'analyzed' WHERE id = $1").bind(picture).execute(&db).await.unwrap();
    assert_eq!(counts().await.thumbnails, 0);
    assert_eq!(counts().await.analysis, 0);
}
