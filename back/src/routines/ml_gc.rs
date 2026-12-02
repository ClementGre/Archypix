//! The daily `ml_gc` sweep (feature 40 §5.4): deletes analyses no picture row carries and unused
//! text embeddings (§13.1).

use crate::infra::settings::keys;
use crate::routines::Routine;
use crate::services::ml;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tracing::info;

const BATCH: i64 = 1000;

pub struct MlGcRoutine {
    db: PgPool,
    settings: Arc<Settings>,
}

impl MlGcRoutine {
    pub fn new(db: PgPool, settings: Arc<Settings>) -> Self {
        Self { db, settings }
    }
}

#[async_trait::async_trait]
impl Routine for MlGcRoutine {
    type Input = ();
    type Key = ();

    fn name(&self) -> &'static str {
        "ml_gc"
    }

    fn key(_input: &()) {}

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(
            self.settings.get(keys::ML_GC_INTERVAL_SECS),
        ))
    }

    async fn run(&self, _input: ()) -> anyhow::Result<()> {
        let ttl = self.settings.get(keys::ML_TEXT_CACHE_TTL_DAYS);
        let (deleted, texts) = ml::collect_garbage(&self.db, BATCH, ttl).await?;
        if deleted > 0 || texts > 0 {
            info!(
                deleted,
                texts, "ml gc: deleted orphan analyses and unused text embeddings"
            );
        }
        Ok(())
    }
}
