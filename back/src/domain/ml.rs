//! ML analysis state (feature 40 §5).

use archypix_common::transfer::MlAnalysis;
use archypix_ml::{FACE_EMBEDDING_DIM, IMAGE_EMBEDDING_DIM, MODEL_SET};
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};

/// `pictures.ml_status`: analysed iff an `ml_analyses` row exists for `(ml_key, MODEL_SET)` (§5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "ml_status", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum MlStatus {
    Pending,
    Analyzed,
    Unsupported,
    Failed,
}

/// Picture counts per [`MlStatus`] (trashed rows excluded).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MlStatusCounts {
    pub pending: i64,
    pub analyzed: i64,
    pub unsupported: i64,
    pub failed: i64,
}

impl MlStatusCounts {
    pub fn from_rows(rows: impl IntoIterator<Item = (MlStatus, i64)>) -> Self {
        let mut c = Self::default();
        for (status, n) in rows {
            *match status {
                MlStatus::Pending => &mut c.pending,
                MlStatus::Analyzed => &mut c.analyzed,
                MlStatus::Unsupported => &mut c.unsupported,
                MlStatus::Failed => &mut c.failed,
            } += n;
        }
        c
    }
}

/// Owner pull (§14): items per `PicturesMlAnalyses` request.
pub const PULL_BATCH: usize = 100;
/// Owner pull: a retry waits as long as the row has waited, within these bounds.
pub const PULL_RETRY: (TimeDelta, TimeDelta) = (TimeDelta::minutes(5), TimeDelta::hours(6));
/// Owner pull: a pending row unanswered this long is analysed locally.
pub const PULL_LOCAL_AFTER: TimeDelta = TimeDelta::hours(24);
/// Faces a remote analysis may carry; a picture with more is analysed locally.
pub const MAX_REMOTE_FACES: usize = 256;
/// Tolerance on a remote vector's norm (halfvec storage on the owner's side).
const UNIT_NORM_EPS: f32 = 1e-2;
/// Tolerance on a remote box's far edges (`x + w`, `y + h`), in normalised units.
const BOX_EPS: f32 = 1e-3;

/// [`validate`] for an analysis from another instance (§14): at most [`MAX_REMOTE_FACES`], unit
/// vectors, and the worker's geometry (boxes and landmarks in [0, 1], scores in [0, 1]).
pub fn validate_remote(a: &MlAnalysis) -> Result<(), String> {
    validate(a)?;
    if a.faces.len() > MAX_REMOTE_FACES {
        return Err(format!("{} faces", a.faces.len()));
    }
    let unit = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>().sqrt() - 1.0).abs() <= UNIT_NORM_EPS;
    if !unit(&a.embedding) || !a.faces.iter().all(|f| unit(&f.embedding)) {
        return Err("vector not unit norm".into());
    }
    let in_unit = |v: f32| (0.0..=1.0).contains(&v);
    let geometry = a.faces.iter().all(|f| {
        valid_box(&f.bbox) && in_unit(f.score) && f.landmarks.iter().all(|v| in_unit(*v))
    });
    if !geometry {
        return Err("face geometry out of range".into());
    }
    Ok(())
}

/// A normalised `[x, y, w, h]` inside the frame, with a positive area.
pub fn valid_box(b: &[f32; 4]) -> bool {
    let [x, y, w, h] = *b;
    b.iter().all(|v| v.is_finite())
        && x >= 0.0
        && y >= 0.0
        && w > 0.0
        && h > 0.0
        && x + w <= 1.0 + BOX_EPS
        && y + h <= 1.0 + BOX_EPS
}

/// The idempotency key of the `ml_analyze` job for `ml_key` (§5.3).
pub fn job_key(ml_key: &str) -> String {
    format!("ml:{ml_key}:{MODEL_SET}")
}

/// Reject an analysis from another model set, with wrong dimensions or non-finite values (§5.2).
pub fn validate(a: &MlAnalysis) -> Result<(), String> {
    if a.model_set != MODEL_SET {
        return Err(format!("model set {} is not {MODEL_SET}", a.model_set));
    }
    if a.embedding.len() != IMAGE_EMBEDDING_DIM {
        return Err(format!(
            "image embedding has {} dimensions",
            a.embedding.len()
        ));
    }
    if a.faces.len() > i16::MAX as usize {
        return Err(format!("{} faces", a.faces.len()));
    }
    if let Some(f) = a
        .faces
        .iter()
        .find(|f| f.embedding.len() != FACE_EMBEDDING_DIM)
    {
        return Err(format!(
            "face embedding has {} dimensions",
            f.embedding.len()
        ));
    }
    let finite = a.embedding.iter().all(|v| v.is_finite())
        && a.faces.iter().all(|f| {
            f.score.is_finite()
                && f.bbox
                    .iter()
                    .chain(&f.landmarks)
                    .chain(&f.embedding)
                    .all(|v| v.is_finite())
        });
    if !finite {
        return Err("non-finite value".into());
    }
    Ok(())
}

/// Faces of a replaced analysis matched one-to-one to the new ones (§5.3): greedy by IoU, best
/// first, from `REMATCH_MIN_IOU`. Returns `(old, new)` pairs.
pub fn match_faces<T: Copy>(old: &[(T, [f32; 4])], new: &[(T, [f32; 4])]) -> Vec<(T, T)> {
    let mut pairs: Vec<(f32, usize, usize)> = old
        .iter()
        .enumerate()
        .flat_map(|(i, (_, a))| {
            new.iter()
                .enumerate()
                .map(move |(j, (_, b))| (archypix_ml::bbox_iou(a, b), i, j))
        })
        .filter(|(iou, ..)| *iou >= REMATCH_MIN_IOU)
        .collect();
    pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (mut used_old, mut used_new) = (vec![false; old.len()], vec![false; new.len()]);
    let mut out = Vec::new();
    for (_, i, j) in pairs {
        if !used_old[i] && !used_new[j] {
            used_old[i] = true;
            used_new[j] = true;
            out.push((old[i].0, new[j].0));
        }
    }
    out
}

/// IoU from which a re-analysed face is the same face (raw frame, as for pins, §7.1).
pub const REMATCH_MIN_IOU: f32 = 0.5;

#[cfg(test)]
mod tests {
    use super::*;
    use archypix_common::transfer::MlFace;

    #[test]
    fn faces_match_one_to_one_best_first() {
        let old = [(1, [0.0, 0.0, 0.2, 0.2]), (2, [0.02, 0.0, 0.2, 0.2]), (3, [0.8, 0.8, 0.1, 0.1])];
        let new = [(10, [0.021, 0.0, 0.2, 0.2]), (11, [0.5, 0.5, 0.1, 0.1])];
        // 2 is the closer to 10, so 1 finds nothing left; 3 has no match.
        assert_eq!(match_faces(&old, &new), [(2, 10)]);
    }

    fn analysis() -> MlAnalysis {
        MlAnalysis {
            model_set: MODEL_SET.into(),
            embedding: vec![0.0; IMAGE_EMBEDDING_DIM],
            faces: vec![MlFace {
                bbox: [0.1, 0.1, 0.2, 0.2],
                landmarks: [0.5; 10],
                score: 0.9,
                eligible: true,
                embedding: vec![0.0; FACE_EMBEDDING_DIM],
            }],
        }
    }

    #[test]
    fn validate_checks_set_dimensions_and_finiteness() {
        assert!(validate(&analysis()).is_ok());
        let mut a = analysis();
        a.model_set = "1999.1".into();
        assert!(validate(&a).is_err());
        let mut a = analysis();
        a.embedding.pop();
        assert!(validate(&a).is_err());
        let mut a = analysis();
        a.faces[0].embedding.push(0.0);
        assert!(validate(&a).is_err());
        let mut a = analysis();
        a.faces[0].landmarks[3] = f32::NAN;
        assert!(validate(&a).is_err());
        let mut a = analysis();
        a.embedding[7] = f32::INFINITY;
        assert!(validate(&a).is_err());
    }

    #[test]
    fn remote_analyses_need_unit_vectors() {
        let mut a = analysis();
        assert!(validate_remote(&a).is_err(), "zero vectors");
        a.embedding[0] = 1.0;
        a.faces[0].embedding[3] = 0.999;
        assert!(validate_remote(&a).is_ok());
        a.faces[0].embedding[3] = 2.0;
        assert!(validate_remote(&a).is_err());
    }

    #[test]
    fn remote_analyses_need_worker_geometry() {
        let mut ok = analysis();
        ok.embedding[0] = 1.0;
        ok.faces[0].embedding[0] = 1.0;
        assert!(validate_remote(&ok).is_ok());
        let bad: [fn(&mut MlAnalysis); 6] = [
            |a| a.faces[0].bbox = [0.9, 0.1, 0.2, 0.2],
            |a| a.faces[0].bbox = [-0.1, 0.1, 0.2, 0.2],
            |a| a.faces[0].bbox[2] = 0.0,
            |a| a.faces[0].landmarks[4] = 1.5,
            |a| a.faces[0].score = 2.0,
            |a| {
                let f = a.faces[0].clone();
                a.faces = vec![f; MAX_REMOTE_FACES + 1];
            },
        ];
        for (i, spoil) in bad.iter().enumerate() {
            let mut a = ok.clone();
            spoil(&mut a);
            assert!(validate_remote(&a).is_err(), "case {i}");
        }
    }

    #[test]
    fn counts_fold_rows() {
        let c = MlStatusCounts::from_rows([(MlStatus::Pending, 3), (MlStatus::Failed, 1)]);
        assert_eq!((c.pending, c.analyzed, c.failed), (3, 0, 1));
    }
}
