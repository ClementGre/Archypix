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
/// mapped back to the raw frame, normalised to [0, 1] (§4.4).
pub fn analyse(engines: &Engines, image: &RgbImage, orientation: u8) -> Result<MlAnalysis> {
    let upright = preprocess::orient(image.clone(), orientation);
    let (w, h) = (upright.width() as f32, upright.height() as f32);
    let embedding = engines.image.embed(&upright)?;

    let mut faces = Vec::new();
    for d in engines.detector.detect(&upright)? {
        if d.score < thresholds::FACE_MIN_SCORE {
            continue;
        }
        let aligned = preprocess::align_face(&upright, &d.landmarks);
        let embedding = engines.face.embed(&aligned)?;
        let bbox = [d.bbox[0] / w, d.bbox[1] / h, d.bbox[2] / w, d.bbox[3] / h];
        let mut landmarks = [0f32; 10];
        for (i, [x, y]) in d.landmarks.iter().enumerate() {
            let [rx, ry] = preprocess::point_to_raw([x / w, y / h], orientation);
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
        let a = analyse(&engines, &img, 1).unwrap();
        let b = analyse(&engines, &img, 1).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.model_set, MODEL_SET);
        assert_eq!(a.embedding.len(), IMAGE_EMBEDDING_DIM);
        assert_eq!(a.faces.len(), 1);
        assert_eq!(a.faces[0].embedding.len(), FACE_EMBEDDING_DIM);
        for v in [&a.embedding, &a.faces[0].embedding] {
            let n: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            assert!((n - 1.0).abs() < 1e-4);
        }
        assert_eq!(a.faces[0].bbox, [0.1, 0.1, 0.3, 0.6]);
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
        let a = analyse(&engines, &img, 1).unwrap();
        let eligible: Vec<bool> = a.faces.iter().map(|f| f.eligible).collect();
        assert_eq!(eligible, [true, false, false]);
    }

    #[test]
    fn faces_are_reported_in_the_raw_frame() {
        // Stored rotated (orientation 6): the 100×200 upright image is 200×100 raw.
        let raw = RgbImage::new(200, 100);
        let engines = stub::engines(vec![face(10.0, 20.0, 50.0, 0.9)]);
        let a = analyse(&engines, &raw, 6).unwrap();
        let [x, y, w, h] = a.faces[0].bbox;
        // upright [0.1, 0.1, 0.5, 0.25] → raw: x = y_u, y = 1 - (x_u + w_u)
        for (got, want) in [x, y, w, h].into_iter().zip([0.1, 0.4, 0.25, 0.5]) {
            assert!((got - want).abs() < 1e-6, "{:?}", a.faces[0].bbox);
        }
    }
}
