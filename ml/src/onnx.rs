//! The real engines of [`crate::MODEL_SET`], on ONNX Runtime's CPU execution provider.

use crate::registry::{self, ModelFile};
use crate::{
    Detection, Engines, FaceDetector, FaceEmbedder, ImageEmbedder, MlError, Result, RgbImage,
    TextEmbedder, preprocess, thresholds,
};
use ort::session::Session;
use ort::value::Tensor;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

fn model_err(e: impl std::fmt::Display) -> MlError {
    MlError::Model(e.to_string())
}

fn session(dir: &Path, file: &ModelFile) -> Result<Mutex<Session>> {
    static ENV: OnceLock<ort::environment::Environment> = OnceLock::new();
    let env = match ENV.get() {
        Some(env) => env,
        None => {
            let env = ort::init()
                .with_name("archypix-ml")
                .build()
                .map_err(model_err)?;
            ENV.get_or_init(|| env)
        }
    };
    let s = Session::builder(env)
        .map_err(model_err)?
        .commit_from_file(file.path(dir))
        .map_err(|e| MlError::Model(format!("{}: {e}", file.name)))?;
    Ok(Mutex::new(s))
}

/// Run a single-input, single-output model and return the output as floats.
fn run_f32(session: &Mutex<Session>, shape: [usize; 4], data: Vec<f32>) -> Result<Vec<f32>> {
    let mut s = session.lock().map_err(model_err)?;
    let input = Tensor::from_array((shape, data)).map_err(model_err)?;
    let out = s.run(ort::inputs![input]).map_err(model_err)?;
    let (_, v) = out[0].try_extract_tensor::<f32>().map_err(model_err)?;
    Ok(v.to_vec())
}

/// Load the worker's engines from `dir` (call [`registry::ensure_files`] with
/// [`registry::VISION_FILES`] first).
pub fn load_vision(dir: &Path) -> Result<Engines> {
    Ok(Engines {
        image: Box::new(SiglipVision(session(dir, &registry::SIGLIP2_VISION)?)),
        detector: Box::new(YuNet(session(dir, &registry::YUNET)?)),
        face: Box::new(AuraFace(session(dir, &registry::AURAFACE)?)),
    })
}

/// SigLIP 2 vision tower: 256×256 squash, RGB in [-1, 1], `pooler_output`.
pub struct SiglipVision(Mutex<Session>);
const SIGLIP_SIZE: u32 = 256;

impl ImageEmbedder for SiglipVision {
    fn embed(&self, rgb: &RgbImage) -> Result<Vec<f32>> {
        let img = preprocess::resize(rgb, SIGLIP_SIZE, SIGLIP_SIZE);
        let mut s = self.0.lock().map_err(model_err)?;
        let input = Tensor::from_array((
            [1usize, 3, SIGLIP_SIZE as usize, SIGLIP_SIZE as usize],
            preprocess::to_nchw(&img, true),
        ))
        .map_err(model_err)?;
        let out = s
            .run(ort::inputs!["pixel_values" => input])
            .map_err(model_err)?;
        let (_, v) = out["pooler_output"]
            .try_extract_tensor::<f32>()
            .map_err(model_err)?;
        Ok(preprocess::l2_normalize(v.to_vec()))
    }
}

/// YuNet 2023mar: fixed 640×640 BGR input; the image is scaled to fit and padded bottom-right.
pub struct YuNet(Mutex<Session>);
const YUNET_SIZE: u32 = 640;
const YUNET_NMS_IOU: f32 = 0.3;

impl FaceDetector for YuNet {
    fn detect(&self, rgb: &RgbImage) -> Result<Vec<Detection>> {
        let scale = YUNET_SIZE as f32 / rgb.width().max(rgb.height()) as f32;
        let (w, h) = (
            ((rgb.width() as f32 * scale).round() as u32).clamp(1, YUNET_SIZE),
            ((rgb.height() as f32 * scale).round() as u32).clamp(1, YUNET_SIZE),
        );
        let mut canvas = RgbImage::new(YUNET_SIZE, YUNET_SIZE);
        image::imageops::replace(&mut canvas, &preprocess::resize(rgb, w, h), 0, 0);

        let mut s = self.0.lock().map_err(model_err)?;
        let input = Tensor::from_array((
            [1usize, 3, YUNET_SIZE as usize, YUNET_SIZE as usize],
            preprocess::to_nchw(&canvas, false),
        ))
        .map_err(model_err)?;
        let out = s.run(ort::inputs!["input" => input]).map_err(model_err)?;
        let get = |name: &str| -> Result<&[f32]> {
            Ok(out[name].try_extract_tensor::<f32>().map_err(model_err)?.1)
        };

        let mut found = Vec::new();
        for stride in [8usize, 16, 32] {
            let (cls, obj) = (
                get(&format!("cls_{stride}"))?,
                get(&format!("obj_{stride}"))?,
            );
            let (bbox, kps) = (
                get(&format!("bbox_{stride}"))?,
                get(&format!("kps_{stride}"))?,
            );
            let cols = YUNET_SIZE as usize / stride;
            let st = stride as f32;
            for (idx, (c, o)) in cls.iter().zip(obj).enumerate() {
                let score = (c.clamp(0.0, 1.0) * o.clamp(0.0, 1.0)).sqrt();
                if score < thresholds::FACE_MIN_SCORE {
                    continue;
                }
                let (r, c) = ((idx / cols) as f32, (idx % cols) as f32);
                let b = &bbox[idx * 4..idx * 4 + 4];
                let (cx, cy) = ((c + b[0]) * st, (r + b[1]) * st);
                let (bw, bh) = (b[2].exp() * st, b[3].exp() * st);
                let k = &kps[idx * 10..idx * 10 + 10];
                let landmarks = std::array::from_fn(|n| {
                    [(k[2 * n] + c) * st / scale, (k[2 * n + 1] + r) * st / scale]
                });
                found.push(Detection {
                    bbox: [
                        (cx - bw / 2.0) / scale,
                        (cy - bh / 2.0) / scale,
                        bw / scale,
                        bh / scale,
                    ],
                    landmarks,
                    score,
                });
            }
        }
        Ok(nms(found, YUNET_NMS_IOU))
    }
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let ix = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let iy = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    let inter = ix.max(0.0) * iy.max(0.0);
    let union = a[2] * a[3] + b[2] * b[3] - inter;
    if union > 0.0 { inter / union } else { 0.0 }
}

/// Greedy non-maximum suppression; the result is sorted by score, best first.
fn nms(mut dets: Vec<Detection>, max_iou: f32) -> Vec<Detection> {
    dets.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for d in dets {
        if kept.iter().all(|k| iou(&k.bbox, &d.bbox) <= max_iou) {
            kept.push(d);
        }
    }
    kept
}

/// AuraFace v1 (ArcFace-style): aligned 112×112 RGB in [-1, 1].
pub struct AuraFace(Mutex<Session>);

impl FaceEmbedder for AuraFace {
    fn embed(&self, aligned_112: &RgbImage) -> Result<Vec<f32>> {
        let n = preprocess::ALIGNED_SIZE as usize;
        let v = run_f32(
            &self.0,
            [1, 3, n, n],
            preprocess::to_nchw(aligned_112, true),
        )?;
        Ok(preprocess::l2_normalize(v))
    }
}

/// SigLIP 2 text tower + Gemma tokenizer: lower-cased, padded / truncated to 64 tokens (the
/// pooled output reads the last position, so the fixed length matters).
pub struct SiglipText {
    session: Mutex<Session>,
    tokenizer: tokenizers::Tokenizer,
}
const SIGLIP_TEXT_LEN: usize = 64;

impl SiglipText {
    /// Load from `dir` (call [`registry::ensure_files`] with [`registry::TEXT_FILES`] first).
    pub fn load(dir: &Path) -> Result<Self> {
        use tokenizers::{PaddingParams, PaddingStrategy, TruncationParams};
        let mut tokenizer = tokenizers::Tokenizer::from_file(registry::SIGLIP2_TOKENIZER.path(dir))
            .map_err(model_err)?;
        let pad_token = "<pad>".to_string();
        let pad_id = tokenizer
            .token_to_id(&pad_token)
            .ok_or_else(|| MlError::Model("tokenizer has no <pad>".into()))?;
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: SIGLIP_TEXT_LEN,
                ..Default::default()
            }))
            .map_err(model_err)?
            .with_padding(Some(PaddingParams {
                strategy: PaddingStrategy::Fixed(SIGLIP_TEXT_LEN),
                pad_id,
                pad_token,
                ..Default::default()
            }));
        Ok(Self {
            session: session(dir, &registry::SIGLIP2_TEXT)?,
            tokenizer,
        })
    }

    pub fn token_ids(&self, text: &str) -> Result<Vec<i64>> {
        let enc = self
            .tokenizer
            .encode(text.to_lowercase(), true)
            .map_err(model_err)?;
        Ok(enc.get_ids().iter().map(|&i| i as i64).collect())
    }
}

impl TextEmbedder for SiglipText {
    fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let ids = self.token_ids(text)?;
        let mut s = self.session.lock().map_err(model_err)?;
        let input = Tensor::from_array(([1usize, ids.len()], ids)).map_err(model_err)?;
        let out = s
            .run(ort::inputs!["input_ids" => input])
            .map_err(model_err)?;
        let (_, v) = out["pooler_output"]
            .try_extract_tensor::<f32>()
            .map_err(model_err)?;
        Ok(preprocess::l2_normalize(v.to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nms_keeps_the_best_of_overlapping_boxes() {
        let d = |x: f32, score: f32| Detection {
            bbox: [x, 0.0, 10.0, 10.0],
            landmarks: [[0.0; 2]; 5],
            score,
        };
        let kept = nms(vec![d(0.0, 0.7), d(1.0, 0.9), d(50.0, 0.8)], 0.3);
        let scores: Vec<f32> = kept.iter().map(|k| k.score).collect();
        assert_eq!(scores, [0.9, 0.8]);
    }

    /// Real models (`ML_MODELS_DIR`, default `/models`; downloaded if missing) on a face picture
    /// (`ML_TEST_FACE_IMAGE`). Run with `cargo test -p archypix-ml --features onnx -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn real_models_find_an_eligible_face() {
        let dir = std::path::PathBuf::from(
            std::env::var("ML_MODELS_DIR").unwrap_or_else(|_| "/models".into()),
        );
        let files: Vec<_> = registry::VISION_FILES
            .iter()
            .chain(registry::TEXT_FILES)
            .copied()
            .collect();
        registry::ensure_files(&dir, &files).await.unwrap();
        let path = std::env::var("ML_TEST_FACE_IMAGE").expect("ML_TEST_FACE_IMAGE");
        let img = preprocess::decode(&std::fs::read(path).unwrap()).unwrap();

        let engines = load_vision(&dir).unwrap();
        let a = crate::analyse(&engines, &img, 1, true).unwrap();
        let unit = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>().sqrt() - 1.0).abs() < 1e-3;
        assert!(unit(&a.embedding));
        assert!(a.faces.iter().any(|f| f.eligible), "{:?}", a.faces);
        assert!(a.faces.iter().all(|f| unit(&f.embedding)));

        let text = SiglipText::load(&dir).unwrap();
        let ids = text.token_ids("A photo of a face").unwrap();
        assert_eq!(ids.len(), SIGLIP_TEXT_LEN);
        let face = text.embed("a photo of a person's face").unwrap();
        let car = text.embed("a photo of a car engine").unwrap();
        assert!(unit(&face));
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        assert!(dot(&a.embedding, &face) > dot(&a.embedding, &car));
    }

    /// Zero-shot calibration (§4.3): every picture of `ML_CALIB_DIR` named `<label>_<n>.<ext>` is
    /// scored against every label's prompt; prints the sigmoid matrix and the best threshold. Run
    /// with `ML_CALIB_DIR=… cargo test -p archypix-ml --features onnx -- --ignored --nocapture calib`.
    #[tokio::test]
    #[ignore]
    async fn calibrate_concept_threshold() {
        let dir = std::path::PathBuf::from(
            std::env::var("ML_MODELS_DIR").unwrap_or_else(|_| "/models".into()),
        );
        let files: Vec<_> = registry::VISION_FILES
            .iter()
            .chain(registry::TEXT_FILES)
            .copied()
            .collect();
        registry::ensure_files(&dir, &files).await.unwrap();
        let vision = load_vision(&dir).unwrap();
        let text = SiglipText::load(&dir).unwrap();
        let calib = std::env::var("ML_CALIB_DIR").expect("ML_CALIB_DIR");
        let mut pics: Vec<(String, Vec<f32>)> = std::fs::read_dir(calib)
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|p| {
                let name = p.file_stem().unwrap().to_string_lossy().to_string();
                let img = preprocess::decode(&std::fs::read(&p).unwrap()).unwrap();
                (name, vision.image.embed(&img).unwrap())
            })
            .collect();
        pics.sort_by(|a, b| a.0.cmp(&b.0));
        let label = |n: &str| n.rsplit_once('_').map_or(n, |(l, _)| l).to_string();
        let mut labels: Vec<String> = pics.iter().map(|(n, _)| label(n)).collect();
        labels.sort();
        labels.dedup();
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        for template in ["{}", "a photo of a {}"] {
            let prompts: Vec<Vec<f32>> = labels
                .iter()
                .map(|l| text.embed(&template.replace("{}", l)).unwrap())
                .collect();
            let (mut pos, mut neg) = (Vec::new(), Vec::new());
            println!("\ntemplate {template:?}: {labels:?}");
            for (name, e) in &pics {
                let row: Vec<f32> = prompts
                    .iter()
                    .map(|p| crate::zero_shot(dot(e, p)))
                    .collect();
                println!(
                    "{name:>16} {:?}",
                    row.iter().map(|s| format!("{s:.4}")).collect::<Vec<_>>()
                );
                for (l, s) in labels.iter().zip(row) {
                    if *l == label(name) {
                        pos.push(s)
                    } else {
                        neg.push(s)
                    }
                }
            }
            let best = (1..1000)
                .map(|i| i as f32 / 1000.0)
                .map(|t| {
                    let ok = pos.iter().filter(|s| **s >= t).count()
                        + neg.iter().filter(|s| **s < t).count();
                    (t, ok)
                })
                .max_by_key(|(_, ok)| *ok)
                .unwrap();
            println!(
                "best threshold {:.3}: {}/{} correct",
                best.0,
                best.1,
                pos.len() + neg.len()
            );
        }
    }

    /// `SIM_*` calibration (§4.3) on a labelled face-pair set in LFW layout: `ML_FACE_PAIRS` (a
    /// `pairs.txt`: `name n1 n2` genuine, `name1 n1 name2 n2` impostor) over
    /// `ML_FACE_DIR/<name>/<name>_<nnnn>.jpg`, the face nearest each image's centre. Prints the
    /// cosine at each false-accept rate with its true-accept rate. Run with
    /// `ML_FACE_PAIRS=… ML_FACE_DIR=… cargo test -p archypix-ml --features onnx -- --ignored --nocapture calibrate_face`.
    #[tokio::test]
    #[ignore]
    async fn calibrate_face_thresholds() {
        let dir = std::path::PathBuf::from(
            std::env::var("ML_MODELS_DIR").unwrap_or_else(|_| "/models".into()),
        );
        registry::ensure_files(&dir, registry::VISION_FILES)
            .await
            .unwrap();
        let engines = load_vision(&dir).unwrap();
        let faces_dir =
            std::path::PathBuf::from(std::env::var("ML_FACE_DIR").expect("ML_FACE_DIR"));
        let pairs = std::fs::read_to_string(std::env::var("ML_FACE_PAIRS").expect("ML_FACE_PAIRS"))
            .unwrap();
        let mut cache: std::collections::HashMap<String, Option<Vec<f32>>> = Default::default();
        let mut embed = |name: &str, n: &str| -> Option<Vec<f32>> {
            let file = format!("{name}/{name}_{:04}.jpg", n.parse::<u32>().ok()?);
            cache
                .entry(file.clone())
                .or_insert_with(|| {
                    let img =
                        preprocess::decode(&std::fs::read(faces_dir.join(&file)).ok()?).ok()?;
                    let (cx, cy) = (img.width() as f32 / 2.0, img.height() as f32 / 2.0);
                    let d = engines
                        .detector
                        .detect(&img)
                        .ok()?
                        .into_iter()
                        .filter(|d| d.score >= crate::thresholds::FACE_MIN_SCORE)
                        .min_by(|a, b| {
                            let off = |d: &Detection| {
                                (d.bbox[0] + d.bbox[2] / 2.0 - cx).powi(2)
                                    + (d.bbox[1] + d.bbox[3] / 2.0 - cy).powi(2)
                            };
                            off(a).total_cmp(&off(b))
                        })?;
                    engines
                        .face
                        .embed(&preprocess::align_face(&img, &d.landmarks))
                        .ok()
                })
                .clone()
        };
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        let (mut genuine, mut impostor, mut missed) = (Vec::new(), Vec::new(), 0);
        for line in pairs.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (a, b, same) = match f.as_slice() {
                [n, i, j] => (embed(n, i), embed(n, j), true),
                [n, i, m, j] => (embed(n, i), embed(m, j), false),
                _ => continue,
            };
            let (Some(a), Some(b)) = (a, b) else {
                missed += 1;
                continue;
            };
            if same {
                genuine.push(dot(&a, &b))
            } else {
                impostor.push(dot(&a, &b))
            }
        }
        impostor.sort_by(|a, b| b.total_cmp(a));
        println!(
            "{} genuine, {} impostor pairs, {missed} without a face",
            genuine.len(),
            impostor.len()
        );
        let report = |impostor: &[f32], fars: &[f64]| {
            for far in fars {
                let t = impostor[((impostor.len() as f64 * far) as usize).min(impostor.len() - 1)];
                let tar = genuine.iter().filter(|s| **s > t).count() as f64 / genuine.len() as f64;
                println!("FAR {far:>8}: cosine {t:.3}, TAR {tar:.4}");
            }
        };
        report(&impostor, &[0.1, 0.05, 0.01, 0.005, 0.001]);
        // Every cross-identity pair of the embedded images: the open-set tail one pair list cannot reach.
        let faces: Vec<(&str, &Vec<f32>)> = cache
            .iter()
            .filter_map(|(k, v)| Some((k.split('/').next()?, v.as_ref()?)))
            .collect();
        let mut all: Vec<f32> = faces
            .iter()
            .enumerate()
            .flat_map(|(i, a)| {
                faces[i + 1..]
                    .iter()
                    .filter(|b| b.0 != a.0)
                    .map(|b| dot(a.1, b.1))
            })
            .collect();
        all.sort_by(|a, b| b.total_cmp(a));
        println!("{} cross-identity pairs", all.len());
        report(&all, &[0.01, 0.001, 1e-4, 1e-5, 1e-6]);
    }
}
