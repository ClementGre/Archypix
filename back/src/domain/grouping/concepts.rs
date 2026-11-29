//! The concepts model (feature 40 §7.2): zero-shot scoring, learned probes and per-picture
//! membership.

use super::{Decisions, Groups, How, Member, ModelGroup};
use archypix_ml::thresholds::{
    CONCEPT_DEFAULT_THRESHOLD, PROBE_DEFAULT_THRESHOLD, PROBE_MIN_POSITIVES,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use uuid::Uuid;

/// `model_groups.data` of a concept.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConceptData {
    #[serde(default)]
    pub prompts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f32>,
    /// Its children compete: at most one per picture.
    #[serde(default)]
    pub exclusive: bool,
    /// Written by the model routine only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Probe>,
}

impl ConceptData {
    pub fn from_group(g: &ModelGroup) -> Self {
        serde_json::from_value(g.data.clone()).unwrap_or_default()
    }

    pub fn validate(mut self) -> Result<Self, String> {
        self.prompts = self
            .prompts
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
        self.prompts.dedup();
        if self.prompts.iter().any(|p| p.chars().count() > 200) {
            return Err("a prompt is limited to 200 characters".into());
        }
        if let Some(t) = self.threshold {
            if !(0.0..=1.0).contains(&t) {
                return Err("threshold must be in [0, 1]".into());
            }
        }
        Ok(self)
    }

    /// The board's view: a probe shows as its example counts (`learned`), not its weights.
    pub fn public(&self) -> Value {
        let mut v = serde_json::to_value(Self {
            probe: None,
            ..self.clone()
        })
        .expect("concept data serializes");
        if let Some(p) = &self.probe {
            v["learned"] = serde_json::json!({"positives": p.positives, "negatives": p.negatives});
        }
        v
    }
}

/// A logistic-regression probe over the image embedding (§7.2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    #[serde(with = "super::b64_f32")]
    pub weights: Vec<f32>,
    pub bias: f32,
    pub positives: u32,
    /// Rejections (the background is not counted).
    pub negatives: u32,
    /// Digest of the decisions and prompts it learned from: equal examples skip retraining.
    pub examples: String,
}

impl Probe {
    pub fn score(&self, embedding: &[f32]) -> f32 {
        sigmoid(dot(&self.weights, embedding) + self.bias)
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// A concept ready to score: its prompt embeddings resolved.
#[derive(Debug, Clone, Default)]
pub struct Concept {
    /// The user's override; `None` takes the active scorer's default.
    pub threshold: Option<f32>,
    pub exclusive: bool,
    pub prompts: Vec<Vec<f32>>,
    pub probe: Option<Probe>,
}

impl Concept {
    pub fn threshold(&self) -> f32 {
        self.threshold.unwrap_or(match self.probe {
            Some(_) => PROBE_DEFAULT_THRESHOLD,
            None => CONCEPT_DEFAULT_THRESHOLD,
        })
    }

    /// The probe once learned, else zero-shot max over prompts; `None` with neither.
    pub fn score(&self, embedding: &[f32]) -> Option<f32> {
        if let Some(p) = &self.probe {
            return Some(p.score(embedding));
        }
        self.prompts
            .iter()
            .map(|p| archypix_ml::zero_shot(dot(p, embedding)))
            .reduce(f32::max)
    }
}

/// Zero-shot score of `embedding` on one prompt (the `concept_score` rule leaf, §11).
pub fn prompt_score(prompt: &[f32], embedding: &[f32]) -> f32 {
    archypix_ml::zero_shot(dot(prompt, embedding))
}

// ── Learning (§7.2) ──────────────────────────────────────────────────────────────

/// Unlabelled in-scope pictures sampled as weak negatives: positives alone cannot place a boundary.
pub const PROBE_BACKGROUND: i64 = 500;
const ITERATIONS: usize = 200;
const RATE: f32 = 2.0;
const L2: f32 = 1e-3;
/// A rejection weighs this many background samples.
const REJECTION_WEIGHT: f32 = 4.0;

/// One concept's examples: pictures asserting it and pictures rejecting it, with embeddings.
#[derive(Debug, Default)]
pub struct Examples {
    pub positives: Vec<(Uuid, Vec<f32>)>,
    pub rejections: Vec<(Uuid, Vec<f32>)>,
}

impl Examples {
    /// Whether a probe applies (≥ 3 positives).
    pub fn learnable(&self) -> bool {
        self.positives.len() >= PROBE_MIN_POSITIVES
    }

    /// Stable digest of the decisions and prompt embeddings a probe would learn from.
    pub fn digest(&self, prompts: &[Vec<f32>]) -> String {
        let mut h = Sha256::new();
        for (tag, set) in [("p", &self.positives), ("n", &self.rejections)] {
            let mut ids: Vec<Uuid> = set.iter().map(|(id, _)| *id).collect();
            ids.sort();
            h.update(tag);
            for id in ids {
                h.update(id.as_bytes());
            }
        }
        for p in prompts {
            h.update(b"t");
            p.iter().for_each(|x| h.update(x.to_le_bytes()));
        }
        hex::encode(&h.finalize()[..16])
    }

    /// Train the probe: positives and prompt embeddings against rejections and `background`
    /// (excluding this concept's examples), classes balanced, L2-regularised gradient descent.
    pub fn train(
        &self,
        digest: String,
        prompts: &[Vec<f32>],
        background: &[(Uuid, Vec<f32>)],
    ) -> Option<Probe> {
        if !self.learnable() {
            return None;
        }
        let known = |id: &Uuid| {
            self.positives.iter().any(|(p, _)| p == id)
                || self.rejections.iter().any(|(n, _)| n == id)
        };
        let pos: Vec<&[f32]> = self
            .positives
            .iter()
            .map(|(_, e)| e.as_slice())
            .chain(prompts.iter().map(Vec::as_slice))
            .collect();
        let mut neg: Vec<(&[f32], f32)> = self
            .rejections
            .iter()
            .map(|(_, e)| (e.as_slice(), REJECTION_WEIGHT))
            .collect();
        neg.extend(
            background
                .iter()
                .filter(|(id, _)| !known(id))
                .map(|(_, e)| (e.as_slice(), 1.0)),
        );
        if neg.is_empty() {
            return None;
        }
        let neg_total: f32 = neg.iter().map(|(_, w)| w).sum();
        let pos_weight = 0.5 / pos.len() as f32;
        let samples: Vec<(&[f32], f32, f32)> = pos
            .iter()
            .map(|x| (*x, 1.0, pos_weight))
            .chain(neg.iter().map(|(x, w)| (*x, 0.0, 0.5 * w / neg_total)))
            .collect();
        let (weights, bias) = gradient_descent(&samples);
        Some(Probe {
            weights,
            bias,
            positives: self.positives.len() as u32,
            negatives: self.rejections.len() as u32,
            examples: digest,
        })
    }
}

/// Weighted logistic regression over `(x, label, weight)`; weights sum to 1.
fn gradient_descent(samples: &[(&[f32], f32, f32)]) -> (Vec<f32>, f32) {
    let dim = samples.first().map_or(0, |s| s.0.len());
    let (mut w, mut b) = (vec![0.0f32; dim], 0.0f32);
    let mut grad = vec![0.0f32; dim];
    for _ in 0..ITERATIONS {
        grad.fill(0.0);
        let mut gb = 0.0;
        for (x, y, c) in samples {
            let err = c * (sigmoid(dot(&w, x) + b) - y);
            for (g, xi) in grad.iter_mut().zip(x.iter()) {
                *g += err * xi;
            }
            gb += err;
        }
        for (wi, g) in w.iter_mut().zip(&grad) {
            *wi -= RATE * (g + L2 * *wi);
        }
        b -= RATE * gb;
    }
    (w, b)
}

// ── The model ────────────────────────────────────────────────────────────────────

/// The concepts of one model, keyed by group id, over its group tree.
#[derive(Debug, Clone, Default)]
pub struct ConceptModel {
    pub groups: Groups,
    pub concepts: HashMap<Uuid, Concept>,
}

impl ConceptModel {
    /// `embed` looks a prompt up in the embedding cache; a missing prompt scores nothing.
    pub fn new<'a>(
        groups: Groups,
        rows: impl IntoIterator<Item = &'a ModelGroup>,
        embed: impl Fn(&str) -> Option<Vec<f32>>,
    ) -> Self {
        let concepts = rows
            .into_iter()
            .map(|g| {
                let data = ConceptData::from_group(g);
                let concept = Concept {
                    threshold: data.threshold,
                    exclusive: data.exclusive,
                    prompts: data.prompts.iter().filter_map(|p| embed(p)).collect(),
                    probe: data.probe,
                };
                (g.id, concept)
            })
            .collect();
        Self { groups, concepts }
    }

    pub fn score(&self, id: Uuid, embedding: &[f32]) -> Option<f32> {
        self.concepts.get(&id)?.score(embedding)
    }

    /// `in(G) = manual(G) ∨ (score ≥ threshold ∧ ¬rejected(G))`, top-down: a child is scored only
    /// where its parent holds, and an exclusive parent keeps one child (a manual one wins).
    pub fn solve(&self, embedding: Option<&[f32]>, d: &Decisions) -> Vec<Member> {
        let mut out = Vec::new();
        self.solve_level(None, embedding, d, &mut out);
        out
    }

    fn solve_level(
        &self,
        parent: Option<Uuid>,
        embedding: Option<&[f32]>,
        d: &Decisions,
        out: &mut Vec<Member>,
    ) {
        let mut held: Vec<Member> = self
            .groups
            .children(parent)
            .filter_map(|n| {
                let score = embedding.and_then(|e| self.score(n.id, e));
                let how = if d.asserted.contains(&n.id) {
                    How::Manual
                } else {
                    let threshold = self.concepts.get(&n.id)?.threshold();
                    if d.rejected.contains(&n.id) || score? < threshold {
                        return None;
                    }
                    How::Auto
                };
                Some(Member {
                    group_id: n.id,
                    how,
                    score,
                })
            })
            .collect();
        let exclusive = parent
            .and_then(|p| self.concepts.get(&p))
            .is_some_and(|c| c.exclusive);
        if exclusive && held.len() > 1 {
            if held.iter().any(|m| m.how == How::Manual) {
                held.retain(|m| m.how == How::Manual);
            } else {
                let best = held
                    .iter()
                    .max_by(|a, b| {
                        a.score
                            .partial_cmp(&b.score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .cloned();
                held = best.into_iter().collect();
            }
        }
        for m in held {
            let id = m.group_id;
            out.push(m);
            self.solve_level(Some(id), embedding, d, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::grouping::GroupNode;
    use std::collections::HashSet;

    fn unit(i: usize) -> Vec<f32> {
        let mut v = vec![0.0; 4];
        v[i] = 1.0;
        v
    }

    /// Kinds: Screenshot (prompt e0), Document (e1, exclusive) → Receipt (e2), Letter (e3).
    fn model() -> (ConceptModel, [Uuid; 4]) {
        let ids = [
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        ];
        let n = |i: usize, p: Option<usize>, s: &str| GroupNode {
            id: ids[i],
            parent_id: p.map(|p| ids[p]),
            slug: s.into(),
            hidden: false,
            member_count: 0,
        };
        let groups = Groups::new(vec![
            n(0, None, "Screenshot"),
            n(1, None, "Document"),
            n(2, Some(1), "Receipt"),
            n(3, Some(1), "Letter"),
        ]);
        let c = |i: usize, exclusive| {
            (
                ids[i],
                Concept {
                    threshold: Some(0.5),
                    exclusive,
                    prompts: vec![unit(i)],
                    probe: None,
                },
            )
        };
        let concepts = HashMap::from([c(0, false), c(1, true), c(2, false), c(3, false)]);
        (ConceptModel { groups, concepts }, ids)
    }

    fn groups_of(m: &[Member]) -> Vec<(Uuid, How)> {
        m.iter().map(|m| (m.group_id, m.how)).collect()
    }

    #[test]
    fn zero_shot_uses_siglip_scale_and_bias() {
        let (m, ids) = model();
        // cos = 1 → certain; cos = 0 → sigmoid(bias) ≈ 0.
        assert!(m.score(ids[0], &unit(0)).unwrap() > 0.99);
        assert!(m.score(ids[0], &unit(1)).unwrap() < 1e-6);
    }

    #[test]
    fn children_only_where_the_parent_holds() {
        let (m, ids) = model();
        let e = [0.0, 0.0, 1.0, 0.0]; // Receipt-like, not Document-like
        assert!(m.solve(Some(&e), &Decisions::default()).is_empty());
        let both = [0.0, 0.7, 0.7, 0.0];
        assert_eq!(
            groups_of(&m.solve(Some(&both), &Decisions::default())),
            [(ids[1], How::Auto), (ids[2], How::Auto)]
        );
    }

    #[test]
    fn manual_wins_rejection_blocks_and_exclusive_keeps_one() {
        let (m, ids) = model();
        let e = [0.0, 0.6, 0.15, 0.152]; // both children pass, Letter scores higher
        let auto = m.solve(Some(&e), &Decisions::default());
        assert_eq!(groups_of(&auto), [(ids[1], How::Auto), (ids[3], How::Auto)]);

        let d = Decisions {
            asserted: HashSet::from([ids[1], ids[2]]),
            ..Default::default()
        };
        assert_eq!(
            groups_of(&m.solve(Some(&e), &d)),
            [(ids[1], How::Manual), (ids[2], How::Manual)]
        );

        let d = Decisions {
            rejected: HashSet::from([ids[1]]),
            ..Default::default()
        };
        assert!(m.solve(Some(&e), &d).is_empty());
        // No analysis: only manual groups.
        let d = Decisions {
            asserted: HashSet::from([ids[0]]),
            ..Default::default()
        };
        assert_eq!(groups_of(&m.solve(None, &d)), [(ids[0], How::Manual)]);
    }

    /// Deterministic pseudo-random unit vectors in 768-d.
    fn noisy(seed: u64, base: Option<&[f32]>, noise: f32) -> Vec<f32> {
        let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let mut v: Vec<f32> = (0..768)
            .map(|i| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let r = ((s >> 33) as f32 / (1u64 << 31) as f32) - 0.5;
                r * noise + base.map_or(0.0, |b| b[i])
            })
            .collect();
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter_mut().for_each(|x| *x /= n);
        v
    }

    #[test]
    fn a_probe_learns_from_three_positives() {
        let v = noisy(1, None, 1.0);
        let ex = |n: usize| Examples {
            positives: (0..n)
                .map(|i| (Uuid::new_v4(), noisy(10 + i as u64, Some(&v), 0.04)))
                .collect(),
            rejections: vec![],
        };
        let background: Vec<_> = (0..40)
            .map(|i| (Uuid::new_v4(), noisy(100 + i, None, 1.0)))
            .collect();
        assert!(ex(2).train(String::new(), &[], &background).is_none());
        let three = ex(3);
        let probe = three
            .train(three.digest(&[]), &[], &background)
            .expect("learnable");
        assert!(probe.score(&noisy(99, Some(&v), 0.06)) > PROBE_DEFAULT_THRESHOLD);
        assert!(probe.score(&noisy(98, None, 1.0)) < PROBE_DEFAULT_THRESHOLD);
        assert!(
            three.train(String::new(), &[], &[]).is_none(),
            "no negatives"
        );

        let concept = Concept {
            probe: Some(probe),
            ..Default::default()
        };
        assert_eq!(concept.threshold(), PROBE_DEFAULT_THRESHOLD);
        assert_eq!(Concept::default().threshold(), CONCEPT_DEFAULT_THRESHOLD);
    }

    #[test]
    fn the_digest_ignores_order_and_follows_prompts() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let ex = |ids: [Uuid; 2]| Examples {
            positives: ids.iter().map(|id| (*id, vec![])).collect(),
            rejections: vec![],
        };
        let p = [vec![0.5, 0.5]];
        assert_eq!(ex([a, b]).digest(&p), ex([b, a]).digest(&p));
        assert_ne!(ex([a, b]).digest(&p), ex([a, b]).digest(&[]));
    }

    #[test]
    fn public_data_hides_the_weights() {
        let data = ConceptData {
            prompts: vec!["dog".into()],
            probe: Some(Probe {
                weights: vec![0.5; 4],
                bias: -1.0,
                positives: 3,
                negatives: 1,
                examples: "x".into(),
            }),
            ..Default::default()
        };
        let stored = serde_json::to_value(&data).unwrap();
        let back: ConceptData = serde_json::from_value(stored).unwrap();
        assert_eq!(back, data, "weights round-trip through base64");
        let v = data.public();
        assert!(v.get("probe").is_none());
        assert_eq!(v["learned"]["positives"], 3);
    }
}
