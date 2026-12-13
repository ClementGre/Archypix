//! Analyses in the backend (feature 40 §5): recording a worker's product, the drain pass, and the
//! status reads.

pub mod federation;
pub mod geo;
pub mod text;

use crate::clients::federation::FederationClient;
use crate::domain::job::{JobConfig, MlAnalyzeConfig};
use crate::infra::redis::Cache;
use crate::domain::ml::{self, MlStatusCounts};
use crate::infra::settings::keys;
use crate::repository::job::JobRepository;
use crate::repository::ml::{Flip, Flipped, MlCandidate, MlInstanceStats, MlOrigin, MlRepository};
use crate::repository::picture::PictureRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::routines::RoutineHandle;
use crate::routines::models::ModelRoutines;
use crate::services::grouping::board::find_people_model;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_common::settings::Settings;
use archypix_common::transfer::MlAnalysis;
use archypix_ml::MODEL_SET;
use serde::Serialize;
use sqlx::{Acquire, PgConnection, PgPool};
use std::collections::BTreeSet;
use tracing::info;
use uuid::Uuid;

/// The config of an `ml_analyze` job for a picture's current state (§5.2).
pub fn analyze_config(
    picture_id: Uuid,
    ml_key: String,
    orientation: Option<i16>,
    settings: &Settings,
) -> MlAnalyzeConfig {
    MlAnalyzeConfig {
        picture_id,
        ml_key,
        orientation: orientation.and_then(|o| u8::try_from(o).ok()).unwrap_or(1),
        faces: settings.get(keys::ML_FACES_ENABLED),
    }
}

/// Record an `ml_analyze` outcome for the key the job was bound to (§5.2). `None` (the job died)
/// fails the key's pending rows. Returns the users to wake once the transaction commits (a failure
/// may end a backlog).
pub async fn record_analysis(
    conn: &mut PgConnection,
    cfg: &MlAnalyzeConfig,
    analysis: Option<&MlAnalysis>,
) -> Result<Vec<Uuid>, AppError> {
    let Some(analysis) = analysis else {
        let failed = MlRepository::mark_failed(&mut *conn, &cfg.ml_key, MODEL_SET).await?;
        MlRepository::cancel_reanalysis(&mut *conn, &cfg.ml_key, MODEL_SET).await?;
        return Ok(failed);
    };
    ml::validate(analysis).map_err(AppError::BadRequest)?;
    record(conn, &cfg.ml_key, MlOrigin::Local, analysis, cfg.faces).await
}

/// Store a validated `analysis` for `ml_key` (or keep a concurrent one, unless flagged for
/// re-analysis: then it replaces it, §5.3), remap pins, and set every row of the key `analyzed`.
/// `faces`: whether detection ran. Returns the users to wake once the transaction commits.
async fn record(
    conn: &mut PgConnection,
    ml_key: &str,
    origin: MlOrigin,
    analysis: &MlAnalysis,
    faces: bool,
) -> Result<Vec<Uuid>, AppError> {
    let dropped = if MlRepository::insert_analysis(conn, ml_key, origin, analysis).await? {
        None
    } else {
        replace(conn, ml_key, analysis, faces).await?
    };
    let replaced = dropped.is_some();
    if let Some(n @ 1..) = dropped {
        info!(ml_key, dropped = n, "re-analysis dropped face corrections and hints with no matching face");
    }
    MlRepository::remap_face_refs(conn, MODEL_SET, Some(ml_key)).await?;
    let mut woken = users(&MlRepository::mark_analyzed(&mut *conn, ml_key, replaced).await?);
    // A `similar_to` reference re-analysed changes every picture's similarity (§11).
    woken.extend(TaggingServiceRepository::invalidate_referencing(&mut *conn, ml_key).await?);
    woken.sort();
    woken.dedup();
    Ok(woken)
}

/// Wake what reads analyses for `users` (post-commit): the pipeline (its handshake wakes the models,
/// 40 §3 inv. 8), and the people model's discovery once a user's backlog drained (§7.1).
pub async fn wake_readers(db: &PgPool, pipeline: &RoutineHandle<Uuid>, models: &ModelRoutines, users: &[Uuid]) {
    for &user_id in users {
        pipeline.trigger_debounced(user_id);
        wake_grow_if_drained(db, models, user_id).await;
    }
}

/// Wake the people model's discovery (`wake_grow`) when `user_id` has no analysis left pending.
pub async fn wake_grow_if_drained(db: &PgPool, models: &ModelRoutines, user_id: Uuid) {
    if MlRepository::has_pending(db, user_id).await.is_ok_and(|p| !p)
        && let Ok(Some(people)) = find_people_model(db, user_id).await
    {
        models.wake_grow(people.id);
    }
}

/// What one drain pass did.
#[derive(Debug, Default)]
pub struct DrainReport {
    pub reused: i64,
    pub unsupported: i64,
    pub stale: i64,
    pub pulled: federation::Pulled,
    pub enqueued: usize,
    /// Users whose rows changed status for reuse, staleness or a pulled analysis.
    pub users: Vec<Uuid>,
}

/// One `ml_drain` pass (§5.3): stale, reuse, unsupported, the enqueue top-up (round-robin across
/// users), the owner pull of received rows (§14), and a second top-up for the rows it left local.
/// Nothing when ML is off.
pub async fn drain(
    db: &PgPool,
    cache: &dyn Cache,
    settings: &Settings,
    fed: &FederationClient,
) -> Result<DrainReport, AppError> {
    if !settings.get(keys::ML_ENABLED) {
        return Ok(DrainReport::default());
    }
    let batch = settings.get(keys::ML_DRAIN_BATCH);
    let stale = until_drained(batch, || MlRepository::reset_stale(db, batch)).await?;
    MlRepository::remap_face_refs(
        &mut *db.acquire().await.map_err(map_sqlx_error)?,
        MODEL_SET,
        None,
    )
    .await?;
    let reused = until_drained(batch, || MlRepository::reuse_pending(db, MODEL_SET, batch)).await?;
    let unsupported = until_drained(batch, || MlRepository::mark_unsupported(db, batch)).await?;
    MlRepository::drop_unreachable_reanalysis(db).await?;
    // Local work first: a slow owner must not hold it back. Rows the pull leaves local follow.
    let mut enqueued = top_up(db, settings).await?;
    let pulled = federation::pull(db, cache, settings, fed).await?;
    if pulled.local + pulled.deferred > 0 {
        enqueued += top_up(db, settings).await?;
    }
    // Unsupported rows need no pipeline run, but may end a backlog.
    let mut users = users(reused.iter().chain(&stale).chain(&unsupported));
    users.extend(&pulled.users);
    users.sort();
    users.dedup();
    Ok(DrainReport {
        reused: count(&reused),
        unsupported: count(&unsupported),
        stale: count(&stale),
        pulled,
        enqueued,
        users,
    })
}

/// Admin re-analysis of everything (§5.3): flag every local analysis the drain can reach; the drain
/// re-runs them and each result replaces its analysis. Returns how many were flagged.
pub async fn request_reanalysis(db: &PgPool) -> Result<u64, AppError> {
    MlRepository::request_reanalysis(db, MODEL_SET).await
}

/// Replace the flagged analysis of `ml_key` in place with `analysis` (§5.3): new faces first, then
/// each face correction and hint moves to its one-to-one match, the rest dropped with the old
/// faces. `faces: false` (detection was off) keeps the old faces. `None`: not flagged.
async fn replace(
    conn: &mut PgConnection,
    ml_key: &str,
    analysis: &MlAnalysis,
    faces: bool,
) -> Result<Option<i64>, AppError> {
    // A savepoint inside the job's transaction; on its own, a transaction for the deferred
    // `(analysis_id, face_index)` uniqueness.
    let mut tx = conn.begin().await.map_err(map_sqlx_error)?;
    let Some(id) = MlRepository::lock_reanalysis(&mut tx, ml_key, MODEL_SET).await? else {
        return Ok(None);
    };
    let mut dropped = 0;
    if faces {
        let old = MlRepository::face_boxes(&mut *tx, id).await?;
        MlRepository::insert_faces(&mut tx, id, &analysis.faces).await?;
        let new: Vec<_> = MlRepository::face_boxes(&mut *tx, id)
            .await?
            .into_iter()
            .filter(|(f, _)| !old.iter().any(|(o, _)| o == f))
            .collect();
        let pairs = ml::match_faces(&old, &new);
        let old: Vec<Uuid> = old.into_iter().map(|(f, _)| f).collect();
        dropped = MlRepository::replace_faces(&mut tx, &pairs, &old).await?;
    }
    MlRepository::set_reanalysed(&mut *tx, id, &analysis.embedding).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Some(dropped))
}

/// Admin retry: every live `failed` row back to `pending` for the next drain.
/// Returns how many.
pub async fn retry_failed(db: &PgPool, settings: &Settings) -> Result<i64, AppError> {
    let batch = settings.get(keys::ML_DRAIN_BATCH);
    let flipped = until_drained(batch, || MlRepository::retry_failed(db, batch)).await?;
    Ok(count(&flipped))
}

/// Once fewer than half of `ml_queue_cap` `ml_analyze` jobs are live, top them up to it.
async fn top_up(db: &PgPool, settings: &Settings) -> Result<usize, AppError> {
    let cap = settings.get(keys::ML_QUEUE_CAP);
    let live = MlRepository::count_live_jobs(db).await?;
    let room = cap - live;
    if 2 * live >= cap || room <= 0 {
        return Ok(0);
    }
    let candidates = MlRepository::pending_candidates(db, MODEL_SET, room).await?;
    enqueue(db, settings, &candidates).await
}

async fn enqueue(
    db: &PgPool,
    settings: &Settings,
    candidates: &[MlCandidate],
) -> Result<usize, AppError> {
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let mut created = 0;
    for c in candidates {
        let config = JobConfig::MlAnalyze(analyze_config(
            c.picture_id,
            c.ml_key.clone(),
            c.orientation,
            settings,
        ));
        let job = JobRepository::create_idempotent(
            &mut *tx,
            c.user_id,
            Some(c.picture_id),
            &config,
            &ml::job_key(&c.ml_key),
        )
        .await?;
        created += job.created as usize;
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(created)
}

/// The `ml_gc` sweep (§5.4): delete analyses no picture row carries, in bounded batches, then the
/// text embeddings unused for `text_ttl_days` (§13.1). Returns both counts.
pub async fn collect_garbage(
    db: &PgPool,
    batch: i64,
    text_ttl_days: i64,
) -> Result<(u64, u64), AppError> {
    let mut deleted = 0;
    loop {
        let n = MlRepository::delete_orphans(db, batch).await?;
        deleted += n;
        if (n as i64) < batch {
            break;
        }
    }
    let cutoff = chrono::Utc::now().naive_utc() - chrono::Duration::days(text_ttl_days);
    let texts = MlRepository::delete_unused_text_embeddings(db, cutoff).await?;
    Ok((deleted, texts))
}

/// The image embedding of the user's live picture (a `similar_to` reference, §13.2): `404` when it
/// is not theirs or trashed, `409` until it is analysed.
pub async fn picture_embedding(
    db: &PgPool,
    user_id: Uuid,
    picture_id: Uuid,
) -> Result<Vec<f32>, AppError> {
    PictureRepository::find_by_id(db, picture_id)
        .await?
        .filter(|p| p.local_user_id == user_id && p.deleted_at.is_none())
        .ok_or(AppError::NotFound)?;
    MlRepository::embeddings(db, &[picture_id], MODEL_SET, Some(user_id))
        .await?
        .remove(&picture_id)
        .ok_or_else(|| AppError::Conflict(format!("picture {picture_id} is not analysed yet")))
}

/// `GET /ml/status`: the user's pictures per status.
pub async fn user_status(db: &PgPool, user_id: Uuid) -> Result<MlStatusCounts, AppError> {
    MlRepository::status_counts(db, Some(user_id)).await
}

/// `GET /admin/ml`.
#[derive(Debug, Serialize)]
pub struct MlAdminStatus {
    pub enabled: bool,
    pub faces_enabled: bool,
    pub model_set: &'static str,
    pub status: MlStatusCounts,
    pub live_jobs: i64,
    #[serde(flatten)]
    pub stats: MlInstanceStats,
}

pub async fn admin_status(db: &PgPool, settings: &Settings) -> Result<MlAdminStatus, AppError> {
    Ok(MlAdminStatus {
        enabled: settings.get(keys::ML_ENABLED),
        faces_enabled: settings.get(keys::ML_FACES_ENABLED),
        model_set: MODEL_SET,
        status: MlRepository::status_counts(db, None).await?,
        live_jobs: MlRepository::count_live_jobs(db).await?,
        stats: MlRepository::instance_stats(db).await?,
    })
}

/// Repeat a bounded drain step until a pass flips fewer than `batch` rows.
async fn until_drained<F, Fut>(batch: i64, mut step: F) -> Result<Flipped, AppError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Flipped, AppError>>,
{
    let mut all = Flipped::new();
    loop {
        let flipped = step().await?;
        let n = count(&flipped);
        all.extend(flipped);
        if n < batch {
            return Ok(all);
        }
    }
}

fn count(flipped: &Flipped) -> i64 {
    flipped.iter().map(|f| f.n).sum()
}

fn users<'a>(flipped: impl IntoIterator<Item = &'a Flip>) -> Vec<Uuid> {
    let set: BTreeSet<Uuid> = flipped.into_iter().map(|f| f.user_id).collect();
    set.into_iter().collect()
}
