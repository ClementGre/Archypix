//! Wake hook for the per-model grouping routines (feature 40 §3). No models exist yet: phase 3
//! registers them here.

use uuid::Uuid;

#[derive(Clone, Default)]
pub struct ModelRoutines;

impl ModelRoutines {
    /// Wake the model routines of `user_id` (debounced) after its analyses or decisions changed.
    pub fn wake_user(&self, _user_id: Uuid) {}
}
