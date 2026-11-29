//! Decision thresholds, versioned with [`crate::MODEL_SET`] (§4.3). The `calibrate` values are
//! provisional until `onnx::tests::calibrate_face_thresholds` runs on a labelled face-pair set (feature 40 §19).

/// YuNet score to keep a detection.
pub const FACE_MIN_SCORE: f32 = 0.60;
/// Score for an eligible face (may be auto-assigned).
pub const FACE_ELIGIBLE_SCORE: f32 = 0.80;
/// Minimum box short side, in analysed-image pixels.
pub const FACE_ELIGIBLE_PX: f32 = 40.0;

/// Cosine to a prototype for automatic placement (provisional).
pub const SIM_AUTO: f32 = 0.45;
/// Looser floor for placing an asserted (manually tagged) person (provisional).
pub const SIM_PLAUSIBLE: f32 = 0.30;
/// Bootstrap: every kept face similar to the others (provisional).
pub const SIM_SAME: f32 = 0.50;
/// Auto-merge an unnamed cluster into a named person (provisional).
pub const SIM_MERGE: f32 = 0.55;
/// "Clearly better than the runner-up".
pub const MARGIN: f32 = 0.05;
/// Zero-shot sigmoid threshold: calibrated in phase 3 (feature 40 §19), precision-leaning.
pub const CONCEPT_DEFAULT_THRESHOLD: f32 = 0.01;
/// Positives from which a concept's learned probe replaces zero-shot (§7.2).
pub const PROBE_MIN_POSITIVES: usize = 3;
/// A probe's probability threshold: its classes are balanced in training (feature 40 §19, phase 4).
pub const PROBE_DEFAULT_THRESHOLD: f32 = 0.5;

/// `bbox` is the detection's `[x, y, w, h]` in upright analysed-image pixels, before `analyse`
/// normalises it to the raw frame (`MlFace::bbox`).
pub fn is_eligible(score: f32, bbox: &[f32; 4]) -> bool {
    score >= FACE_ELIGIBLE_SCORE && bbox[2].min(bbox[3]) >= FACE_ELIGIBLE_PX
}
