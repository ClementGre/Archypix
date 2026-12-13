//! The single `demo_seed` row (feature 42 §5).

use archypix_common::error::{AppError, map_sqlx_error};
use chrono::NaiveDateTime;
use sqlx::{Executor, Postgres};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct DemoSeedRow {
    pub seed_key: String,
    pub phase: String,
    pub user_ids: Vec<Uuid>,
    pub error: Option<String>,
    pub warnings: Vec<String>,
    pub updated_at: NaiveDateTime,
}

pub struct DemoRepository;

impl DemoRepository {
    pub async fn get<'e, E>(ex: E) -> Result<Option<DemoSeedRow>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            DemoSeedRow,
            "SELECT seed_key, phase, user_ids, error, warnings, updated_at FROM demo_seed"
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Write the whole row (insert or replace).
    pub async fn put<'e, E>(ex: E, row: &DemoSeedRow) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "INSERT INTO demo_seed (id, seed_key, phase, user_ids, error, warnings, updated_at)
             VALUES (true, $1, $2, $3, $4, $5, now() AT TIME ZONE 'utc')
             ON CONFLICT (id) DO UPDATE SET seed_key = $1, phase = $2, user_ids = $3, error = $4,
                                            warnings = $5, updated_at = now() AT TIME ZONE 'utc'",
            row.seed_key,
            row.phase,
            &row.user_ids,
            row.error,
            &row.warnings,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }
}
