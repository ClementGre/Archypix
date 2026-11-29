//! The per-model grouping routine (feature 40 §7): serial and debounced per model, woken by
//! recorded analyses, the pipeline handshake, decision writes and settings changes. A user wake
//! fans out to each of the user's models.

use crate::repository::grouping::GroupingRepository;
use crate::routines::{Routine, RoutineHandle};
use crate::services::grouping::refresh::refresh_model;
use crate::services::ml::text::TextEncoder;
use sqlx::PgPool;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use uuid::Uuid;

/// Coalesces a burst of wakes (an upload batch, a pipeline run over many batches).
const DEBOUNCE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum ModelWake {
    /// Every model (startup, the dashboard trigger).
    #[default]
    All,
    User(Uuid),
    Model(Uuid),
}

/// Trigger handle for the model routine.
#[derive(Clone)]
pub struct ModelRoutines {
    handle: RoutineHandle<ModelWake>,
}

impl Default for ModelRoutines {
    /// Attached to no runtime (tests and standalone calls).
    fn default() -> Self {
        Self {
            handle: RoutineHandle::disconnected(),
        }
    }
}

impl ModelRoutines {
    pub fn new(handle: RoutineHandle<ModelWake>) -> Self {
        Self { handle }
    }

    /// Wake every model of `user_id` (debounced) after its analyses or decisions changed.
    pub fn wake_user(&self, user_id: Uuid) {
        self.handle.trigger_debounced(ModelWake::User(user_id));
    }

    pub fn wake_model(&self, model_id: Uuid) {
        self.handle.trigger_debounced(ModelWake::Model(model_id));
    }
}

pub struct ModelRoutine {
    db: PgPool,
    text: Arc<TextEncoder>,
    pipeline: RoutineHandle<Uuid>,
    handle: Arc<OnceLock<RoutineHandle<ModelWake>>>,
}

impl ModelRoutine {
    pub fn new(db: PgPool, text: Arc<TextEncoder>, pipeline: RoutineHandle<Uuid>) -> Self {
        Self {
            db,
            text,
            pipeline,
            handle: Arc::new(OnceLock::new()),
        }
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
                    self.me().trigger(ModelWake::Model(m.id));
                }
            }
            ModelWake::Model(id) => {
                if let Some(r) = refresh_model(&self.db, &self.text, id).await? {
                    tracing::debug!(model_id = %id, seeded = r.seeded, rewritten = r.rewritten,
                        flipped = r.flipped, "model refreshed");
                    if r.flipped > 0 {
                        self.pipeline.trigger_debounced(r.user_id);
                    }
                }
            }
        }
        Ok(())
    }
}
