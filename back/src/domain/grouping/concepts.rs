//! The concepts model (feature 40 §7.2): zero-shot scoring and per-picture membership. Probes come
//! with phase 4.

use super::{Decisions, Groups, How, Member, ModelGroup};
use archypix_ml::thresholds::CONCEPT_DEFAULT_THRESHOLD;
use serde::{Deserialize, Serialize};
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
}

/// A concept ready to score: its prompt embeddings resolved.
#[derive(Debug, Clone)]
pub struct Concept {
    pub threshold: f32,
    pub exclusive: bool,
    pub prompts: Vec<Vec<f32>>,
}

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
                    threshold: data.threshold.unwrap_or(CONCEPT_DEFAULT_THRESHOLD),
                    exclusive: data.exclusive,
                    prompts: data.prompts.iter().filter_map(|p| embed(p)).collect(),
                };
                (g.id, concept)
            })
            .collect();
        Self { groups, concepts }
    }

    /// Zero-shot score, max over prompts (§7.2); `None` without prompts.
    pub fn score(&self, id: Uuid, embedding: &[f32]) -> Option<f32> {
        self.concepts
            .get(&id)?
            .prompts
            .iter()
            .map(|p| archypix_ml::zero_shot(p.iter().zip(embedding).map(|(a, b)| a * b).sum()))
            .reduce(f32::max)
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
                    let threshold = self.concepts.get(&n.id)?.threshold;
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
                    threshold: 0.5,
                    exclusive,
                    prompts: vec![unit(i)],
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
}
