//! Scan of the originals unchecked for a cut, or marked cut (feature 45 §3). An admin starts it; its state
//! is a database row, so the sweep at start-up resumes a scan that a restart interrupted.

use crate::infra::s3::Storage;
use crate::infra::settings::keys;
use crate::repository::incomplete_scan::IncompleteScanRepository;
use crate::routines::Routine;
use crate::services::incomplete;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{info, warn};

const BATCH: i64 = 100;

pub struct IncompleteScanRoutine {
    db: PgPool,
    storage: Arc<dyn Storage>,
    settings: Arc<Settings>,
    shutdown: watch::Receiver<bool>,
}

impl IncompleteScanRoutine {
    pub fn new(
        db: PgPool,
        storage: Arc<dyn Storage>,
        settings: Arc<Settings>,
        shutdown: watch::Receiver<bool>,
    ) -> Self {
        Self { db, storage, settings, shutdown }
    }
}

#[async_trait::async_trait]
impl Routine for IncompleteScanRoutine {
    type Input = ();
    type Key = ();

    fn name(&self) -> &'static str {
        "incomplete_scan"
    }

    fn key(_: &()) {}

    /// Also picks up a scan that an error ended.
    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(3600))
    }

    fn run_on_startup(&self) -> bool {
        true
    }

    async fn run(&self, _: ()) -> anyhow::Result<()> {
        let state = IncompleteScanRepository::state(&self.db).await?;
        let Some(state) = state.filter(|s| s.status == "running") else {
            return Ok(());
        };
        let mut cursor = state.cursor;
        loop {
            let batch = IncompleteScanRepository::to_check(&self.db, cursor, BATCH).await?;
            if batch.is_empty() {
                IncompleteScanRepository::finish(&self.db).await?;
                info!("scan for incomplete originals finished");
                return Ok(());
            }
            for picture in batch {
                if *self.shutdown.borrow() {
                    return Ok(());
                }
                let read = incomplete::check_original(
                    &self.db,
                    self.storage.as_ref(),
                    &self.settings,
                    picture.local_user_id,
                    picture.id,
                    picture.file_hash.as_deref(),
                    picture.file_incomplete,
                )
                .await
                .inspect_err(|e| warn!(picture_id = %picture.id, error = %e, "original not checked"))
                .ok();
                if !IncompleteScanRepository::advance(&self.db, picture.id, read).await? {
                    return Ok(());
                }
                cursor = Some(picture.id);
                let pause = self.settings.get(keys::INCOMPLETE_SCAN_PAUSE_MS);
                tokio::time::sleep(Duration::from_millis(pause)).await;
            }
        }
    }
}
