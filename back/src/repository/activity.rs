use archypix_common::error::{AppError, map_sqlx_error};
use serde::Serialize;
use sqlx::{Executor, Postgres};
use uuid::Uuid;

/// A user's background work still waiting, in pictures (thumbnails: jobs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Activity {
    pub tagging: i64,
    pub metadata_writes: i64,
    pub thumbnails: i64,
    pub analysis: i64,
}

pub struct ActivityRepository;

impl ActivityRepository {
    /// Polled by every open client: each count must stay an index range over what waits.
    #[tracing::instrument(skip(ex))]
    pub async fn counts<'e, E>(ex: E, user_id: Uuid) -> Result<Activity, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        // `tagging`: the dirty test of `PipelineRepository::find_dirty_for_user`, as two ranges.
        sqlx::query_as!(
            Activity,
            r#"SELECT (SELECT count(*) FROM pictures
                        WHERE local_user_id = $1 AND last_pipeline_run_at IS NULL)
                    + (SELECT count(*) FROM pictures
                        WHERE local_user_id = $1
                          AND last_pipeline_run_at < (SELECT max(last_invalidated_at) FROM tagging_services
                                                       WHERE owner_id = $1 AND enabled)) AS "tagging!",
                      (SELECT count(*) FROM pictures
                        WHERE local_user_id = $1
                          AND exif_sync_status IN ('pending', 'pending_job_creation')) AS "metadata_writes!",
                      (SELECT count(*) FROM jobs
                        WHERE owner_id = $1 AND job_type = 'gen_thumbnail'
                          AND status IN ('pending', 'processing')) AS "thumbnails!",
                      (SELECT count(*) FROM pictures
                        WHERE local_user_id = $1 AND ml_status = 'pending'
                          AND deleted_at IS NULL) AS "analysis!""#,
            user_id,
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }
}
