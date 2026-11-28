//! `ml_analyses` / `ml_faces` and the `pictures.ml_status` transitions (feature 40 §5–§6).
//!
//! Status flips that change what the pipeline would read also re-NULL `last_pipeline_run_at`
//! (§3 invariant 7) and return the affected `(user, rows)` pairs for the caller to wake.

use crate::domain::ml::{MlStatus, MlStatusCounts};
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_common::transfer::MlAnalysis;
use chrono::NaiveDateTime;
use pgvector::HalfVector;
use sqlx::{Executor, PgConnection, Postgres, QueryBuilder};
use uuid::Uuid;

/// Where an analysis was computed (§14).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MlOrigin {
    Local,
    Remote,
}

impl MlOrigin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
        }
    }
}

/// A pending `ml_key` to analyse, with the row its job is attached to.
#[derive(Debug, Clone)]
pub struct MlCandidate {
    pub picture_id: Uuid,
    pub user_id: Uuid,
    pub ml_key: String,
    pub orientation: Option<i16>,
}

/// Instance-wide ML figures for the admin dashboard.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MlInstanceStats {
    pub analyses: i64,
    pub faces: i64,
    /// `ml_analyses` + `ml_faces`, indexes included.
    pub storage_bytes: i64,
    pub oldest_pending_at: Option<NaiveDateTime>,
}

/// `(user, rows flipped)` per affected user.
pub type Flipped = Vec<(Uuid, i64)>;

// Face rows per INSERT, well under the 65535 bind-parameter limit.
const FACE_INSERT_CHUNK: usize = 1000;

pub struct MlRepository;

impl MlRepository {
    /// Insert `analysis` for `ml_key` with its faces. `false` when one already exists for the key
    /// and model set (a concurrent job won): the existing row is kept.
    #[tracing::instrument(skip(conn, analysis))]
    pub async fn insert_analysis(
        conn: &mut PgConnection,
        ml_key: &str,
        origin: MlOrigin,
        analysis: &MlAnalysis,
    ) -> Result<bool, AppError> {
        let id: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO ml_analyses (ml_key, model_set, origin, embedding)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (ml_key, model_set) DO NOTHING
             RETURNING id",
        )
        .bind(ml_key)
        .bind(&analysis.model_set)
        .bind(origin.as_str())
        .bind(HalfVector::from_f32_slice(&analysis.embedding))
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        let Some(id) = id else { return Ok(false) };

        let faces: Vec<_> = analysis.faces.iter().enumerate().collect();
        for chunk in faces.chunks(FACE_INSERT_CHUNK) {
            let mut q = QueryBuilder::<Postgres>::new(
                "INSERT INTO ml_faces \
                 (analysis_id, face_index, bbox, landmarks, score, eligible, embedding) ",
            );
            q.push_values(chunk, |mut b, (i, f)| {
                b.push_bind(id)
                    .push_bind(*i as i16)
                    .push_bind(f.bbox.to_vec())
                    .push_bind(f.landmarks.to_vec())
                    .push_bind(f.score)
                    .push_bind(f.eligible)
                    .push_bind(HalfVector::from_f32_slice(&f.embedding));
            });
            q.build()
                .execute(&mut *conn)
                .await
                .map_err(map_sqlx_error)?;
        }
        Ok(true)
    }

    /// Set every row carrying `ml_key` `analyzed` and dirty. With `all = false` only the rows not
    /// yet `analyzed` are touched (the analysis already existed and was read before).
    #[tracing::instrument(skip(ex))]
    pub async fn mark_analyzed<'e, E>(ex: E, ml_key: &str, all: bool) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'analyzed', last_pipeline_run_at = NULL
                    WHERE ml_key = $1 AND ($2 OR ml_status <> 'analyzed')
                   RETURNING local_user_id)
               SELECT local_user_id AS "user_id!", count(*) AS "n!" FROM u GROUP BY 1"#,
            ml_key,
            all,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|r| (r.user_id, r.n)).collect())
    }

    /// Set the `pending` rows carrying `ml_key` `failed` (their job died).
    #[tracing::instrument(skip(ex))]
    pub async fn mark_failed<'e, E>(ex: E, ml_key: &str) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "UPDATE pictures SET ml_status = 'failed' WHERE ml_key = $1 AND ml_status = 'pending'",
            ml_key,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    /// Up to `limit` live `pending` rows whose key already has an analysis → `analyzed`, dirty.
    #[tracing::instrument(skip(ex))]
    pub async fn reuse_pending<'e, E>(
        ex: E,
        model_set: &str,
        limit: i64,
    ) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'analyzed', last_pipeline_run_at = NULL
                    WHERE id IN (
                        SELECT p.id FROM pictures p
                         WHERE p.ml_status = 'pending' AND p.deleted_at IS NULL
                           AND EXISTS (SELECT 1 FROM ml_analyses a
                                        WHERE a.ml_key = p.ml_key AND a.model_set = $1)
                         LIMIT $2)
                   RETURNING local_user_id)
               SELECT local_user_id AS "user_id!", count(*) AS "n!" FROM u GROUP BY 1"#,
            model_set,
            limit,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|r| (r.user_id, r.n)).collect())
    }

    /// Up to `limit` live, owned `pending` rows with no thumbnail and no thumbnail job in flight
    /// → `unsupported`.
    #[tracing::instrument(skip(ex))]
    pub async fn mark_unsupported<'e, E>(ex: E, limit: i64) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'unsupported'
                    WHERE id IN (
                        SELECT p.id FROM pictures p
                         WHERE p.ml_status = 'pending' AND p.deleted_at IS NULL
                           AND p.remote_picture_id IS NULL AND p.thumbnails_generated_at IS NULL
                           AND NOT EXISTS (SELECT 1 FROM jobs j
                                            WHERE j.picture_id = p.id
                                              AND j.job_type = 'gen_thumbnail'
                                              AND j.status IN ('pending', 'processing'))
                         LIMIT $1)
                   RETURNING local_user_id)
               SELECT local_user_id AS "user_id!", count(*) AS "n!" FROM u GROUP BY 1"#,
            limit,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|r| (r.user_id, r.n)).collect())
    }

    /// Up to `limit` live rows back to `pending`, dirty: `analyzed` with no analysis for their
    /// current key (orientation or content changed), or `unsupported` that gained a thumbnail.
    #[tracing::instrument(skip(ex))]
    pub async fn reset_stale<'e, E>(ex: E, model_set: &str, limit: i64) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'pending', last_pipeline_run_at = NULL
                    WHERE id IN (
                        SELECT p.id FROM pictures p
                         WHERE p.deleted_at IS NULL
                           AND ((p.ml_status = 'analyzed'
                                 AND NOT EXISTS (SELECT 1 FROM ml_analyses a
                                                  WHERE a.ml_key = p.ml_key AND a.model_set = $1))
                             OR (p.ml_status = 'unsupported'
                                 AND p.thumbnails_generated_at IS NOT NULL))
                         LIMIT $2)
                   RETURNING local_user_id)
               SELECT local_user_id AS "user_id!", count(*) AS "n!" FROM u GROUP BY 1"#,
            model_set,
            limit,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|r| (r.user_id, r.n)).collect())
    }

    /// Up to `limit` distinct pending keys with no live job, interleaving users (round-robin by
    /// ingest order). Owned rows need their thumbnails; an owned row stands for its key first.
    #[tracing::instrument(skip(ex))]
    pub async fn pending_candidates<'e, E>(
        ex: E,
        model_set: &str,
        limit: i64,
    ) -> Result<Vec<MlCandidate>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        // The idempotency key is `domain::ml::job_key`.
        sqlx::query_as!(
            MlCandidate,
            r#"SELECT id AS "picture_id!", local_user_id AS "user_id!", ml_key AS "ml_key!", orientation
                 FROM (SELECT c.*, row_number() OVER (PARTITION BY c.local_user_id
                                                      ORDER BY c.ingested_at, c.id) AS rn
                         FROM (SELECT DISTINCT ON (p.ml_key)
                                      p.id, p.local_user_id, p.ml_key, p.orientation, p.ingested_at
                                 FROM pictures p
                                WHERE p.ml_status = 'pending' AND p.deleted_at IS NULL
                                  AND (p.remote_picture_id IS NOT NULL
                                       OR p.thumbnails_generated_at IS NOT NULL)
                                  AND NOT EXISTS (
                                      SELECT 1 FROM jobs j
                                       WHERE j.idempotency_key = 'ml:' || p.ml_key || ':' || $1
                                         AND j.status IN ('pending', 'processing'))
                                ORDER BY p.ml_key, p.remote_picture_id IS NOT NULL, p.ingested_at) c) r
                ORDER BY rn, local_user_id
                LIMIT $2"#,
            model_set,
            limit,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// `ml_analyze` jobs `pending` or `processing`.
    #[tracing::instrument(skip(ex))]
    pub async fn count_live_jobs<'e, E>(ex: E) -> Result<i64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM jobs
                WHERE job_type = 'ml_analyze' AND status IN ('pending', 'processing')"#
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Delete up to `limit` analyses whose key no picture row carries (faces cascade).
    #[tracing::instrument(skip(ex))]
    pub async fn delete_orphans<'e, E>(ex: E, limit: i64) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "DELETE FROM ml_analyses WHERE id IN (
                 SELECT a.id FROM ml_analyses a
                  WHERE NOT EXISTS (SELECT 1 FROM pictures p WHERE p.ml_key = a.ml_key)
                  LIMIT $1)",
            limit,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    /// Live (untrashed) rows per status, for one user or the whole instance.
    #[tracing::instrument(skip(ex))]
    pub async fn status_counts<'e, E>(
        ex: E,
        user_id: Option<Uuid>,
    ) -> Result<MlStatusCounts, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            r#"SELECT ml_status AS "status!: MlStatus", count(*) AS "n!" FROM pictures
                WHERE deleted_at IS NULL AND ($1::uuid IS NULL OR local_user_id = $1)
                GROUP BY 1"#,
            user_id,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(MlStatusCounts::from_rows(
            rows.into_iter().map(|r| (r.status, r.n)),
        ))
    }

    #[tracing::instrument(skip(ex))]
    pub async fn instance_stats<'e, E>(ex: E) -> Result<MlInstanceStats, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            MlInstanceStats,
            r#"SELECT (SELECT count(*) FROM ml_analyses) AS "analyses!",
                      (SELECT count(*) FROM ml_faces) AS "faces!",
                      (pg_total_relation_size('ml_analyses')
                       + pg_total_relation_size('ml_faces'))::bigint AS "storage_bytes!",
                      (SELECT min(ingested_at) FROM pictures
                        WHERE ml_status = 'pending' AND deleted_at IS NULL) AS oldest_pending_at"#
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }
}
