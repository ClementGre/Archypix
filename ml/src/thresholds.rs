//! Decision thresholds, versioned with [`crate::MODEL_SET`] (§4.3). The tunable ones are read
//! through [`get`]: the constants are their defaults, an instance may override them (§17).

use std::sync::{PoisonError, RwLock};

/// YuNet score to keep a detection.
pub const FACE_MIN_SCORE: f32 = 0.60;
/// Score for an eligible face (may be auto-assigned).
pub const FACE_ELIGIBLE_SCORE: f32 = 0.80;
/// Minimum box short side, in analysed-image pixels.
pub const FACE_ELIGIBLE_PX: f32 = 40.0;

// SIM_*: calibrated on LFW (per-pair false-accept rates in feature 40 §19, follow-up after phase 8).
/// Cosine to a prototype for automatic placement (FAR ≈ 2e-5 per pair).
pub const SIM_AUTO: f32 = 0.40;
/// Looser floor for placing an asserted (manually tagged) person (FAR ≈ 3e-3).
pub const SIM_PLAUSIBLE: f32 = 0.25;
/// Bootstrap: every kept face similar to the others (FAR ≈ 1e-4).
pub const SIM_SAME: f32 = 0.35;
/// Auto-merge an unnamed cluster into a named person (FAR ≈ 1e-6).
pub const SIM_MERGE: f32 = 0.50;
/// "Clearly better than the runner-up".
pub const MARGIN: f32 = 0.05;
/// Zero-shot sigmoid threshold: calibrated in phase 3, lowered on real photos (feature 40 §19).
pub const CONCEPT_DEFAULT_THRESHOLD: f32 = 0.003;
/// Positives from which a concept's learned probe replaces zero-shot (§7.2).
pub const PROBE_MIN_POSITIVES: usize = 3;
/// A probe's probability threshold: its classes are balanced in training (feature 40 §19, phase 4).
pub const PROBE_DEFAULT_THRESHOLD: f32 = 0.5;

/// The thresholds an instance may tune (feature 40 §17); [`Tuned::DEFAULT`] is the constants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tuned {
    pub sim_auto: f32,
    pub sim_plausible: f32,
    pub sim_same: f32,
    pub sim_merge: f32,
    pub concept: f32,
    pub probe: f32,
}

impl Tuned {
    pub const DEFAULT: Self = Self {
        sim_auto: SIM_AUTO,
        sim_plausible: SIM_PLAUSIBLE,
        sim_same: SIM_SAME,
        sim_merge: SIM_MERGE,
        concept: CONCEPT_DEFAULT_THRESHOLD,
        probe: PROBE_DEFAULT_THRESHOLD,
    };

    /// `0 < sim_plausible ≤ sim_auto ≤ sim_merge ≤ 1`, `sim_same` in (0, 1], the concept and probe
    /// thresholds in [0, 1] (NaN fails).
    pub fn validate(&self) -> Result<(), String> {
        let unit = |x: f32| (0.0..=1.0).contains(&x);
        let ok = 0.0 < self.sim_plausible
            && self.sim_plausible <= self.sim_auto
            && self.sim_auto <= self.sim_merge
            && self.sim_merge <= 1.0
            && self.sim_same > 0.0
            && self.sim_same <= 1.0
            && unit(self.concept)
            && unit(self.probe);
        ok.then_some(()).ok_or_else(|| {
            format!(
                "ML thresholds need 0 < sim_plausible ≤ sim_auto ≤ sim_merge ≤ 1, sim_same in (0, 1] \
                 and concept / probe thresholds in [0, 1]: {self:?}"
            )
        })
    }
}

impl Default for Tuned {
    fn default() -> Self {
        Self::DEFAULT
    }
}

static TUNED: RwLock<Tuned> = RwLock::new(Tuned::DEFAULT);

/// The thresholds in force: the instance's overrides, else the constants.
pub fn get() -> Tuned {
    *TUNED.read().unwrap_or_else(PoisonError::into_inner)
}

/// Set by the backend from its settings (startup, admin writes, each routine run). Process-wide:
/// tests must never call it, they run in parallel on the defaults.
pub fn set(t: Tuned) {
    *TUNED.write().unwrap_or_else(PoisonError::into_inner) = t;
}

/// `bbox` is the detection's `[x, y, w, h]` in upright analysed-image pixels, before `analyse`
/// normalises it to the raw frame (`MlFace::bbox`).
pub fn is_eligible(score: f32, bbox: &[f32; 4]) -> bool {
    score >= FACE_ELIGIBLE_SCORE && bbox[2].min(bbox[3]) >= FACE_ELIGIBLE_PX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuned_ranges() {
        assert!(Tuned::DEFAULT.validate().is_ok());
        let bad = |t: Tuned| t.validate().is_err();
        assert!(
            bad(Tuned {
                sim_plausible: 0.5,
                ..Tuned::DEFAULT
            }),
            "plausible above auto"
        );
        assert!(
            bad(Tuned {
                sim_merge: 0.3,
                ..Tuned::DEFAULT
            }),
            "merge below auto"
        );
        assert!(bad(Tuned {
            sim_same: 0.0,
            ..Tuned::DEFAULT
        }));
        assert!(bad(Tuned {
            probe: 1.5,
            ..Tuned::DEFAULT
        }));
        assert!(bad(Tuned {
            concept: f32::NAN,
            ..Tuned::DEFAULT
        }));
    }
}
