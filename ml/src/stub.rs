//! Deterministic, model-free engines for tests: vectors are derived from a hash of the input.

use crate::{
    Detection, Engines, FACE_EMBEDDING_DIM, FaceDetector, FaceEmbedder, IMAGE_EMBEDDING_DIM,
    ImageEmbedder, Result, RgbImage, TextEmbedder, preprocess,
};
use sha2::{Digest, Sha256};

/// A unit vector of `dim` floats seeded by `sha256(bytes)` (xorshift64*).
pub fn hashed_unit_vector(bytes: &[u8], dim: usize) -> Vec<f32> {
    let digest = Sha256::digest(bytes);
    let mut s = u64::from_le_bytes(digest[..8].try_into().expect("8 bytes")) | 1;
    let v = (0..dim)
        .map(|_| {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 23) as f32 - 1.0
        })
        .collect();
    preprocess::l2_normalize(v)
}

pub struct StubImageEmbedder;
impl ImageEmbedder for StubImageEmbedder {
    fn embed(&self, rgb: &RgbImage) -> Result<Vec<f32>> {
        Ok(hashed_unit_vector(rgb.as_raw(), IMAGE_EMBEDDING_DIM))
    }
}

/// Returns its fixed detections whatever the image.
pub struct StubFaceDetector(pub Vec<Detection>);
impl FaceDetector for StubFaceDetector {
    fn detect(&self, _: &RgbImage) -> Result<Vec<Detection>> {
        Ok(self.0.clone())
    }
}

pub struct StubFaceEmbedder;
impl FaceEmbedder for StubFaceEmbedder {
    fn embed(&self, aligned_112: &RgbImage) -> Result<Vec<f32>> {
        Ok(hashed_unit_vector(aligned_112.as_raw(), FACE_EMBEDDING_DIM))
    }
}

pub struct StubTextEmbedder;
impl TextEmbedder for StubTextEmbedder {
    fn embed(&self, text: &str) -> Result<Vec<f32>> {
        Ok(hashed_unit_vector(text.as_bytes(), IMAGE_EMBEDDING_DIM))
    }
}

pub fn engines(detections: Vec<Detection>) -> Engines {
    Engines {
        image: Box::new(StubImageEmbedder),
        detector: Box::new(StubFaceDetector(detections)),
        face: Box::new(StubFaceEmbedder),
    }
}
