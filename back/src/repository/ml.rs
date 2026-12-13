//! `ml_analyses` / `ml_faces` and the `pictures.ml_status` transitions (feature 40 §5–§6).
//!
//! Every status flip records the key it was decided for (`ml_status_key`) and returns the affected
//! users for the caller to wake. A flip that gains or loses an analysis also invalidates the row for
//! users whose pipeline reads analyses (`reads_analyses`, §3 invariant 7).

use crate::domain::grouping::people::{Face, HintWho};
use crate::domain::ml::{MlStatus, MlStatusCounts};
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_common::transfer::{MlAnalysis, MlFace};
use chrono::{NaiveDateTime, TimeDelta};
use pgvector::{HalfVector, Vector};
use sqlx::{Executor, PgConnection, Postgres, QueryBuilder};
use std::collections::HashMap;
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

/// A received row to ask its origin owner for (§14), with its user's name (the token subject).
#[derive(Debug, Clone)]
pub struct MlPullCandidate {
    pub picture_id: Uuid,
    pub username: String,
    pub ml_key: String,
    pub owner_username: String,
    pub owner_instance: String,
}

/// Instance-wide ML figures for the admin dashboard.
#[derive(Debug, Clone, serde::Serialize)]
pub struct MlInstanceStats {
    pub analyses: i64,
    /// Analyses flagged for an admin re-analysis, not yet replaced.
    pub reanalyzing: i64,
    pub faces: i64,
    /// `ml_analyses` + `ml_faces`, indexes included.
    pub storage_bytes: i64,
    pub oldest_pending_at: Option<NaiveDateTime>,
}

/// Rows flipped for one user.
#[derive(Debug, Clone)]
pub struct Flip {
    pub user_id: Uuid,
    pub n: i64,
}

pub type Flipped = Vec<Flip>;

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
        Self::insert_faces(conn, id, &analysis.faces).await?;
        Ok(true)
    }

    /// Faces of analysis `id`, indexed from 0.
    pub async fn insert_faces(
        conn: &mut PgConnection,
        id: Uuid,
        faces: &[MlFace],
    ) -> Result<(), AppError> {
        let faces: Vec<_> = faces.iter().enumerate().collect();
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
        Ok(())
    }

    /// Lock the analysis of `ml_key` if an admin asked to re-run it (`reanalyze`).
    #[tracing::instrument(skip(conn))]
    pub async fn lock_reanalysis(
        conn: &mut PgConnection,
        ml_key: &str,
        model_set: &str,
    ) -> Result<Option<Uuid>, AppError> {
        sqlx::query_scalar!(
            "SELECT id FROM ml_analyses
              WHERE ml_key = $1 AND model_set = $2 AND reanalyze FOR UPDATE",
            ml_key,
            model_set,
        )
        .fetch_optional(&mut *conn)
        .await
        .map_err(map_sqlx_error)
    }

    /// The faces of analysis `id` with their boxes.
    #[tracing::instrument(skip(ex))]
    pub async fn face_boxes<'e, E>(ex: E, id: Uuid) -> Result<Vec<(Uuid, [f32; 4])>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT id, bbox FROM ml_faces WHERE analysis_id = $1 ORDER BY face_index",
            id
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|r| (r.id, r.bbox.try_into().unwrap_or_default()))
            .collect())
    }

    /// Move the pins, holds, flags and hints of each `(old, new)` face pair onto `new`, then delete
    /// the faces `old` (unpaired ones included, cascading their references). Returns the
    /// references dropped.
    #[tracing::instrument(skip(conn, pairs, old), fields(pairs = pairs.len(), old = old.len()))]
    pub async fn replace_faces(
        conn: &mut PgConnection,
        pairs: &[(Uuid, Uuid)],
        old: &[Uuid],
    ) -> Result<i64, AppError> {
        let (from, to): (Vec<Uuid>, Vec<Uuid>) = pairs.iter().copied().unzip();
        // The new faces are fresh, so nothing conflicts; the final count reads the pre-move state.
        let dropped = sqlx::query_scalar!(
            r#"WITH m AS (SELECT * FROM unnest($1::uuid[], $2::uuid[]) AS m(old_face, new_face)),
                   pins AS (
                       UPDATE face_pins fp SET face_id = m.new_face FROM m WHERE fp.face_id = m.old_face),
                   flags AS (
                       UPDATE face_flags ff SET face_id = m.new_face FROM m WHERE ff.face_id = m.old_face),
                   hints AS (
                       UPDATE ml_face_hints h SET face_id = m.new_face FROM m WHERE h.face_id = m.old_face),
                   gone AS (SELECT id FROM unnest($3::uuid[]) AS g(id) WHERE id <> ALL($1))
               SELECT (SELECT count(*) FROM face_pins WHERE face_id IN (SELECT id FROM gone))
                    + (SELECT count(*) FROM face_flags WHERE face_id IN (SELECT id FROM gone))
                    + (SELECT count(*) FROM ml_face_hints WHERE face_id IN (SELECT id FROM gone))
                      AS "dropped!""#,
            &from,
            &to,
            old,
        )
        .fetch_one(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        sqlx::query!("DELETE FROM ml_faces WHERE id = ANY($1)", old)
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        Ok(dropped)
    }

    /// Store a re-analysis's embedding on analysis `id` and clear its flag.
    #[tracing::instrument(skip(ex, embedding))]
    pub async fn set_reanalysed<'e, E>(ex: E, id: Uuid, embedding: &[f32]) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE ml_analyses
                SET embedding = $2, reanalyze = false, analyzed_at = now() AT TIME ZONE 'utc'
              WHERE id = $1",
            id,
            HalfVector::from_f32_slice(embedding) as HalfVector,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Flag for re-analysis every local analysis of `model_set` the drain can reach: a live,
    /// analysed row carries its key and is analysable (thumbnailed, or received). Received
    /// analyses stay the owner pull's (§14). Returns how many.
    #[tracing::instrument(skip(ex))]
    pub async fn request_reanalysis<'e, E>(ex: E, model_set: &str) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "UPDATE ml_analyses a SET reanalyze = true
              WHERE a.model_set = $1 AND a.origin = 'local' AND NOT a.reanalyze
                AND EXISTS (SELECT 1 FROM pictures p
                             WHERE p.ml_key = a.ml_key AND p.deleted_at IS NULL
                               AND p.ml_status = 'analyzed'
                               AND (p.remote_picture_id IS NOT NULL
                                    OR p.thumbnails_generated_at IS NOT NULL))",
            model_set,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    /// Clear the flag of analyses no row can reach any more (see [`Self::request_reanalysis`]).
    #[tracing::instrument(skip(ex))]
    pub async fn drop_unreachable_reanalysis<'e, E>(ex: E) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "UPDATE ml_analyses a SET reanalyze = false
              WHERE a.reanalyze
                AND NOT EXISTS (SELECT 1 FROM pictures p
                                 WHERE p.ml_key = a.ml_key AND p.deleted_at IS NULL
                                   AND p.ml_status = 'analyzed'
                                   AND (p.remote_picture_id IS NOT NULL
                                        OR p.thumbnails_generated_at IS NOT NULL))",
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    /// Withdraw the re-analysis of `ml_key` (its job died): the stored analysis stays.
    #[tracing::instrument(skip(ex))]
    pub async fn cancel_reanalysis<'e, E>(
        ex: E,
        ml_key: &str,
        model_set: &str,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE ml_analyses SET reanalyze = false
              WHERE ml_key = $1 AND model_set = $2 AND reanalyze",
            ml_key,
            model_set,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Set every row carrying `ml_key` `analyzed` for that key: those not already so, or all of
    /// them (`all`, the analysis was replaced) so their readers re-run.
    #[tracing::instrument(skip(ex))]
    pub async fn mark_analyzed<'e, E>(ex: E, ml_key: &str, all: bool) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            Flip,
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'analyzed', ml_status_key = ml_key,
                          last_pipeline_run_at = CASE WHEN reads_analyses(local_user_id) THEN NULL ELSE last_pipeline_run_at END
                    WHERE ml_key = $1
                      AND ($2 OR ml_status <> 'analyzed' OR ml_status_key IS DISTINCT FROM ml_key)
                   RETURNING local_user_id)
               SELECT local_user_id AS "user_id!", count(*) AS "n!" FROM u GROUP BY 1"#,
            ml_key,
            all,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Set `failed` the `pending` rows carrying `ml_key` that its job was for: still without an
    /// analysis, and analysable (received, or owned with thumbnails). Returns their users.
    #[tracing::instrument(skip(ex))]
    pub async fn mark_failed<'e, E>(ex: E, ml_key: &str, model_set: &str) -> Result<Vec<Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar!(
            "WITH failed AS (
               UPDATE pictures p SET ml_status = 'failed', ml_status_key = p.ml_key
                WHERE p.ml_key = $1 AND p.ml_status = 'pending'
                  AND (p.remote_picture_id IS NOT NULL OR p.thumbnails_generated_at IS NOT NULL)
                  AND NOT EXISTS (SELECT 1 FROM ml_analyses a
                                   WHERE a.ml_key = p.ml_key AND a.model_set = $2)
               RETURNING p.local_user_id
             )
             SELECT DISTINCT local_user_id FROM failed",
            ml_key,
            model_set,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Up to `limit` live `pending` or `failed` rows whose key already has an analysis →
    /// `analyzed`.
    #[tracing::instrument(skip(ex))]
    pub async fn reuse_pending<'e, E>(
        ex: E,
        model_set: &str,
        limit: i64,
    ) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            Flip,
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'analyzed', ml_status_key = ml_key,
                          last_pipeline_run_at = CASE WHEN reads_analyses(local_user_id) THEN NULL ELSE last_pipeline_run_at END
                    WHERE id IN (
                        SELECT p.id FROM pictures p
                         WHERE p.ml_status IN ('pending', 'failed') AND p.deleted_at IS NULL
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
        .map_err(map_sqlx_error)
    }

    /// Up to `limit` live, owned `pending` rows with no thumbnail and no thumbnail job in flight
    /// → `unsupported`.
    #[tracing::instrument(skip(ex))]
    pub async fn mark_unsupported<'e, E>(ex: E, limit: i64) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            Flip,
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'unsupported', ml_status_key = ml_key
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
        .map_err(map_sqlx_error)
    }

    /// Up to `limit` live rows back to `pending`: their status was decided for another key
    /// (orientation or content changed), or they are `unsupported` and gained a thumbnail. They keep
    /// `ml_status_key`, the key pins are remapped from ([`Self::remap_face_refs`]).
    #[tracing::instrument(skip(ex))]
    pub async fn reset_stale<'e, E>(ex: E, limit: i64) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        // The predicate is `idx_pictures_ml_stale`'s. A new key asks its owner afresh.
        sqlx::query_as!(
            Flip,
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'pending', ml_pull_since = NULL, ml_retry_at = NULL,
                          last_pipeline_run_at = CASE WHEN reads_analyses(local_user_id) THEN NULL ELSE last_pipeline_run_at END
                    WHERE id IN (
                        SELECT id FROM pictures
                         WHERE deleted_at IS NULL AND ml_status <> 'pending'
                           AND (ml_status_key IS DISTINCT FROM ml_key
                                OR (ml_status = 'unsupported'
                                    AND thumbnails_generated_at IS NOT NULL))
                         LIMIT $1)
                   RETURNING local_user_id)
               SELECT local_user_id AS "user_id!", count(*) AS "n!" FROM u GROUP BY 1"#,
            limit,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Up to `limit` live `failed` rows back to `pending`, their owner pull asked afresh (admin
    /// retry). `unsupported` needs none: a row that gains a thumbnail is re-pended by the drain.
    #[tracing::instrument(skip(ex))]
    pub async fn retry_failed<'e, E>(ex: E, limit: i64) -> Result<Flipped, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            Flip,
            r#"WITH u AS (
                   UPDATE pictures SET ml_status = 'pending', ml_pull_since = NULL, ml_retry_at = NULL
                    WHERE id IN (
                        SELECT id FROM pictures
                         WHERE deleted_at IS NULL AND ml_status = 'failed'
                         LIMIT $1)
                   RETURNING local_user_id)
               SELECT local_user_id AS "user_id!", count(*) AS "n!" FROM u GROUP BY 1"#,
            limit,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Up to `limit` distinct pending keys with no live job, interleaving users (round-robin by
    /// ingest order). Owned rows need their thumbnails, received ones a local decision of the owner
    /// pull ([`Self::schedule_pull`]); an owned row stands for its key first. Keys flagged for
    /// re-analysis count too, through their analysed rows.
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
                                 FROM (SELECT p.id, p.local_user_id, p.ml_key, p.orientation,
                                              p.ingested_at, p.remote_picture_id
                                         FROM pictures p
                                        WHERE p.ml_status = 'pending' AND p.deleted_at IS NULL
                                          AND CASE WHEN p.remote_picture_id IS NULL
                                                   THEN p.thumbnails_generated_at IS NOT NULL
                                                   ELSE p.ml_pull_since IS NOT NULL AND p.ml_retry_at IS NULL END
                                       UNION ALL
                                       -- Flagged keys, from the flags (none: no picture scan).
                                       SELECT p.id, p.local_user_id, p.ml_key, p.orientation,
                                              p.ingested_at, p.remote_picture_id
                                         FROM ml_analyses a JOIN pictures p ON p.ml_key = a.ml_key
                                        WHERE a.reanalyze AND a.model_set = $1
                                          AND p.ml_status = 'analyzed' AND p.deleted_at IS NULL
                                          AND (p.remote_picture_id IS NOT NULL
                                               OR p.thumbnails_generated_at IS NOT NULL)) p
                                WHERE NOT EXISTS (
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

    /// Up to `limit` live received rows to ask their origin owner for (§14): pending and never
    /// asked or due a retry, or failed and due one; their key has no analysis here.
    #[tracing::instrument(skip(ex))]
    pub async fn pull_candidates<'e, E>(
        ex: E,
        model_set: &str,
        now: NaiveDateTime,
        limit: i64,
    ) -> Result<Vec<MlPullCandidate>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        // The predicate is `idx_pictures_ml_pull`'s.
        sqlx::query_as!(
            MlPullCandidate,
            r#"SELECT p.id AS "picture_id!", u.username AS "username!", p.ml_key AS "ml_key!",
                      p.owner_username AS "owner_username!",
                      p.owner_instance_domain AS "owner_instance!"
                 FROM pictures p JOIN users u ON u.id = p.local_user_id
                WHERE p.remote_picture_id IS NOT NULL AND p.deleted_at IS NULL
                  AND p.ml_status IN ('pending', 'failed')
                  AND (p.ml_retry_at <= $2
                       OR (p.ml_retry_at IS NULL
                           AND (p.ml_pull_since IS NULL OR p.ml_status = 'failed')))
                  AND NOT EXISTS (SELECT 1 FROM ml_analyses a
                                   WHERE a.ml_key = p.ml_key AND a.model_set = $1)
                ORDER BY p.ml_retry_at NULLS FIRST, p.ingested_at
                LIMIT $3"#,
            model_set,
            now,
            limit,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Record an unanswered ask on `ids` at `now`: retry after the time already waited (within
    /// `retry`), or, for pending rows asked `local_after` ago or `local`, analyse locally (no retry).
    #[tracing::instrument(skip(ex, ids), fields(count = ids.len()))]
    pub async fn schedule_pull<'e, E>(
        ex: E,
        ids: &[Uuid],
        now: NaiveDateTime,
        local: bool,
        retry: (TimeDelta, TimeDelta),
        local_after: TimeDelta,
    ) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let secs = |d: TimeDelta| d.num_seconds() as f64;
        let r = sqlx::query!(
            "UPDATE pictures SET ml_pull_since = coalesce(ml_pull_since, $2),
                    ml_retry_at = CASE
                        WHEN ml_status = 'pending'
                             AND ($3 OR coalesce(ml_pull_since, $2) <= $2 - make_interval(secs => $6))
                        THEN NULL
                        ELSE $2 + least(greatest($2 - coalesce(ml_pull_since, $2),
                                                 make_interval(secs => $4)),
                                        make_interval(secs => $5)) END
              WHERE id = ANY($1)",
            ids,
            now,
            local,
            secs(retry.0),
            secs(retry.1),
            secs(local_after),
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    /// Hints on the faces of `picture_ids`' analysis for `ml_key`, in one statement: each
    /// `(bbox, who)` lands on the face it overlaps most (IoU ≥ 0.5, raw frame), the first hint of a
    /// face winning.
    #[tracing::instrument(skip(ex, picture_ids, hints), fields(count = hints.len()))]
    pub async fn insert_hints<'e, E>(
        ex: E,
        picture_ids: &[Uuid],
        ml_key: &str,
        model_set: &str,
        hints: &[([f32; 4], HintWho)],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        if hints.is_empty() {
            return Ok(());
        }
        let coord = |i: usize| hints.iter().map(|(b, _)| b[i]).collect::<Vec<f32>>();
        let (identities, names): (Vec<Option<String>>, Vec<Option<String>>) = hints
            .iter()
            .map(|(_, who)| match who {
                HintWho::Identity(i) => (Some(i.clone()), None),
                HintWho::Name(n) => (None, Some(n.clone())),
            })
            .unzip();
        sqlx::query!(
            "INSERT INTO ml_face_hints (picture_id, face_id, identity, name)
             SELECT DISTINCT ON (p, f.id) p, f.id, h.identity, h.name
               FROM unnest($1::uuid[]) AS p,
                    unnest($4::real[], $5::real[], $6::real[], $7::real[], $8::text[], $9::text[])
                        WITH ORDINALITY AS h(x, y, w, hh, identity, name, n)
               CROSS JOIN LATERAL (
                    SELECT f.id FROM ml_analyses a JOIN ml_faces f ON f.analysis_id = a.id
                     WHERE a.ml_key = $2 AND a.model_set = $3
                       AND bbox_iou(f.bbox, ARRAY[h.x, h.y, h.w, h.hh]) >= 0.5
                     ORDER BY bbox_iou(f.bbox, ARRAY[h.x, h.y, h.w, h.hh]) DESC, f.face_index
                     LIMIT 1) f
              ORDER BY p, f.id, h.n
             ON CONFLICT (picture_id, face_id) DO UPDATE
                SET identity = EXCLUDED.identity, name = EXCLUDED.name",
            picture_ids,
            ml_key,
            model_set,
            &coord(0),
            &coord(1),
            &coord(2),
            &coord(3),
            &identities as &[Option<String>],
            &names as &[Option<String>],
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// The analyses of `ml_keys` under `model_set`, faces in index order.
    #[tracing::instrument(skip(ex, ml_keys), fields(count = ml_keys.len()))]
    pub async fn analyses<'e, E>(
        ex: E,
        ml_keys: &[String],
        model_set: &str,
    ) -> Result<HashMap<String, MlAnalysis>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        type Row = (
            String,
            Vector,
            Option<Vec<f32>>,
            Option<Vec<f32>>,
            Option<f32>,
            Option<bool>,
            Option<Vector>,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT a.ml_key, a.embedding::vector, f.bbox, f.landmarks, f.score, f.eligible,
                    f.embedding::vector
               FROM ml_analyses a LEFT JOIN ml_faces f ON f.analysis_id = a.id
              WHERE a.ml_key = ANY($1) AND a.model_set = $2
              ORDER BY a.ml_key, f.face_index",
        )
        .bind(ml_keys)
        .bind(model_set)
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<String, MlAnalysis> = HashMap::new();
        for (key, embedding, bbox, landmarks, score, eligible, face) in rows {
            let a = out.entry(key).or_insert_with(|| MlAnalysis {
                model_set: model_set.to_string(),
                embedding: embedding.to_vec(),
                faces: Vec::new(),
            });
            if let (Some(bbox), Some(landmarks), Some(score), Some(eligible), Some(face)) =
                (bbox, landmarks, score, eligible, face)
            {
                a.faces.push(MlFace {
                    bbox: bbox.try_into().unwrap_or_default(),
                    landmarks: landmarks.try_into().unwrap_or([0.0; 10]),
                    score,
                    eligible,
                    embedding: face.to_vec(),
                });
            }
        }
        Ok(out)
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

    /// Delete up to `limit` analyses whose key no picture row carries (faces cascade), sparing those a
    /// pending row will remap its pins from.
    #[tracing::instrument(skip(ex))]
    pub async fn delete_orphans<'e, E>(ex: E, limit: i64) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "DELETE FROM ml_analyses WHERE id IN (
                 SELECT a.id FROM ml_analyses a
                  WHERE NOT EXISTS (SELECT 1 FROM pictures p WHERE p.ml_key = a.ml_key)
                    AND NOT EXISTS (SELECT 1 FROM pictures p
                                     WHERE p.ml_status = 'pending' AND p.ml_status_key = a.ml_key)
                  LIMIT $1)",
            limit,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    /// Delete text embeddings unused since `cutoff`, except the prompts of enabled rules and of
    /// live concepts (their cache keys are the trimmed prompts, §13.1).
    #[tracing::instrument(skip(ex))]
    pub async fn delete_unused_text_embeddings<'e, E>(
        ex: E,
        cutoff: chrono::NaiveDateTime,
    ) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query(
            "WITH used AS (
                 SELECT btrim(p #>> '{}') AS text FROM tagging_services s,
                        jsonb_path_query(s.config, 'lax $.**.concept_score.prompt') p
                  WHERE s.enabled AND s.service_type = 'rule'
                 UNION
                 SELECT btrim(t) FROM model_groups g, jsonb_array_elements_text(g.data -> 'prompts') t
                  WHERE g.merged_into IS NULL AND jsonb_typeof(g.data -> 'prompts') = 'array')
             DELETE FROM ml_text_embeddings e
              WHERE e.last_used_at < $1 AND NOT EXISTS (SELECT 1 FROM used u WHERE u.text = e.text)",
        )
        .bind(cutoff)
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    /// The status of each of `picture_ids`.
    #[tracing::instrument(skip(ex, picture_ids), fields(count = picture_ids.len()))]
    pub async fn statuses<'e, E>(
        ex: E,
        picture_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, MlStatus>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            r#"SELECT id, ml_status AS "status: MlStatus" FROM pictures WHERE id = ANY($1)"#,
            picture_ids,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|r| (r.id, r.status)).collect())
    }

    /// Whether `user_id` has a live (untrashed) row waiting for analysis.
    #[tracing::instrument(skip(ex))]
    pub async fn has_pending<'e, E>(ex: E, user_id: Uuid) -> Result<bool, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM pictures
                WHERE ml_status = 'pending' AND deleted_at IS NULL AND local_user_id = $1) AS "e!""#,
            user_id,
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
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
                      (SELECT count(*) FROM ml_analyses WHERE reanalyze) AS "reanalyzing!",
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
    /// Re-analysis (§7.1): copy the pins and flags on the faces of a pending row's previous
    /// analysis (`ml_status_key`) onto the face of its current one with IoU ≥ 0.5 in the raw frame,
    /// for that row's user. `ml_key` limits it to rows carrying that key. Call before the flip.
    #[tracing::instrument(skip(conn))]
    pub async fn remap_face_refs(
        conn: &mut PgConnection,
        model_set: &str,
        ml_key: Option<&str>,
    ) -> Result<(), AppError> {
        // `m`: the best new face for every old face of a remapping row, with its user.
        sqlx::query!(
            r#"WITH m AS (
                   SELECT DISTINCT ON (p.local_user_id, o.id)
                          p.local_user_id AS user_id, o.id AS old_face, n.id AS new_face
                     FROM pictures p
                     JOIN ml_analyses oa ON oa.ml_key = p.ml_status_key AND oa.model_set = $1
                     JOIN ml_faces o ON o.analysis_id = oa.id
                     JOIN ml_analyses na ON na.ml_key = p.ml_key AND na.model_set = $1
                     JOIN ml_faces n ON n.analysis_id = na.id
                    WHERE p.ml_status = 'pending' AND p.ml_status_key IS NOT NULL
                      AND p.ml_status_key <> p.ml_key AND ($2::text IS NULL OR p.ml_key = $2)
                      AND bbox_iou(o.bbox, n.bbox) >= 0.5
                    ORDER BY p.local_user_id, o.id, bbox_iou(o.bbox, n.bbox) DESC, n.id),
               pins AS (
                   INSERT INTO face_pins (model_id, face_id, person_id, state)
                   SELECT fp.model_id, m.new_face, fp.person_id, fp.state FROM m
                     JOIN face_pins fp ON fp.face_id = m.old_face
                     JOIN grouping_models g ON g.id = fp.model_id AND g.user_id = m.user_id
                   ON CONFLICT (model_id, face_id) DO NOTHING)
               INSERT INTO face_flags (user_id, face_id, not_a_person)
               SELECT ff.user_id, m.new_face, ff.not_a_person FROM m
                 JOIN face_flags ff ON ff.face_id = m.old_face AND ff.user_id = m.user_id
               ON CONFLICT (user_id, face_id) DO NOTHING"#,
            model_set,
            ml_key,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// The embeddings of `face_ids`.
    #[tracing::instrument(skip(ex, face_ids), fields(count = face_ids.len()))]
    pub async fn face_embeddings<'e, E>(
        ex: E,
        face_ids: &[Uuid],
    ) -> Result<Vec<(Uuid, Vec<f32>)>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows: Vec<(Uuid, Vector)> = sqlx::query_as(
            "SELECT id, embedding::vector FROM ml_faces WHERE id = ANY($1) ORDER BY id",
        )
        .bind(face_ids)
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|(id, v)| (id, v.to_vec())).collect())
    }

    /// The faces of each picture's analysis under `model_set`.
    #[tracing::instrument(skip(ex, picture_ids), fields(count = picture_ids.len()))]
    pub async fn faces<'e, E>(
        ex: E,
        picture_ids: &[Uuid],
        model_set: &str,
    ) -> Result<HashMap<Uuid, Vec<Face>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        type Row = (
            Uuid,
            Uuid,
            i16,
            Vector,
            f32,
            bool,
            Vec<f32>,
            Option<String>,
            Option<String>,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT p.id, f.id, f.face_index, f.embedding::vector, f.score, f.eligible, f.bbox,
                    h.identity, h.name
               FROM pictures p
               JOIN ml_analyses a ON a.ml_key = p.ml_key AND a.model_set = $2
               JOIN ml_faces f ON f.analysis_id = a.id
               LEFT JOIN ml_face_hints h ON h.picture_id = p.id AND h.face_id = f.id
              WHERE p.id = ANY($1)
              ORDER BY p.id, f.face_index",
        )
        .bind(picture_ids)
        .bind(model_set)
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<Uuid, Vec<Face>> = HashMap::new();
        for (pid, id, index, v, score, eligible, bbox, identity, name) in rows {
            let bbox = <[f32; 4]>::try_from(bbox.as_slice()).unwrap_or_default();
            out.entry(pid).or_default().push(Face {
                id,
                index,
                embedding: v.to_vec(),
                score,
                eligible,
                bbox,
                hint: identity.map(HintWho::Identity).or(name.map(HintWho::Name)),
            });
        }
        Ok(out)
    }

    /// The image embedding of each picture analysed under `model_set` (held by `owner`, if given).
    #[tracing::instrument(skip(ex, picture_ids), fields(count = picture_ids.len()))]
    pub async fn embeddings<'e, E>(
        ex: E,
        picture_ids: &[Uuid],
        model_set: &str,
        owner: Option<Uuid>,
    ) -> Result<HashMap<Uuid, Vec<f32>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows: Vec<(Uuid, Vector)> = sqlx::query_as(
            "SELECT p.id, a.embedding::vector FROM pictures p
               JOIN ml_analyses a ON a.ml_key = p.ml_key AND a.model_set = $2
              WHERE p.id = ANY($1) AND ($3::uuid IS NULL OR p.local_user_id = $3)",
        )
        .bind(picture_ids)
        .bind(model_set)
        .bind(owner)
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|(id, v)| (id, v.to_vec())).collect())
    }

    /// Cached text embeddings of `texts` (§13.1), touching `last_used_at` at most daily.
    #[tracing::instrument(skip(ex, texts), fields(count = texts.len()))]
    pub async fn text_embeddings<'e, E>(
        ex: E,
        model_set: &str,
        texts: &[String],
    ) -> Result<HashMap<String, Vec<f32>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows: Vec<(String, Vector)> = sqlx::query_as(
            "WITH touched AS (
                 UPDATE ml_text_embeddings SET last_used_at = now() AT TIME ZONE 'utc'
                  WHERE model_set = $1 AND text = ANY($2)
                    AND last_used_at < now() AT TIME ZONE 'utc' - interval '1 day')
             SELECT text, embedding::vector FROM ml_text_embeddings
              WHERE model_set = $1 AND text = ANY($2)",
        )
        .bind(model_set)
        .bind(texts)
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|(t, v)| (t, v.to_vec())).collect())
    }

    #[tracing::instrument(skip(ex, items), fields(count = items.len()))]
    pub async fn insert_text_embeddings<'e, E>(
        ex: E,
        model_set: &str,
        items: &[(String, Vec<f32>)],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        if items.is_empty() {
            return Ok(());
        }
        let mut q = QueryBuilder::<Postgres>::new(
            "INSERT INTO ml_text_embeddings (model_set, text, embedding) ",
        );
        q.push_values(items, |mut b, (text, v)| {
            b.push_bind(model_set)
                .push_bind(text)
                .push_bind(HalfVector::from_f32_slice(v));
        });
        q.push(" ON CONFLICT DO NOTHING");
        q.build().execute(ex).await.map_err(map_sqlx_error)?;
        Ok(())
    }
}
