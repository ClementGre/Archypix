//! Archypix ML: the canonical model set, preprocessing and the per-picture analysis (feature 40 §4).

pub mod preprocess;
pub mod registry;
pub mod stub;
pub mod thresholds;

#[cfg(feature = "onnx")]
pub mod onnx;

pub use archypix_common::transfer::{MlAnalysis, MlFace};
pub use image::RgbImage;

/// Protocol constant: federated analyses are comparable only within one model set (§4.1).
pub const MODEL_SET: &str = "2026.1";

pub const IMAGE_EMBEDDING_DIM: usize = 768;
pub const FACE_EMBEDDING_DIM: usize = 512;

/// SigLIP 2's `exp(logit_scale)` and `logit_bias`, absent from the tower exports: read from
/// `google/siglip2-base-patch16-256@3f9f96cb` `model.safetensors` (scale 4.7265129 before `exp`).
pub const SIGLIP_LOGIT_SCALE: f32 = 112.901_18;
pub const SIGLIP_LOGIT_BIAS: f32 = -16.771_803;

/// SigLIP's pairwise probability for unit image and text embeddings with cosine `dot` (§7.2).
pub fn zero_shot(dot: f32) -> f32 {
    1.0 / (1.0 + (-(SIGLIP_LOGIT_SCALE * dot + SIGLIP_LOGIT_BIAS)).exp())
}

/// Intersection over union of two `[x, y, w, h]` boxes (the SQL `bbox_iou`).
pub fn bbox_iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let ix = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let iy = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    let inter = ix.max(0.0) * iy.max(0.0);
    let union = a[2] * a[3] + b[2] * b[3] - inter;
    if union > 0.0 { inter / union } else { 0.0 }
}

#[derive(Debug, thiserror::Error)]
pub enum MlError {
    /// The input bytes are not a decodable image — a verdict about the file.
    #[error("decode error: {0}")]
    Decode(String),
    /// A model failed to load or run — an environment fault.
    #[error("model error: {0}")]
    Model(String),
    #[error("download error: {0}")]
    Download(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, MlError>;

/// One face found by a [`FaceDetector`], in pixels of the image it was given.
#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    /// `[x, y, w, h]`.
    pub bbox: [f32; 4],
    /// Right eye, left eye, nose tip, right and left mouth corners (YuNet / ArcFace order).
    pub landmarks: [[f32; 2]; 5],
    pub score: f32,
}

pub trait ImageEmbedder: Send + Sync {
    fn embed(&self, rgb: &RgbImage) -> Result<Vec<f32>>;
}

pub trait FaceDetector: Send + Sync {
    fn detect(&self, rgb: &RgbImage) -> Result<Vec<Detection>>;
}

pub trait FaceEmbedder: Send + Sync {
    fn embed(&self, aligned_112: &RgbImage) -> Result<Vec<f32>>;
}

pub trait TextEmbedder: Send + Sync {
    fn embed(&self, text: &str) -> Result<Vec<f32>>;
}

/// The vision engines `analyse` needs (the worker's set; the backend only holds a text encoder).
pub struct Engines {
    pub image: Box<dyn ImageEmbedder>,
    pub detector: Box<dyn FaceDetector>,
    pub face: Box<dyn FaceEmbedder>,
}

/// Analyse one raw-pixel image stored with EXIF `orientation`: faces are detected upright, then
/// mapped back to the raw frame, normalised to [0, 1] (§4.4). `faces = false` skips detection (§17).
pub fn analyse(
    engines: &Engines,
    image: &RgbImage,
    orientation: u8,
    faces: bool,
) -> Result<MlAnalysis> {
    let upright = preprocess::orient(image.clone(), orientation);
    let (w, h) = (upright.width() as f32, upright.height() as f32);
    let embedding = engines.image.embed(&upright)?;

    let detections = if faces { engines.detector.detect(&upright)? } else { Vec::new() };
    let mut faces = Vec::new();
    for d in detections {
        if d.score < thresholds::FACE_MIN_SCORE {
            continue;
        }
        let aligned = preprocess::align_face(&upright, &d.landmarks);
        let embedding = engines.face.embed(&aligned)?;
        // Edge faces can extend past the image: clamp to it.
        let n = |v: f32, side: f32| (v / side).clamp(0.0, 1.0);
        let (x0, y0) = (n(d.bbox[0], w), n(d.bbox[1], h));
        let (x1, y1) = (n(d.bbox[0] + d.bbox[2], w), n(d.bbox[1] + d.bbox[3], h));
        let bbox = [x0, y0, x1 - x0, y1 - y0];
        let mut landmarks = [0f32; 10];
        for (i, [x, y]) in d.landmarks.iter().enumerate() {
            let [rx, ry] = preprocess::point_to_raw([n(*x, w), n(*y, h)], orientation);
            landmarks[2 * i] = rx;
            landmarks[2 * i + 1] = ry;
        }
        faces.push(MlFace {
            bbox: preprocess::box_to_raw(bbox, orientation),
            landmarks,
            score: d.score,
            eligible: thresholds::is_eligible(d.score, &d.bbox),
            embedding,
        });
    }
    Ok(MlAnalysis {
        model_set: MODEL_SET.to_string(),
        embedding,
        faces,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stub;

    fn face(x: f32, y: f32, s: f32, score: f32) -> Detection {
        Detection {
            bbox: [x, y, s, s],
            landmarks: [
                [x + 0.3 * s, y + 0.4 * s],
                [x + 0.7 * s, y + 0.4 * s],
                [x + 0.5 * s, y + 0.6 * s],
                [x + 0.35 * s, y + 0.8 * s],
                [x + 0.65 * s, y + 0.8 * s],
            ],
            score,
        }
    }

    #[test]
    fn analyse_with_stubs_is_deterministic_and_unit_norm() {
        let img = RgbImage::from_fn(200, 100, |x, y| image::Rgb([x as u8, y as u8, 7]));
        let engines = stub::engines(vec![face(20.0, 10.0, 60.0, 0.9)]);
        let a = analyse(&engines, &img, 1, true).unwrap();
        let b = analyse(&engines, &img, 1, true).unwrap();
        assert_eq!(a, b);
        let faceless = analyse(&engines, &img, 1, false).unwrap();
        assert!(faceless.faces.is_empty());
        assert_eq!(faceless.embedding, a.embedding);
        assert_eq!(a.model_set, MODEL_SET);
        assert_eq!(a.embedding.len(), IMAGE_EMBEDDING_DIM);
        assert_eq!(a.faces.len(), 1);
        assert_eq!(a.faces[0].embedding.len(), FACE_EMBEDDING_DIM);
        for v in [&a.embedding, &a.faces[0].embedding] {
            let n: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            assert!((n - 1.0).abs() < 1e-4);
        }
        for (got, want) in a.faces[0].bbox.iter().zip([0.1, 0.1, 0.3, 0.6]) {
            assert!((got - want).abs() < 1e-6, "{:?}", a.faces[0].bbox);
        }
    }

    #[test]
    fn eligibility_and_min_score() {
        let img = RgbImage::new(400, 400);
        let engines = stub::engines(vec![
            face(0.0, 0.0, 100.0, 0.95),     // eligible
            face(150.0, 0.0, 100.0, 0.70),   // kept, score too low to be eligible
            face(0.0, 150.0, 20.0, 0.95),    // kept, too small to be eligible
            face(150.0, 150.0, 100.0, 0.50), // below FACE_MIN_SCORE: dropped
        ]);
        let a = analyse(&engines, &img, 1, true).unwrap();
        let eligible: Vec<bool> = a.faces.iter().map(|f| f.eligible).collect();
        assert_eq!(eligible, [true, false, false]);
    }

    #[test]
    fn edge_faces_are_clamped_to_the_image() {
        let img = RgbImage::new(100, 100);
        let engines = stub::engines(vec![face(-20.0, 80.0, 40.0, 0.9)]);
        let f = &analyse(&engines, &img, 1, true).unwrap().faces[0];
        for (got, want) in f.bbox.iter().zip([0.0, 0.8, 0.2, 0.2]) {
            assert!((got - want).abs() < 1e-6, "{:?}", f.bbox);
        }
        assert!(f.landmarks.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn faces_are_reported_in_the_raw_frame() {
        // Stored rotated (orientation 6): the 100×200 upright image is 200×100 raw.
        let raw = RgbImage::new(200, 100);
        let engines = stub::engines(vec![face(10.0, 20.0, 50.0, 0.9)]);
        let a = analyse(&engines, &raw, 6, true).unwrap();
        let [x, y, w, h] = a.faces[0].bbox;
        // upright [0.1, 0.1, 0.5, 0.25] → raw: x = y_u, y = 1 - (x_u + w_u)
        for (got, want) in [x, y, w, h].into_iter().zip([0.1, 0.4, 0.25, 0.5]) {
            assert!((got - want).abs() < 1e-6, "{:?}", a.faces[0].bbox);
        }
    }
}
