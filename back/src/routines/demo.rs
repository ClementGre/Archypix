//! The `demo_seed` routine (feature 42 §5): rebuild the demo accounts when the backend or the
//! fixture changed, then keep the demo status for `/archypix-resolver/info` up to date.

use crate::infra::settings::keys;
use crate::repository::demo::{DemoRepository, DemoSeedRow};
use crate::routines::Routine;
use crate::services::demo::{self, DemoHandle, DemoStatus, Loaded};
use crate::state::AppState;
use chrono::Utc;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::OnceCell;

const TICK: Duration = Duration::from_secs(10);

pub struct DemoSeedRoutine {
    state: AppState,
    handle: DemoHandle,
    dir: PathBuf,
    fixture: OnceCell<Loaded>,
    /// Until the first run: an interrupted or failed seed is retried once per start.
    fresh: AtomicBool,
}

impl DemoSeedRoutine {
    /// `state.demo` must hold the handle the routine publishes to.
    pub fn new(state: AppState, dir: PathBuf) -> Self {
        let handle = state.demo.clone().expect("demo mode");
        Self {
            state,
            handle,
            dir,
            fixture: OnceCell::new(),
            fresh: AtomicBool::new(true),
        }
    }

    async fn step(&self) -> anyhow::Result<()> {
        let state = &self.state;
        let version = archypix_common::version::build_version(env!("CARGO_PKG_VERSION"));
        let loaded = self
            .fixture
            .get_or_init(|| demo::load_fixture(&self.dir, &version))
            .await;
        let row = DemoRepository::get(&state.db).await?;
        // Only once the row is known: a failed read must not cost the restart its retry.
        let fresh = self.fresh.swap(false, Ordering::SeqCst);
        let known_ids = row.as_ref().map(|r| r.user_ids.clone()).unwrap_or_default();

        let fixture = match loaded {
            Loaded::Invalid { key, problems } => {
                if row.as_ref().is_none_or(|r| r.seed_key != *key || r.phase != "failed") {
                    demo::fail(state, key, known_ids, problems.join("; ")).await?;
                }
                return Ok(());
            }
            Loaded::Ok(f) => f,
        };
        if let Some(main) = fixture.manifest.main_user() {
            let mut info = self.handle.write().unwrap();
            info.username = main.username.clone();
            info.password = main.password.clone().unwrap_or_default();
        }

        let current = row.filter(|r| r.seed_key == fixture.key);
        match current.as_ref().map(|r| r.phase.as_str()) {
            Some("done") => {}
            Some("naming") => {
                let row = current.as_ref().expect("matched");
                let waited = Utc::now().naive_utc() - row.updated_at;
                let timeout = state.settings.get(keys::DEMO_NAMING_TIMEOUT_SECS) as i64;
                let timed_out = waited.num_seconds() >= timeout;
                if let Some(warnings) = demo::name_groups(state, fixture, &row.user_ids, timed_out).await? {
                    DemoRepository::put(
                        &state.db,
                        &DemoSeedRow { phase: "done".into(), warnings, ..row.clone() },
                    )
                    .await?;
                    tracing::info!("demo seed: done");
                }
            }
            Some(_) if !fresh => {}
            _ => demo::seed(state, fixture, known_ids).await?,
        }
        Ok(())
    }

    async fn publish(&self) -> anyhow::Result<()> {
        let row = DemoRepository::get(&self.state.db).await?;
        let status = match &row {
            Some(r) => demo::status_of(&self.state, r).await?,
            None => DemoStatus::Seeding,
        };
        let mut info = self.handle.write().unwrap();
        info.status = status;
        info.error = row.as_ref().and_then(|r| r.error.clone());
        info.warnings = row.map(|r| r.warnings).unwrap_or_default();
        Ok(())
    }
}

#[async_trait::async_trait]
impl Routine for DemoSeedRoutine {
    type Input = ();
    type Key = ();

    fn name(&self) -> &'static str {
        "demo_seed"
    }

    fn key(_input: &()) {}

    fn interval(&self) -> Option<Duration> {
        Some(TICK)
    }

    fn run_on_startup(&self) -> bool {
        true
    }

    async fn run(&self, _input: ()) -> anyhow::Result<()> {
        let result = self.step().await;
        self.publish().await?;
        result
    }
}
