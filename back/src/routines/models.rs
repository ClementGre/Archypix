//! The per-model grouping routine (feature 40 §7): serial and debounced per model, woken by
//! recorded analyses, the pipeline handshake, decision writes and settings changes. A user wake
//! fans out to each of the user's models.

use crate::infra::settings::sync_from_db;
use crate::repository::grouping::GroupingRepository;
use crate::routines::{Routine, RoutineHandle};
use crate::services::grouping::refresh::refresh_model;
use crate::services::ml::text::TextEncoder;
use archypix_common::settings::Settings;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use uuid::Uuid;

/// Coalesces a burst of wakes (an upload batch, a pipeline run over many batches).
const DEBOUNCE: Duration = Duration::from_secs(2);
/// A failed refresh (encoder or gazetteer unavailable) retries after a doubling delay.
const RETRY_MIN: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(1800);

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum ModelWake {
    /// Every model (startup, the dashboard trigger).
    #[default]
    All,
    User(Uuid),
    Model(Uuid),
}

/// What a model's next run re-solves: `None` every in-scope picture, else these pictures. Wakes
/// merge here while the routine debounces (its input keeps only the latest trigger).
pub type Pending = Arc<Mutex<HashMap<Uuid, Option<HashSet<Uuid>>>>>;

fn mark(pending: &Pending, model_id: Uuid, pictures: Option<&[Uuid]>) {
    let mut map = pending.lock().expect("model wake lock");
    let slot = map.entry(model_id).or_insert_with(|| Some(HashSet::new()));
    match (pictures, slot.as_mut()) {
        (None, _) => *slot = None,
        (Some(ids), Some(set)) => set.extend(ids),
        (Some(_), None) => {}
    }
}

/// Trigger handle for the model routine.
#[derive(Clone)]
pub struct ModelRoutines {
    handle: RoutineHandle<ModelWake>,
    pending: Pending,
}

impl Default for ModelRoutines {
    /// Attached to no runtime (tests and standalone calls).
    fn default() -> Self {
        Self {
            handle: RoutineHandle::disconnected(),
            pending: Pending::default(),
        }
    }
}

impl ModelRoutines {
    /// `pending` is the routine's ([`ModelRoutine::pending`]).
    pub fn new(handle: RoutineHandle<ModelWake>, pending: Pending) -> Self {
        Self { handle, pending }
    }

    /// Wake every model for a full re-solve (a threshold changed).
    pub fn wake_all(&self) {
        self.handle.trigger_debounced(ModelWake::All);
    }

    /// Wake every model of `user_id` for a full re-solve (debounced).
    pub fn wake_user(&self, user_id: Uuid) {
        self.handle.trigger_debounced(ModelWake::User(user_id));
    }

    /// A full re-solve: groups, prompts, scope or settings changed.
    pub fn wake_model(&self, model_id: Uuid) {
        mark(&self.pending, model_id, None);
        self.handle.trigger_debounced(ModelWake::Model(model_id));
    }

    /// Re-solve no picture, only grow the people (bootstrap, discovery, auto-merge): the ML backlog
    /// drained (§7.1).
    pub fn wake_grow(&self, model_id: Uuid) {
        self.wake_pictures(model_id, &[]);
    }

    /// Re-solve only `pictures` (the pipeline handshake).
    pub fn wake_pictures(&self, model_id: Uuid, pictures: &[Uuid]) {
        mark(&self.pending, model_id, Some(pictures));
        self.handle.trigger_debounced(ModelWake::Model(model_id));
    }
}

pub struct ModelRoutine {
    db: PgPool,
    settings: Arc<Settings>,
    text: Arc<TextEncoder>,
    pipeline: RoutineHandle<Uuid>,
    handle: Arc<OnceLock<RoutineHandle<ModelWake>>>,
    pending: Pending,
    retries: Mutex<HashMap<Uuid, Duration>>,
}

impl ModelRoutine {
    pub fn new(
        db: PgPool,
        settings: Arc<Settings>,
        text: Arc<TextEncoder>,
        pipeline: RoutineHandle<Uuid>,
    ) -> Self {
        Self {
            db,
            settings,
            text,
            pipeline,
            handle: Arc::new(OnceLock::new()),
            pending: Pending::default(),
            retries: Mutex::default(),
        }
    }

    /// Re-wake `id` after its next backoff delay.
    fn retry_later(&self, id: Uuid) {
        let delay = {
            let mut retries = self.retries.lock().expect("model retry lock");
            let d = retries
                .get(&id)
                .map_or(RETRY_MIN, |d| (*d * 2).min(RETRY_MAX));
            retries.insert(id, d);
            d
        };
        let handle = self.me().clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            handle.trigger(ModelWake::Model(id));
        });
    }

    pub fn pending(&self) -> Pending {
        self.pending.clone()
    }

    /// Set to the routine's own handle after `spawn` (the fan-out triggers itself).
    pub fn handle_cell(&self) -> Arc<OnceLock<RoutineHandle<ModelWake>>> {
        self.handle.clone()
    }

    fn me(&self) -> &RoutineHandle<ModelWake> {
        self.handle
            .get()
            .expect("model routine handle not wired after spawn")
    }
}

#[async_trait::async_trait]
impl Routine for ModelRoutine {
    type Input = ModelWake;
    type Key = ModelWake;

    fn name(&self) -> &'static str {
        "grouping_models"
    }

    fn key(input: &ModelWake) -> ModelWake {
        input.clone()
    }

    fn run_on_startup(&self) -> bool {
        true
    }

    fn debounce(&self) -> Duration {
        DEBOUNCE
    }

    async fn run(&self, input: ModelWake) -> anyhow::Result<()> {
        match input {
            ModelWake::All => {
                for user in GroupingRepository::users_with_models(&self.db).await? {
                    self.me().trigger(ModelWake::User(user));
                }
            }
            ModelWake::User(user) => {
                for m in GroupingRepository::list_models(&self.db, user).await? {
                    mark(&self.pending, m.id, None);
                    self.me().trigger(ModelWake::Model(m.id));
                }
            }
            ModelWake::Model(id) => {
                sync_from_db(&self.settings, &self.db).await;
                let scope = self.pending.lock().expect("model wake lock").remove(&id);
                // An empty set re-solves nothing but still grows the people (`wake_grow`).
                let pictures: Option<Vec<Uuid>> = scope.flatten().map(|s| s.into_iter().collect());
                let refreshed = refresh_model(&self.db, &self.text, id, pictures.as_deref()).await;
                if refreshed.is_err() {
                    mark(&self.pending, id, pictures.as_deref());
                    self.retry_later(id);
                } else {
                    self.retries.lock().expect("model retry lock").remove(&id);
                }
                if let Some(r) = refreshed? {
                    tracing::debug!(model_id = %id, seeded = r.seeded, learned = r.learned,
                        rewritten = r.rewritten, flipped = r.flipped, "model refreshed");
                    if r.flipped > 0 {
                        self.pipeline.trigger_debounced(r.user_id);
                    }
                }
            }
        }
        Ok(())
    }
}
