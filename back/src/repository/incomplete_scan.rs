//! State and worklist of the scan for cut originals (feature 45 §3).

use archypix_common::error::{AppError, map_sqlx_error};
use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct ScanState {
    /// `running`, `stopped` or `finished`.
    pub status: String,
    #[serde(skip)]
    pub cursor: Option<Uuid>,
    /// Originals looked at; the next three are part of it.
    pub checked: i64,
    pub incomplete: i64,
    /// Read, but not a JPEG the check can judge.
    pub undecided: i64,
    pub failed: i64,
    pub started_at: NaiveDateTime,
    pub finished_at: Option<NaiveDateTime>,
}

#[derive(Debug, Clone)]
pub struct OriginalToCheck {
    pub id: Uuid,
    pub local_user_id: Uuid,
    pub file_hash: Option<String>,
    pub file_incomplete: Option<bool>,
}

/// One user's live photos, as the gallery counts them.
#[derive(Debug, Clone, Serialize)]
pub struct UserCounts {
    pub user_id: Uuid,
    pub username: String,
    pub incomplete: i64,
    pub unchecked: i64,
}

pub struct IncompleteScanRepository;

impl IncompleteScanRepository {
    pub async fn state(db: &PgPool) -> Result<Option<ScanState>, AppError> {
        sqlx::query_as!(
            ScanState,
            "SELECT status, cursor, checked, incomplete, undecided, failed, started_at, finished_at
             FROM incomplete_scan"
        )
        .fetch_optional(db)
        .await
        .map_err(map_sqlx_error)
    }

    /// Resume a stopped scan, or begin a new one.
    pub async fn start(db: &PgPool) -> Result<(), AppError> {
        let mut tx = db.begin().await.map_err(map_sqlx_error)?;
        sqlx::query!("DELETE FROM incomplete_scan WHERE status = 'finished'")
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
        sqlx::query!(
            "INSERT INTO incomplete_scan (status) VALUES ('running')
             ON CONFLICT (id) DO UPDATE SET status = 'running'"
        )
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx_error)?;
        tx.commit().await.map_err(map_sqlx_error)
    }

    pub async fn stop(db: &PgPool) -> Result<(), AppError> {
        sqlx::query!("UPDATE incomplete_scan SET status = 'stopped' WHERE status = 'running'")
            .execute(db)
            .await
            .map_err(map_sqlx_error)?;
        Ok(())
    }

    pub async fn finish(db: &PgPool) -> Result<(), AppError> {
        sqlx::query!(
            "UPDATE incomplete_scan SET status = 'finished', finished_at = now() AT TIME ZONE 'utc'
             WHERE status = 'running'"
        )
        .execute(db)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Count `id` as looked at; `None` = the read failed. Returns whether to go on.
    pub async fn advance(
        db: &PgPool,
        id: Uuid,
        read: Option<Option<bool>>,
    ) -> Result<bool, AppError> {
        sqlx::query_scalar!(
            r#"UPDATE incomplete_scan
               SET cursor = $1, checked = checked + 1,
                   incomplete = incomplete + $2::int,
                   undecided = undecided + $3::int,
                   failed = failed + $4::int
               RETURNING status = 'running' AS "running!""#,
            id,
            i32::from(read == Some(Some(true))),
            i32::from(read == Some(None)),
            i32::from(read.is_none()),
        )
        .fetch_optional(db)
        .await
        .map(|running| running.unwrap_or(false))
        .map_err(map_sqlx_error)
    }

    /// The next JPEG originals past `after`, by id, that are unchecked or marked incomplete.
    pub async fn to_check(
        db: &PgPool,
        after: Option<Uuid>,
        limit: i64,
    ) -> Result<Vec<OriginalToCheck>, AppError> {
        sqlx::query_as!(
            OriginalToCheck,
            "SELECT id, local_user_id, file_hash, file_incomplete FROM pictures
             WHERE file_incomplete IS NOT FALSE AND remote_picture_id IS NULL AND mime_type = 'image/jpeg'
               AND ($1::uuid IS NULL OR id > $1)
             ORDER BY id LIMIT $2",
            after,
            limit
        )
        .fetch_all(db)
        .await
        .map_err(map_sqlx_error)
    }

    /// Store a verdict on the bytes `file_hash` names, unless others replaced them or changed the
    /// flag from `known`.
    pub async fn record(
        db: &PgPool,
        id: Uuid,
        file_hash: Option<&str>,
        known: Option<bool>,
        verdict: bool,
    ) -> Result<(), AppError> {
        sqlx::query!(
            "UPDATE pictures SET file_incomplete = $4
             WHERE id = $1 AND file_incomplete IS NOT DISTINCT FROM $3 AND file_hash IS NOT DISTINCT FROM $2",
            id,
            file_hash,
            known,
            verdict
        )
        .execute(db)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Users with cut or unchecked photos.
    pub async fn counts(db: &PgPool) -> Result<Vec<UserCounts>, AppError> {
        sqlx::query_as!(
            UserCounts,
            r#"SELECT u.id AS user_id, u.username,
                      COUNT(*) FILTER (WHERE p.file_incomplete) AS "incomplete!",
                      COUNT(*) FILTER (WHERE p.file_incomplete IS NULL) AS "unchecked!"
               FROM pictures p JOIN users u ON u.id = p.local_user_id
               WHERE p.remote_picture_id IS NULL AND p.deleted_at IS NULL
                 AND (p.file_incomplete OR (p.file_incomplete IS NULL AND p.mime_type = 'image/jpeg'))
               GROUP BY u.id, u.username
               ORDER BY u.username"#
        )
        .fetch_all(db)
        .await
        .map_err(map_sqlx_error)
    }
}
