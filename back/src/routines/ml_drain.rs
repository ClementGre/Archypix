//! The `ml_drain` [`Routine`] (feature 40 §5.3): a `()`-keyed drain triggered after thumbnail
//! completions, ML job responses and received pictures, with an interval backstop.

use crate::clients::federation::FederationClient;
use crate::infra::redis::Cache;
use crate::infra::settings::keys;
use crate::routines::models::ModelRoutines;
use crate::routines::{Routine, RoutineHandle};
use crate::services::ml;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tracing::debug;
use uuid::Uuid;

/// Coalesces a burst of completions (a batch upload) into one pass.
const DEBOUNCE: Duration = Duration::from_secs(2);

pub struct MlDrainRoutine {
    db: PgPool,
    cache: Arc<dyn Cache>,
    settings: Arc<Settings>,
    federation: FederationClient,
    pipeline: RoutineHandle<Uuid>,
    models: ModelRoutines,
}

impl MlDrainRoutine {
    pub fn new(
        db: PgPool,
        cache: Arc<dyn Cache>,
        settings: Arc<Settings>,
        federation: FederationClient,
        pipeline: RoutineHandle<Uuid>,
        models: ModelRoutines,
    ) -> Self {
        Self {
            db,
            cache,
            settings,
            federation,
            pipeline,
            models,
        }
    }
}

#[async_trait::async_trait]
impl Routine for MlDrainRoutine {
    type Input = ();
    type Key = ();

    fn name(&self) -> &'static str {
        "ml_drain"
    }

    fn key(_input: &()) {}

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(
            self.settings.get(keys::ML_DRAIN_INTERVAL_SECS),
        ))
    }

    fn run_on_startup(&self) -> bool {
        true
    }

    fn debounce(&self) -> Duration {
        DEBOUNCE
    }

    async fn run(&self, _input: ()) -> anyhow::Result<()> {
        let report = ml::drain(
            &self.db,
            self.cache.as_ref(),
            &self.settings,
            &self.federation,
        )
        .await?;
        ml::wake_readers(&self.db, &self.pipeline, &self.models, &report.users).await;
        debug!(
            reused = report.reused,
            unsupported = report.unsupported,
            stale = report.stale,
            pulled = report.pulled.analysed,
            pull_deferred = report.pulled.deferred,
            pull_local = report.pulled.local,
            enqueued = report.enqueued,
            "ml drain pass"
        );
        Ok(())
    }
}
