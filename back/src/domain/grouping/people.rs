//! The people model (feature 40 §7.1, §9.2): settings, person data, the per-picture face solver,
//! prototypes (k-medoids), bootstrap, discovery (HDBSCAN) and auto-merge. Pure.

use super::{Decisions, How, Member, ModelGroup, dot, parse_slug};
use archypix_ml::thresholds::{self, MARGIN};
use pathfinding::kuhn_munkres::kuhn_munkres;
use pathfinding::matrix::Matrix;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Prototypes kept per person.
pub const MAX_PROTOTYPES: usize = 4;
/// HDBSCAN's `min_cluster_size` (§7.1).
pub const MIN_CLUSTER_SIZE: usize = 3;
/// People suggested for one face at most (§10.5).
pub const MAX_FACE_SUGGESTIONS: usize = 5;
/// Anchored faces sampled per person for k-medoids (O(n²)).
const MEDOID_SAMPLE: usize = 256;

// ── Settings and data ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterRemoval {
    /// The orphaned face goes to the next nearest person.
    #[default]
    Reassign,
    /// The orphaned face is held: never auto-assigned again.
    Hold,
}

fn default_category() -> String {
    "Others".into()
}

/// `grouping_models.settings` of the people model (§7.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeopleSettings {
    #[serde(default)]
    pub after_removal: AfterRemoval,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default = "default_category")]
    pub default_category: String,
}

impl Default for PeopleSettings {
    fn default() -> Self {
        Self {
            after_removal: AfterRemoval::default(),
            categories: Vec::new(),
            default_category: default_category(),
        }
    }
}

impl PeopleSettings {
    pub fn parse(v: &Value) -> Result<Self, String> {
        let s: Self = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        s.validate()
    }

    /// Lenient read of a stored value.
    pub fn read(v: &Value) -> Self {
        Self::parse(v).unwrap_or_default()
    }

    fn validate(mut self) -> Result<Self, String> {
        self.default_category = parse_slug(&self.default_category)?;
        let mut seen = HashSet::new();
        self.categories = self
            .categories
            .iter()
            .map(|c| parse_slug(c))
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter(|c| *c != self.default_category && seen.insert(c.clone()))
            .collect();
        Ok(self)
    }

    /// Every category label, the default one last.
    pub fn labels(&self) -> Vec<String> {
        let mut out = self.categories.clone();
        out.push(self.default_category.clone());
        out
    }
}

/// `grouping_models.state` of the people model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelState {
    /// The last `N` of `Person_N` (never reused).
    #[serde(default)]
    pub persons_named: u32,
    /// Discovery's last run, and the pool it ran on (a digest): an unchanged pool is skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovered_at: Option<chrono::NaiveDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovered_pool: Option<String>,
    /// Board suggestions, and the digest of the people they were computed from.
    #[serde(default)]
    pub suggestions: Vec<Suggestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_from: Option<String>,
    /// Dismissed suggestion keys: written by the API only, so the routine never serializes them.
    #[serde(default, skip_serializing)]
    pub dismissed: Vec<String>,
}

impl ModelState {
    pub fn read(v: &Value) -> Self {
        serde_json::from_value(v.clone()).unwrap_or_default()
    }

    /// The suggestions not dismissed.
    pub fn open_suggestions(&self) -> impl Iterator<Item = &Suggestion> {
        self.suggestions
            .iter()
            .filter(|s| !self.dismissed.contains(&s.key()))
    }
}

/// A board suggestion (§7.1, §14): only ever shown, never applied by the routine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Suggestion {
    /// Two named people whose prototypes come within `SIM_MERGE` (`a < b`).
    Merge { a: Uuid, b: Uuid, similarity: f32 },
    /// An unnamed person whose faces carry conflicting hints, most frequent first.
    HintConflict { group: Uuid, hints: Vec<HintCount> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HintCount {
    #[serde(flatten)]
    pub hint: HintWho,
    pub count: usize,
}

impl Suggestion {
    /// Stable across recomputations: what a dismissal records.
    pub fn key(&self) -> String {
        match self {
            Self::Merge { a, b, .. } => format!("merge:{a}:{b}"),
            Self::HintConflict { group, .. } => format!("hint_conflict:{group}"),
        }
    }

    /// The people a [`Suggestion::key`] names.
    pub fn key_groups(key: &str) -> Vec<Uuid> {
        key.split(':')
            .skip(1)
            .filter_map(|s| s.parse().ok())
            .collect()
    }
}

/// A prototype: an anchored face (its medoid), with its vector kept should the face go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prototype {
    pub face: Uuid,
    #[serde(with = "super::b64_f32")]
    pub vector: Vec<f32>,
}

/// `model_groups.data` of a person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersonData {
    /// `@user:domain` (feature 26), for federation hints (§14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    #[serde(default = "super::default_true")]
    pub share_name: bool,
    /// Absent, or not a model category: the default category.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Auto-named (`Person_N`): a slug change clears it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unnamed: bool,
    /// Prototypes once rebuilt from anchored faces: without any left, they are dropped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub anchored: bool,
    /// Written by the model routine only, the main prototype first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prototypes: Vec<Prototype>,
}

impl Default for PersonData {
    fn default() -> Self {
        Self {
            identity: None,
            share_name: true,
            category: None,
            unnamed: false,
            anchored: false,
            prototypes: Vec::new(),
        }
    }
}

impl PersonData {
    pub fn from_group(g: &ModelGroup) -> Self {
        serde_json::from_value(g.data.clone()).unwrap_or_default()
    }

    /// The board's view: prototypes show as a count.
    pub fn public(&self) -> Value {
        let mut v = serde_json::to_value(Self {
            prototypes: Vec::new(),
            ..self.clone()
        })
        .expect("person data serializes");
        v["prototypes"] = self.prototypes.len().into();
        v
    }
}

/// An `@user:domain` identity.
pub fn parse_identity(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let valid = s
        .strip_prefix('@')
        .and_then(|r| r.split_once(':'))
        .is_some_and(|(u, d)| {
            !u.is_empty() && !d.is_empty() && !s.chars().any(char::is_whitespace)
        });
    if !valid || s.len() > 255 {
        return Err(format!("identity {s:?} must be @user:domain"));
    }
    Ok(s.to_string())
}

// ── The solver (§9.2) ────────────────────────────────────────────────────────────────

/// One detected face as the solver reads it.
#[derive(Debug, Clone)]
pub struct Face {
    pub id: Uuid,
    pub index: i16,
    pub embedding: Vec<f32>,
    pub score: f32,
    pub eligible: bool,
    /// `[x, y, w, h]`, normalised in the raw-pixel frame.
    pub bbox: [f32; 4],
    /// The origin owner's hint on a received picture's face (§14).
    pub hint: Option<HintWho>,
}

impl Face {
    /// √(w · h): the share of the picture the face takes, as a length (feature 44 §2).
    pub fn size(&self) -> f64 {
        bbox_size(self.bbox)
    }
}

/// [`Face::size`] of a box, detected or drawn.
pub fn bbox_size(bbox: [f32; 4]) -> f64 {
    let [_, _, w, h] = bbox.map(f64::from);
    (w * h).max(0.0).sqrt()
}

/// A minimum face size as configs and rules take it; absent means any size (feature 44 §2.1).
pub fn validate_min_face_size(min: f64) -> Result<f64, String> {
    if min > 0.0 && min <= 1.0 {
        Ok(min)
    } else {
        Err("min_face_size must be above 0 and at most 1".into())
    }
}

/// Who an origin owner placed on a face (§14): untrusted, soft evidence.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HintWho {
    Identity(String),
    Name(String),
}

/// Hinted faces that must agree before a hint names a person (§14): one remote claim never does.
pub const MIN_NAMING_HINTS: usize = 2;

/// The hint naming a person whose faces carry `hints`: at least [`MIN_NAMING_HINTS`] of them, all
/// the same (any conflict blocks it).
pub fn naming_hint(hints: &[HintWho]) -> Option<HintWho> {
    let first = hints.first()?;
    (hints.len() >= MIN_NAMING_HINTS && hints.iter().all(|h| h == first)).then(|| first.clone())
}

/// `hints` counted, most frequent first, when they name more than one person (§14 conflict).
pub fn hint_conflict(hints: &[HintWho]) -> Option<Vec<HintCount>> {
    let mut counts: Vec<HintCount> = Vec::new();
    for h in hints {
        match counts.iter_mut().find(|c| c.hint == *h) {
            Some(c) => c.count += 1,
            None => counts.push(HintCount {
                hint: h.clone(),
                count: 1,
            }),
        }
    }
    counts.sort_by(|a, b| b.count.cmp(&a.count));
    (counts.len() > 1).then_some(counts)
}

impl HintWho {
    /// The text a person is named from: the identity's username, or the free-text name.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Identity(i) => Some(i.strip_prefix('@')?.split_once(':')?.0),
            Self::Name(n) => Some(n.as_str()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pin {
    Person(Uuid),
    /// Never auto-assigned (a removal under `after_removal: hold`).
    Hold,
}

/// An eligible, unflagged face once the picture is solved.
#[derive(Debug, Clone, PartialEq)]
pub struct SolvedFace {
    pub id: Uuid,
    pub size: f64,
    /// Nobody is placed on it.
    pub free: bool,
    pub held: bool,
}

/// A picture's people: members plus the faces the rules and the `unmatched` bucket count.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FaceSolution {
    pub members: Vec<Member>,
    pub faces: Vec<SolvedFace>,
    /// Size of the face each member is on, drawn ones included; face-unknown members have none.
    pub sizes: HashMap<Uuid, f64>,
}

impl FaceSolution {
    /// Eligible, unflagged faces (`face_count`).
    pub fn eligible(&self) -> usize {
        self.faces.len()
    }

    /// Eligible faces nobody is placed on (held ones included): the `unmatched` condition.
    pub fn free_eligible(&self) -> usize {
        self.faces.iter().filter(|f| f.free).count()
    }

    /// Eligible, free, unheld faces (`unknown_face_count`, discovery).
    pub fn pool(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.faces
            .iter()
            .filter(|f| f.free && !f.held)
            .map(|f| f.id)
    }
}

/// A person a face looks like (§10.5): offered in the picker, never applied.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FaceSuggestion {
    pub person_id: Uuid,
    pub score: f32,
    /// At least `SIM_PLAUSIBLE`.
    pub likely: bool,
}

/// The people model ready to solve: prototypes per live person, pins and flags.
#[derive(Debug, Clone, Default)]
pub struct PeopleModel {
    pub persons: HashMap<Uuid, Vec<Vec<f32>>>,
    pub after_removal: AfterRemoval,
    /// The model's pins, by face.
    pub pins: HashMap<Uuid, Pin>,
    /// The user's *not a person* faces.
    pub flags: HashSet<Uuid>,
    /// The persons on user-drawn faces with the face sizes, by picture (§10.5).
    pub drawn: HashMap<Uuid, Vec<(Uuid, f64)>>,
    /// Merged-away person → the live person it ended in.
    pub aliases: HashMap<Uuid, Uuid>,
    /// Linked `@identity` → person: an identity-hinted face joins it at `SIM_PLAUSIBLE` (§14).
    pub identities: HashMap<String, Uuid>,
}

impl PeopleModel {
    pub fn new<'a>(
        rows: impl IntoIterator<Item = &'a ModelGroup>,
        settings: &PeopleSettings,
    ) -> Self {
        let mut persons = HashMap::new();
        let mut identities = HashMap::new();
        for g in rows {
            let data = PersonData::from_group(g);
            if let Some(i) = data.identity {
                identities.insert(i, g.id);
            }
            persons.insert(
                g.id,
                data.prototypes.into_iter().map(|p| p.vector).collect(),
            );
        }
        Self {
            persons,
            after_removal: settings.after_removal,
            identities,
            ..Default::default()
        }
    }

    /// Cosine to a person's nearest prototype; `None` without prototypes.
    pub fn sim(&self, person: Uuid, e: &[f32]) -> Option<f32> {
        self.persons
            .get(&person)?
            .iter()
            .map(|p| dot(p, e))
            .reduce(f32::max)
    }

    /// Whether `face`'s owner hint names `person`'s linked identity (the soft must-link, §14).
    fn hinted(&self, face: &Face, person: Uuid) -> bool {
        matches!(&face.hint, Some(HintWho::Identity(i)) if self.identities.get(i) == Some(&person))
    }

    /// Whether `person` has prototypes.
    pub fn known(&self, person: Uuid) -> bool {
        self.persons.get(&person).is_some_and(|p| !p.is_empty())
    }

    /// People with prototypes among those `allowed`, nearest first.
    fn ranked(&self, e: &[f32], allowed: impl Fn(Uuid) -> bool) -> Vec<(Uuid, f32)> {
        let mut out: Vec<(Uuid, f32)> = self
            .persons
            .keys()
            .filter(|id| allowed(**id))
            .filter_map(|id| Some((*id, self.sim(*id, e)?)))
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        out
    }

    /// The nearest person with prototypes among those `allowed`.
    fn nearest(&self, e: &[f32], allowed: impl Fn(Uuid) -> bool) -> Option<(Uuid, f32)> {
        self.ranked(e, allowed).into_iter().next()
    }

    /// The people `allowed` that a face looks like, nearest first, down to a [`MARGIN`] under
    /// `SIM_PLAUSIBLE` (§10.5).
    pub fn suggest(&self, e: &[f32], allowed: impl Fn(Uuid) -> bool) -> Vec<FaceSuggestion> {
        let plausible = thresholds::get().sim_plausible;
        self.ranked(e, allowed)
            .into_iter()
            .take(MAX_FACE_SUGGESTIONS)
            .take_while(|(_, score)| *score >= plausible - MARGIN)
            .map(|(person_id, score)| FaceSuggestion {
                person_id,
                score,
                likely: score >= plausible,
            })
            .collect()
    }

    /// §9.2: pins, then asserted people on free faces (plausible, forced or orphaned), then
    /// automatic people; what is left is the pool.
    /// `prior`: the picture's cached members (an anchored automatic placement stays anchored).
    pub fn solve(&self, faces: &[Face], d: &Decisions, prior: &[Member]) -> FaceSolution {
        let t = thresholds::get();
        let faces: Vec<&Face> = faces
            .iter()
            .filter(|f| !self.flags.contains(&f.id))
            .collect();
        let mut out = FaceSolution::default();
        let mut taken: HashSet<Uuid> = HashSet::new();
        let mut placed: HashSet<Uuid> = HashSet::new();
        let mut held: HashSet<Uuid> = HashSet::new();
        for f in &faces {
            match self.pins.get(&f.id) {
                Some(Pin::Person(p)) if self.persons.contains_key(p) && placed.insert(*p) => {
                    taken.insert(f.id);
                    out.members.push(member(
                        *p,
                        How::Pin,
                        self.sim(*p, &f.embedding),
                        Some(f.id),
                        true,
                    ));
                }
                Some(Pin::Person(_)) => {
                    taken.insert(f.id);
                }
                Some(Pin::Hold) => {
                    held.insert(f.id);
                }
                None => {}
            }
        }
        // A drawn face is a pin without an embedding: it places its person and frees no real face.
        for (p, size) in &d.drawn {
            if self.persons.contains_key(p) && placed.insert(*p) {
                out.members.push(member(*p, How::Pin, None, None, false));
                out.sizes.insert(*p, *size);
            }
        }
        let free = |taken: &HashSet<Uuid>| -> Vec<&Face> {
            faces
                .iter()
                .filter(|f| !taken.contains(&f.id))
                .copied()
                .collect()
        };

        // 2. Asserted people (a face is free unless pinned to someone or flagged).
        let mut asserted: Vec<Uuid> = d
            .asserted
            .iter()
            .filter(|p| self.persons.contains_key(p) && !placed.contains(p))
            .copied()
            .collect();
        asserted.sort();
        // What an automatic person would score on the face: a placement there gives it up, so the
        // joint assignment prefers displacing the weakest automatic pick (P5).
        let displaced = |f: &Face| {
            f.eligible
                .then(|| {
                    self.nearest(&f.embedding, |p| {
                        !d.asserted.contains(&p) && !d.rejected.contains(&p) && !placed.contains(&p)
                    })
                })
                .flatten()
                .filter(|(_, s)| *s >= t.sim_auto)
                .map_or(0.0, |(_, s)| s)
        };
        let known: Vec<Uuid> = asserted
            .iter()
            .copied()
            .filter(|p| self.known(*p))
            .collect();
        let candidates = free(&taken);
        let weights: Vec<Vec<Option<f32>>> = known
            .iter()
            .map(|p| {
                candidates
                    .iter()
                    .map(|f| {
                        let s = self.sim(*p, &f.embedding)?;
                        (s >= t.sim_plausible).then(|| s - displaced(f))
                    })
                    .collect()
            })
            .collect();
        for (i, j) in assign(&weights).into_iter().enumerate() {
            let Some(j) = j else { continue };
            let (p, f) = (known[i], candidates[j]);
            let s = self
                .sim(p, &f.embedding)
                .expect("assigned pairs have prototypes");
            let runner_up = candidates
                .iter()
                .filter(|g| g.id != f.id)
                .filter_map(|g| self.sim(p, &g.embedding))
                .fold(f32::NEG_INFINITY, f32::max);
            taken.insert(f.id);
            placed.insert(p);
            out.members.push(member(
                p,
                How::Manual,
                Some(s),
                Some(f.id),
                s - runner_up >= MARGIN,
            ));
        }
        let mut unplaced: Vec<Uuid> = asserted
            .iter()
            .copied()
            .filter(|p| !placed.contains(p))
            .collect();
        if !unplaced.is_empty() {
            let rest = free(&taken);
            let new = unplaced.iter().filter(|p| !self.known(**p)).count();
            let orphans: Vec<&Face> = rest
                .iter()
                .filter(|f| {
                    held.contains(&f.id)
                        || self
                            .nearest(&f.embedding, |_| true)
                            .is_some_and(|(p, s)| d.rejected.contains(&p) && s >= t.sim_plausible)
                })
                .copied()
                .collect();
            // Forced (capacity): as many free eligible faces as unplaced people, at most one new; or
            // one orphaned face for one unplaced person (§9.2, §10.6 P2 / W1 / W3).
            let eligible: Vec<&Face> = rest.iter().filter(|f| f.eligible).copied().collect();
            let forced: Option<(Vec<Uuid>, Vec<&Face>)> =
                if new <= 1 && eligible.len() == unplaced.len() {
                    Some((unplaced.clone(), eligible))
                } else if unplaced.len() == 1 && orphans.len() == 1 {
                    Some((unplaced.clone(), orphans))
                } else {
                    None
                };
            if let Some((people, fs)) = forced {
                let w: Vec<Vec<Option<f32>>> = people
                    .iter()
                    .map(|p| {
                        fs.iter()
                            .map(|f| Some(self.sim(*p, &f.embedding).unwrap_or(0.0)))
                            .collect()
                    })
                    .collect();
                for (i, j) in assign(&w).into_iter().enumerate() {
                    let (Some(j), p) = (j, people[i]) else {
                        continue;
                    };
                    let f = fs[j];
                    taken.insert(f.id);
                    placed.insert(p);
                    let s = self.sim(p, &f.embedding);
                    out.members
                        .push(member(p, How::Manual, s, Some(f.id), true));
                }
            }
            unplaced.retain(|p| !placed.contains(p));
            for p in unplaced {
                out.members.push(member(p, How::Manual, None, None, false));
            }
        }

        // 3. Automatic people on the remaining free, eligible, unheld faces.
        let rest: Vec<&Face> = free(&taken)
            .into_iter()
            .filter(|f| f.eligible && !held.contains(&f.id))
            .collect();
        let mut people: Vec<Uuid> = self
            .persons
            .keys()
            .filter(|p| self.known(**p) && !placed.contains(p))
            .filter(|p| !d.asserted.contains(p) && !d.rejected.contains(p))
            .copied()
            .collect();
        people.sort();
        let w: Vec<Vec<Option<f32>>> = rest
            .iter()
            .map(|f| {
                people
                    .iter()
                    .map(|p| {
                        let min = if self.hinted(f, *p) {
                            t.sim_plausible
                        } else {
                            t.sim_auto
                        };
                        self.sim(*p, &f.embedding).filter(|s| *s >= min)
                    })
                    .collect()
            })
            .collect();
        for (i, j) in assign(&w).into_iter().enumerate() {
            let Some(j) = j else { continue };
            let (f, p) = (rest[i], people[j]);
            let s = w[i][j].expect("assigned pairs are allowed");
            taken.insert(f.id);
            // Hysteresis: an anchored placement that stays put stays anchored.
            let kept = prior
                .iter()
                .any(|m| m.anchored && m.group_id == p && m.face_id == Some(f.id));
            out.members.push(member(
                p,
                How::Auto,
                Some(s),
                Some(f.id),
                kept || s >= t.sim_auto + MARGIN,
            ));
        }

        let size = |id| faces.iter().find(|f| f.id == id).map(|f| f.size());
        out.sizes.extend(
            out.members
                .iter()
                .filter_map(|m| Some((m.group_id, size(m.face_id?)?))),
        );
        out.faces = faces
            .iter()
            .filter(|f| f.eligible)
            .map(|f| SolvedFace {
                id: f.id,
                size: f.size(),
                free: !taken.contains(&f.id),
                held: held.contains(&f.id),
            })
            .collect();
        out
    }
}

fn member(
    group_id: Uuid,
    how: How,
    score: Option<f32>,
    face_id: Option<Uuid>,
    anchored: bool,
) -> Member {
    Member {
        group_id,
        how,
        score,
        face_id,
        anchored,
    }
}

/// Maximum-cardinality, then maximum-weight assignment of rows to columns over the allowed
/// (`Some`, weights in [-4, 4]) pairs (`kuhn_munkres` on integer-scaled weights). Row → column.
pub fn assign(w: &[Vec<Option<f32>>]) -> Vec<Option<usize>> {
    let rows = w.len();
    let cols = w.first().map_or(0, Vec::len);
    if rows == 0 || cols == 0 {
        return vec![None; rows];
    }
    // An allowed pair outweighs any sum of similarities, so cardinality comes first.
    const PAIR: i64 = 1 << 32;
    let weight = |s: Option<f32>| s.map_or(0, |s| PAIR + ((s + 4.0) * 1e6) as i64);
    let transposed = rows > cols;
    let m = if transposed {
        Matrix::from_fn(cols, rows, |(c, r)| weight(w[r][c]))
    } else {
        Matrix::from_fn(rows, cols, |(r, c)| weight(w[r][c]))
    };
    let (_, picks) = kuhn_munkres(&m);
    let mut out = vec![None; rows];
    for (a, b) in picks.into_iter().enumerate() {
        let (r, c) = if transposed { (b, a) } else { (a, b) };
        if w[r][c].is_some() {
            out[r] = Some(c);
        }
    }
    out
}

// ── Prototypes, bootstrap, discovery, merge (§7.1) ──────────────────────────────────

/// Up to `k` medoids of `faces` (cosine), the medoid of the largest cluster first; deterministic.
pub fn medoids(faces: &[(Uuid, Vec<f32>)], k: usize) -> Vec<(Uuid, Vec<f32>)> {
    let mut faces: Vec<&(Uuid, Vec<f32>)> = faces.iter().collect();
    faces.sort_by_key(|(id, _)| *id);
    faces.dedup_by_key(|(id, _)| *id);
    // Face ids are random (v4): the smallest ones are a stable sample (a new face moves ≤ 1).
    faces.truncate(MEDOID_SAMPLE);
    let n = faces.len();
    if n == 0 || k == 0 {
        return Vec::new();
    }
    let dist: Vec<Vec<f32>> = faces
        .iter()
        .map(|a| faces.iter().map(|b| 1.0 - dot(&a.1, &b.1)).collect())
        .collect();
    let cost = |meds: &[usize]| -> f32 {
        (0..n)
            .map(|i| {
                meds.iter()
                    .map(|&m| dist[i][m])
                    .fold(f32::INFINITY, f32::min)
            })
            .sum()
    };
    // BUILD, then SWAP until no swap improves.
    let mut meds: Vec<usize> = Vec::new();
    while meds.len() < k.min(n) {
        let best = (0..n)
            .filter(|c| !meds.contains(c))
            .map(|c| {
                let mut m = meds.clone();
                m.push(c);
                (c, cost(&m))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .expect("a candidate remains");
        meds.push(best.0);
    }
    for _ in 0..10 {
        let current = cost(&meds);
        let mut improved = None;
        'search: for mi in 0..meds.len() {
            for c in (0..n).filter(|c| !meds.contains(c)) {
                let mut m = meds.clone();
                m[mi] = c;
                if cost(&m) < current - 1e-6 {
                    improved = Some(m);
                    break 'search;
                }
            }
        }
        match improved {
            Some(m) => meds = m,
            None => break,
        }
    }
    let mut sizes: Vec<(usize, usize)> = meds.iter().map(|&m| (m, 0)).collect();
    for i in 0..n {
        let (j, _) = meds
            .iter()
            .enumerate()
            .min_by(|a, b| dist[i][*a.1].total_cmp(&dist[i][*b.1]))
            .expect("medoids");
        sizes[j].1 += 1;
    }
    sizes.sort_by(|a, b| b.1.cmp(&a.1).then(faces[a.0].0.cmp(&faces[b.0].0)));
    sizes.into_iter().map(|(m, _)| faces[m].clone()).collect()
}

/// Whether prototypes moved materially: some vector of either set is < 0.98 to all of the other.
pub fn moved(old: &[Vec<f32>], new: &[Vec<f32>]) -> bool {
    let far = |a: &[Vec<f32>], b: &[Vec<f32>]| a.iter().any(|x| b.iter().all(|y| dot(x, y) < 0.98));
    old.is_empty() != new.is_empty() || far(old, new) || far(new, old)
}

/// A new person's first faces from group photos where they are tagged but unplaced (§7.1
/// bootstrap: per picture the most shared candidate, kept only when conclusive).
pub fn bootstrap(pictures: &[Vec<(Uuid, Vec<f32>)>]) -> Option<Vec<Uuid>> {
    let t = thresholds::get();
    if pictures.len() < 3 || pictures.iter().any(Vec::is_empty) {
        return None;
    }
    let others = (pictures.len() - 1) as f32;
    let score = |i: usize, e: &[f32]| -> f32 {
        pictures
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .map(|(_, cands)| {
                cands
                    .iter()
                    .map(|(_, g)| dot(e, g))
                    .fold(f32::NEG_INFINITY, f32::max)
            })
            .sum::<f32>()
            / others
    };
    let mut kept: Vec<&(Uuid, Vec<f32>)> = Vec::new();
    for (i, cands) in pictures.iter().enumerate() {
        let mut scored: Vec<(f32, &(Uuid, Vec<f32>))> =
            cands.iter().map(|c| (score(i, &c.1), c)).collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.0.cmp(&b.1.0)));
        if scored.get(1).is_some_and(|r| scored[0].0 - r.0 < MARGIN) {
            return None;
        }
        kept.push(scored[0].1);
    }
    let coherent = kept.iter().enumerate().all(|(i, a)| {
        kept.iter()
            .skip(i + 1)
            .all(|b| dot(&a.1, &b.1) >= t.sim_same)
    });
    coherent.then(|| kept.iter().map(|(id, _)| *id).collect())
}

/// HDBSCAN (`min_cluster_size` 3) over pool faces; a cluster keeps the faces ≥ `SIM_AUTO` to its
/// medoid and proposes a person when 3 remain. Returns the clusters' faces.
pub fn discover(pool: &[(Uuid, Vec<f32>)]) -> Vec<Vec<(Uuid, Vec<f32>)>> {
    let t = thresholds::get();
    use petal_clustering::{Fit, HDbscan};
    if pool.len() < MIN_CLUSTER_SIZE {
        return Vec::new();
    }
    let dim = pool[0].1.len();
    let Ok(data) = ndarray::Array2::from_shape_vec(
        (pool.len(), dim),
        pool.iter().flat_map(|(_, v)| v.iter().copied()).collect(),
    ) else {
        return Vec::new();
    };
    let mut model = HDbscan {
        min_samples: MIN_CLUSTER_SIZE,
        min_cluster_size: MIN_CLUSTER_SIZE,
        ..Default::default()
    };
    let (clusters, _, _) = model.fit(&data, None);
    // HDBSCAN never returns its root: a pool that is one person is checked whole.
    let clusters: Vec<Vec<usize>> = if clusters.is_empty() {
        vec![(0..pool.len()).collect()]
    } else {
        clusters.into_values().collect()
    };
    let mut out: Vec<Vec<(Uuid, Vec<f32>)>> = clusters
        .into_iter()
        .filter_map(|idx| {
            let members: Vec<(Uuid, Vec<f32>)> = idx.iter().map(|&i| pool[i].clone()).collect();
            let centre = medoids(&members, 1).pop()?;
            let kept: Vec<_> = members
                .into_iter()
                .filter(|(_, v)| dot(v, &centre.1) >= t.sim_auto)
                .collect();
            (kept.len() >= MIN_CLUSTER_SIZE).then_some(kept)
        })
        .collect();
    out.sort_by_key(|c| c.iter().map(|(id, _)| *id).min());
    out
}

/// A person as auto-merge and merge suggestions read it.
#[derive(Debug, Clone)]
pub struct MergeCandidate {
    pub id: Uuid,
    pub unnamed: bool,
    /// Has manual tags: an unnamed one is then neither merged nor merged into, only suggested.
    pub tagged: bool,
    pub prototypes: Vec<Vec<f32>>,
}

/// The best cosine between two people's prototypes.
fn closeness(a: &MergeCandidate, b: &MergeCandidate) -> f32 {
    a.prototypes
        .iter()
        .flat_map(|x| b.prototypes.iter().map(move |y| dot(x, y)))
        .fold(f32::NEG_INFINITY, f32::max)
}

/// Unnamed people whose prototypes come within `SIM_MERGE` of a named person: `(from, into)`,
/// into the nearest. Named people are never merged together.
pub fn merges(people: &[MergeCandidate]) -> Vec<(Uuid, Uuid)> {
    let t = thresholds::get();
    people
        .iter()
        .filter(|u| u.unnamed && !u.tagged)
        .filter_map(|u| {
            people
                .iter()
                .filter(|n| !n.unnamed)
                .map(|n| (n.id, closeness(u, n)))
                .filter(|(_, s)| *s >= t.sim_merge)
                .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
                .map(|(into, _)| (u.id, into))
        })
        .collect()
}

/// Named (or tagged) people within `SIM_MERGE` of each other: suggested only (§7.1), closest first.
pub fn merge_suggestions(people: &[MergeCandidate]) -> Vec<Suggestion> {
    let t = thresholds::get();
    let mut named: Vec<&MergeCandidate> =
        people.iter().filter(|p| !p.unnamed || p.tagged).collect();
    named.sort_by_key(|p| p.id);
    let mut out: Vec<Suggestion> = named
        .iter()
        .enumerate()
        .flat_map(|(i, a)| named[i + 1..].iter().map(move |b| (*a, *b)))
        .filter_map(|(a, b)| {
            let s = closeness(a, b);
            (s >= t.sim_merge).then_some(Suggestion::Merge {
                a: a.id,
                b: b.id,
                similarity: s,
            })
        })
        .collect();
    let sim = |s: &Suggestion| match s {
        Suggestion::Merge { similarity, .. } => *similarity,
        Suggestion::HintConflict { .. } => 0.0,
    };
    out.sort_by(|x, y| sim(y).total_cmp(&sim(x)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use archypix_ml::thresholds::{SIM_AUTO, SIM_PLAUSIBLE};

    /// A unit vector along `axis`, tilted towards `axis + 1` by `t` (cosine to the pure axis falls
    /// as `t` grows).
    fn v(axis: usize, t: f32) -> Vec<f32> {
        let mut x = vec![0.0; 16];
        x[axis] = 1.0;
        x[(axis + 1) % 16] = t;
        let n = dot(&x, &x).sqrt();
        x.iter().map(|a| a / n).collect()
    }

    fn mix(parts: &[(usize, f32)]) -> Vec<f32> {
        let mut x = vec![0.0; 16];
        parts.iter().for_each(|(a, w)| x[*a] = *w);
        let n = dot(&x, &x).sqrt();
        x.iter().map(|a| a / n).collect()
    }

    fn face(e: Vec<f32>) -> Face {
        Face {
            id: Uuid::new_v4(),
            index: 0,
            embedding: e,
            score: 0.9,
            eligible: true,
            bbox: [0.1, 0.1, 0.2, 0.2],
            hint: None,
        }
    }

    struct World {
        m: PeopleModel,
        alice: Uuid,
        bob: Uuid,
        carol: Uuid,
        /// No prototypes.
        dan: Uuid,
    }

    fn world() -> World {
        let (alice, bob, carol, dan) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let persons = HashMap::from([
            (alice, vec![v(0, 0.0)]),
            (bob, vec![v(2, 0.0)]),
            (carol, vec![v(4, 0.0)]),
            (dan, vec![]),
        ]);
        World {
            m: PeopleModel {
                persons,
                ..Default::default()
            },
            alice,
            bob,
            carol,
            dan,
        }
    }

    fn placed(s: &FaceSolution) -> Vec<(Uuid, How, Option<Uuid>)> {
        let mut v: Vec<_> = s
            .members
            .iter()
            .map(|m| (m.group_id, m.how, m.face_id))
            .collect();
        v.sort();
        v
    }

    fn asserted(ids: &[Uuid]) -> Decisions {
        Decisions {
            asserted: ids.iter().copied().collect(),
            ..Default::default()
        }
    }

    #[test]
    fn suggestions_are_ranked_floored_and_capped() {
        let mut w = world();
        // Cosines to alice, bob and carol: likely, only close, under the floor.
        let e = mix(&[(0, 0.6), (2, SIM_PLAUSIBLE - MARGIN / 2.0), (4, 0.1), (9, 0.75)]);
        let all = w.m.suggest(&e, |_| true);
        let ids: Vec<Uuid> = all.iter().map(|s| s.person_id).collect();
        assert_eq!(ids, [w.alice, w.bob], "best first, nothing for carol or dan");
        assert_eq!(all.iter().map(|s| s.likely).collect::<Vec<_>>(), [true, false]);
        assert!((all[0].score - w.m.sim(w.alice, &e).unwrap()).abs() < 1e-6);

        let others = w.m.suggest(&e, |id| id != w.alice);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].person_id, w.bob);
        assert!(w.m.suggest(&v(9, 0.0), |_| true).is_empty(), "a stranger");

        for _ in 0..MAX_FACE_SUGGESTIONS {
            w.m.persons.insert(Uuid::new_v4(), vec![v(0, 0.2)]);
        }
        let capped = w.m.suggest(&v(0, 0.0), |_| true);
        assert_eq!(capped.len(), MAX_FACE_SUGGESTIONS);
        assert_eq!(capped[0].person_id, w.alice, "the exact match stays first");
    }

    #[test]
    fn automatic_placement_and_the_pool() {
        let w = world();
        let (f1, f2) = (face(v(0, 0.1)), face(v(9, 0.0)));
        let s =
            w.m.solve(&[f1.clone(), f2.clone()], &Decisions::default(), &[]);
        assert_eq!(placed(&s), [(w.alice, How::Auto, Some(f1.id))]);
        assert_eq!(
            (s.eligible(), s.free_eligible(), s.pool().collect()),
            (2, 1, vec![f2.id])
        );
        assert!(s.members[0].anchored, "far above SIM_AUTO");
    }

    /// An identity hint lowers its linked person's automatic bar to `SIM_PLAUSIBLE` (§14).
    #[test]
    fn identity_hints_soft_link() {
        let mut w = world();
        let mid = (SIM_PLAUSIBLE + SIM_AUTO) / 2.0;
        let mut f = face(mix(&[(0, mid), (15, (1.0 - mid * mid).sqrt())]));
        assert!(placed(&w.m.solve(&[f.clone()], &Decisions::default(), &[])).is_empty());
        f.hint = Some(HintWho::Identity("@alice:a.test".into()));
        assert!(
            placed(&w.m.solve(&[f.clone()], &Decisions::default(), &[])).is_empty(),
            "nobody carries the identity"
        );
        w.m.identities.insert("@alice:a.test".into(), w.alice);
        let s = w.m.solve(&[f.clone()], &Decisions::default(), &[]);
        assert_eq!(placed(&s), [(w.alice, How::Auto, Some(f.id))]);
        assert!(!s.members[0].anchored, "a hinted placement never feeds prototypes");
        // A name hint links nothing.
        f.hint = Some(HintWho::Name("Alice".into()));
        assert!(placed(&w.m.solve(&[f], &Decisions::default(), &[])).is_empty());
    }

    #[test]
    fn hint_slugs() {
        let id = HintWho::Identity("@alice.b:a.test".into());
        assert_eq!(id.text(), Some("alice.b"));
        let name = HintWho::Name("Élodie Dupont".into());
        assert_eq!(name.text(), Some("Élodie Dupont"));
        assert_eq!(naming_hint(&[id.clone(), id.clone()]), Some(id.clone()));
        assert_eq!(naming_hint(&[id.clone()]), None, "one face is not enough");
        assert_eq!(naming_hint(&[id.clone(), id.clone(), name]), None, "conflicting");
        assert_eq!(naming_hint(&[]), None);
    }

    /// Capacity: on a one-face picture a manually tagged person takes the face from an automatic one.
    #[test]
    fn capacity_manual_beats_automatic() {
        let w = world();
        let f1 = face(mix(&[
            (0, 0.9),
            (2, (SIM_PLAUSIBLE + SIM_AUTO) / 2.0),
            (15, 0.1),
        ]));
        for p in [w.bob, w.dan] {
            let s = w.m.solve(&[f1.clone()], &asserted(&[p]), &[]);
            assert_eq!(
                placed(&s),
                [(p, How::Manual, Some(f1.id))],
                "plausible, or forced (P2)"
            );
        }
        // Capacity forces a known person too, even far from the face (F1, W3).
        let f = face(v(4, 0.0));
        let s = w.m.solve(&[f.clone()], &asserted(&[w.alice]), &[]);
        assert_eq!(placed(&s), [(w.alice, How::Manual, Some(f.id))]);
        // Two free faces for one known, implausible person: face unknown.
        let s = w.m.solve(&[f, face(v(9, 0.0))], &asserted(&[w.alice]), &[]);
        assert!(placed(&s).contains(&(w.alice, How::Manual, None)));
    }

    #[test]
    fn anchoring_has_hysteresis_and_prototypes_move_materially() {
        let w = world();
        let c = SIM_AUTO + MARGIN / 2.0;
        let f1 = face(mix(&[(0, c), (15, (1.0 - c * c).sqrt())]));
        let s = w.m.solve(&[f1.clone()], &Decisions::default(), &[]);
        assert!(!s.members[0].anchored, "below SIM_AUTO + MARGIN");
        let mut prior = s.members[0].clone();
        prior.anchored = true;
        let s = w.m.solve(&[f1.clone()], &Decisions::default(), &[prior]);
        assert!(s.members[0].anchored, "stays anchored in place");
        assert!(!moved(&[v(0, 0.0)], &[v(0, 0.05)]));
        assert!(moved(&[v(0, 0.0)], &[v(0, 0.0), v(6, 0.0)]));
        assert!(moved(&[v(0, 0.0)], &[]));
    }

    /// A new person is placed only when forced: as many free faces as unplaced asserted people.
    #[test]
    fn forced_needs_a_match_of_counts() {
        let w = world();
        let (f1, f2) = (face(v(0, 0.1)), face(v(4, 0.1)));
        let s =
            w.m.solve(&[f1.clone(), f2.clone()], &asserted(&[w.dan]), &[]);
        let mut want = vec![
            (w.alice, How::Auto, Some(f1.id)),
            (w.carol, How::Auto, Some(f2.id)),
            (w.dan, How::Manual, None),
        ];
        want.sort();
        assert_eq!(placed(&s), want, "P6: Dan is face unknown");
    }

    /// An orphaned face (its nearest person rejected) goes to the one asserted person (W1).
    #[test]
    fn orphaned_face_takes_the_asserted_person() {
        let w = world();
        let (f1, f2, f3) = (face(v(0, 0.1)), face(v(9, 0.0)), face(v(11, 0.0)));
        let d = Decisions {
            asserted: HashSet::from([w.dan]),
            rejected: HashSet::from([w.alice]),
            ..Default::default()
        };
        let s = w.m.solve(&[f1.clone(), f2, f3], &d, &[]);
        assert_eq!(placed(&s), [(w.dan, How::Manual, Some(f1.id))]);
    }

    /// A rejected person is never auto-placed: reassign moves the face on, hold keeps it.
    #[test]
    fn removal_reassigns_or_holds() {
        let mut w = world();
        let f1 = face(mix(&[(0, 0.8), (1, 0.6)])); // Alice 0.8, Bob 0.6
        w.m.persons.insert(w.bob, vec![v(1, 0.0)]);
        let d = Decisions {
            rejected: HashSet::from([w.alice]),
            ..Default::default()
        };
        let s = w.m.solve(&[f1.clone()], &d, &[]);
        assert_eq!(placed(&s), [(w.bob, How::Auto, Some(f1.id))], "reassign");
        w.m.pins.insert(f1.id, Pin::Hold);
        let s = w.m.solve(&[f1.clone()], &d, &[]);
        assert!(s.members.is_empty() && s.pool().next().is_none());
        assert_eq!(
            s.free_eligible(),
            1,
            "a held face still makes the picture unmatched"
        );
    }

    #[test]
    fn pins_flags_and_two_manual_people_on_one_face() {
        let w = world();
        let f1 = face(v(0, 0.1));
        let mut m = w.m.clone();
        m.pins.insert(f1.id, Pin::Person(w.alice));
        let s = m.solve(&[f1.clone()], &asserted(&[w.bob]), &[]);
        let mut want = vec![(w.alice, How::Pin, Some(f1.id)), (w.bob, How::Manual, None)];
        want.sort();
        assert_eq!(placed(&s), want, "P3");

        let s = w.m.solve(&[f1.clone()], &asserted(&[w.alice, w.bob]), &[]);
        let mut want = vec![
            (w.alice, How::Manual, Some(f1.id)),
            (w.bob, How::Manual, None),
        ];
        want.sort();
        assert_eq!(placed(&s), want, "P4: the better match is placed");

        let mut m = w.m.clone();
        m.flags.insert(f1.id);
        let s = m.solve(&[f1.clone()], &asserted(&[w.alice]), &[]);
        assert_eq!(placed(&s), [(w.alice, How::Manual, None)], "F3");
        assert_eq!((s.eligible(), s.free_eligible()), (0, 0));

        // A drawn face places its person on no face and leaves the detected ones free.
        let mut d = asserted(&[w.bob]);
        d.drawn = vec![(w.bob, 0.2)];
        let s = w.m.solve(&[f1.clone()], &d, &[]);
        let bob: Vec<_> = s.members.iter().filter(|m| m.group_id == w.bob).collect();
        assert_eq!(bob.len(), 1);
        assert_eq!((bob[0].how, bob[0].face_id, bob[0].anchored), (How::Pin, None, false));
        assert_eq!(s.eligible(), 1, "a drawn face counts no face");
    }

    /// A known asserted person takes the plausible face whose automatic pick is weakest (P5).
    #[test]
    fn asserted_known_person_displaces_the_weakest_automatic_pick() {
        let w = world();
        let (a, b) = (SIM_AUTO + 0.15, (SIM_PLAUSIBLE + SIM_AUTO) / 2.0);
        let f1 = face(mix(&[(0, a), (2, b), (10, (1.0 - a * a - b * b).sqrt())]));
        let f2 = face(mix(&[
            (4, a + 0.15),
            (2, b),
            (11, (1.0 - (a + 0.15).powi(2) - b * b).sqrt()),
        ]));
        let before =
            w.m.solve(&[f1.clone(), f2.clone()], &Decisions::default(), &[]);
        let mut want = vec![
            (w.alice, How::Auto, Some(f1.id)),
            (w.carol, How::Auto, Some(f2.id)),
        ];
        want.sort();
        assert_eq!(placed(&before), want);
        let after =
            w.m.solve(&[f1.clone(), f2.clone()], &asserted(&[w.bob]), &[]);
        let mut want = vec![
            (w.bob, How::Manual, Some(f1.id)),
            (w.carol, How::Auto, Some(f2.id)),
        ];
        want.sort();
        assert_eq!(placed(&after), want, "Alice gone");
    }

    #[test]
    fn ineligible_faces_are_never_automatic() {
        let w = world();
        let mut f1 = face(v(0, 0.1));
        f1.eligible = false;
        let s = w.m.solve(&[f1.clone()], &Decisions::default(), &[]);
        assert!(s.members.is_empty() && s.faces.is_empty());
        let s = w.m.solve(&[f1.clone()], &asserted(&[w.alice]), &[]);
        assert_eq!(placed(&s), [(w.alice, How::Manual, Some(f1.id))]);
    }

    #[test]
    fn face_size_is_the_same_in_every_orientation() {
        let mut f = face(v(0, 0.0));
        assert!((f.size() - 0.2).abs() < 1e-6);
        let [x, y, w, h] = [0.1f32, 0.3, 0.25, 0.0625];
        for bbox in [[x, y, w, h], [1.0 - x - w, y, w, h], [y, x, h, w], [1.0 - y - h, x, h, w]] {
            f.bbox = bbox;
            assert_eq!(f.size(), 0.125);
        }
    }

    #[test]
    fn members_carry_the_size_of_their_face_however_placed() {
        let w = world();
        let (f1, f2) = (face(v(0, 0.1)), face(v(2, 0.1)));
        let mut m = w.m.clone();
        m.pins.insert(f1.id, Pin::Person(w.alice));
        let s = m.solve(&[f1.clone(), f2.clone()], &Decisions::default(), &[]);
        let both = HashMap::from([(w.alice, f1.size()), (w.bob, f2.size())]);
        assert_eq!(s.sizes, both, "pinned, automatic");
        let mut faint = f1.clone();
        faint.eligible = false;
        let s = m.solve(&[faint, f2.clone()], &Decisions::default(), &[]);
        assert_eq!(s.sizes, both, "pinned on an ineligible face");
        let s = w.m.solve(&[f1, f2], &asserted(&[w.alice]), &[]);
        assert_eq!(s.sizes, both, "manual");
        let mut d = asserted(&[w.alice]);
        d.drawn = vec![(w.bob, 0.2)];
        let s = w.m.solve(&[], &d, &[]);
        assert_eq!(s.members.len(), 2);
        assert_eq!(s.sizes, HashMap::from([(w.bob, 0.2)]), "drawn, face unknown");
    }

    #[test]
    fn a_minimum_face_size_is_a_share_of_the_picture() {
        for ok in [0.01, 0.07, 1.0] {
            assert_eq!(validate_min_face_size(ok), Ok(ok));
        }
        for bad in [0.0, -0.1, 1.01, f64::NAN, f64::INFINITY] {
            assert!(validate_min_face_size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn assign_maximises_cardinality_then_weight() {
        let w = vec![vec![Some(0.9), Some(0.8)], vec![Some(0.85), None]];
        assert_eq!(assign(&w), [Some(1), Some(0)]);
        let tall = vec![vec![Some(0.1)], vec![Some(0.9)], vec![None]];
        assert_eq!(assign(&tall), [None, Some(0), None]);
        assert_eq!(assign(&[vec![None]]), [None]);
    }

    #[test]
    fn medoids_take_the_main_cluster_first() {
        let mut faces: Vec<(Uuid, Vec<f32>)> = (0..5)
            .map(|i| (Uuid::new_v4(), v(0, 0.02 * i as f32)))
            .collect();
        faces.extend((0..2).map(|i| (Uuid::new_v4(), v(6, 0.02 * i as f32))));
        let m = medoids(&faces, 2);
        assert_eq!(m.len(), 2);
        assert!(dot(&m[0].1, &v(0, 0.0)) > 0.99, "the larger cluster first");
        assert!(dot(&m[1].1, &v(6, 0.0)) > 0.99);
        assert_eq!(medoids(&faces[..1], 4).len(), 1);
    }

    #[test]
    fn bootstrap_finds_the_shared_face() {
        let bob = |t: f32| (Uuid::new_v4(), v(3, t));
        let other = |axis: usize| (Uuid::new_v4(), v(axis, 0.0));
        let pics = vec![
            vec![bob(0.0), other(7)],
            vec![other(9), bob(0.05)],
            vec![bob(0.1), other(11), other(13)],
        ];
        let kept = bootstrap(&pics).expect("conclusive");
        assert_eq!(kept, [pics[0][0].0, pics[1][1].0, pics[2][0].0]);
        assert!(bootstrap(&pics[..2]).is_none(), "needs 3 pictures");
        // Two equally shared faces: inconclusive.
        let twins = vec![
            vec![bob(0.0), other(7)],
            vec![bob(0.0), other(7)],
            vec![bob(0.0), other(7)],
        ];
        assert!(bootstrap(&twins).is_none());
    }

    #[test]
    fn discovery_clusters_the_pool() {
        let mut pool: Vec<(Uuid, Vec<f32>)> = (0..4)
            .map(|i| (Uuid::new_v4(), v(0, 0.01 * i as f32)))
            .collect();
        pool.extend((0..3).map(|i| (Uuid::new_v4(), v(8, 0.01 * i as f32))));
        pool.push((Uuid::new_v4(), v(12, 0.0)));
        let clusters = discover(&pool);
        let mut sizes: Vec<usize> = clusters.iter().map(Vec::len).collect();
        sizes.sort();
        assert_eq!(sizes, [3, 4]);
    }

    #[test]
    fn only_unnamed_people_merge_into_named_ones() {
        let c = |unnamed, axis, t| MergeCandidate {
            id: Uuid::new_v4(),
            unnamed,
            tagged: false,
            prototypes: vec![v(axis, t)],
        };
        let (alice, bob, person7, stranger) = (
            c(false, 0, 0.0),
            c(false, 5, 0.0),
            c(true, 0, 0.1),
            c(true, 9, 0.0),
        );
        let m = merges(&[alice.clone(), bob, person7.clone(), stranger]);
        assert_eq!(m, [(person7.id, alice.id)]);
        // A tagged unnamed person is neither merged nor merged into: the unnamed one goes to Alice.
        let tagged = MergeCandidate {
            tagged: true,
            ..c(true, 0, 0.05)
        };
        let m = merges(&[alice.clone(), tagged.clone(), person7.clone()]);
        assert_eq!(m, [(person7.id, alice.id)]);
        assert!(merges(&[tagged, person7]).is_empty(), "no named target");
    }

    /// Two close named people are only suggested; unnamed ones are auto-merge's (§7.1).
    #[test]
    fn named_pairs_are_suggested() {
        let c = |unnamed, axis, t| MergeCandidate {
            id: Uuid::new_v4(),
            unnamed,
            tagged: false,
            prototypes: vec![v(axis, t)],
        };
        let (alice, alice2, bob, person7) = (
            c(false, 0, 0.0),
            c(false, 0, 0.1),
            c(false, 5, 0.0),
            c(true, 0, 0.05),
        );
        let s = merge_suggestions(&[alice.clone(), alice2.clone(), bob, person7]);
        let [Suggestion::Merge { a, b, similarity }] = s.as_slice() else {
            panic!("one pair: {s:?}");
        };
        let mut pair = [alice.id, alice2.id];
        pair.sort();
        assert_eq!([*a, *b], pair);
        assert!(*similarity >= thresholds::get().sim_merge);
        assert_eq!(s[0].key(), format!("merge:{}:{}", pair[0], pair[1]));
        assert_eq!(Suggestion::key_groups(&s[0].key()), pair);
    }

    #[test]
    fn conflicting_hints_are_counted() {
        let id = HintWho::Identity("@alice:a.test".into());
        let name = HintWho::Name("Bob".into());
        assert_eq!(
            hint_conflict(&[id.clone(), id.clone()]),
            None,
            "agreeing hints"
        );
        let c = hint_conflict(&[name.clone(), id.clone(), id.clone()]).unwrap();
        assert_eq!(c[0], HintCount { hint: id, count: 2 });
        assert_eq!(
            c[1],
            HintCount {
                hint: name,
                count: 1
            }
        );
        let s = Suggestion::HintConflict {
            group: Uuid::nil(),
            hints: c,
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["kind"], "hint_conflict");
        assert_eq!(
            json["hints"][0],
            serde_json::json!({"identity": "@alice:a.test", "count": 2})
        );
        assert_eq!(serde_json::from_value::<Suggestion>(json).unwrap(), s);
    }

    #[test]
    fn settings_and_identity_validate() {
        let s = PeopleSettings::parse(
            &serde_json::json!({"categories": ["Family", "Others", "Family"]}),
        )
        .unwrap();
        assert_eq!(s.labels(), ["Family", "Others"]);
        assert!(PeopleSettings::parse(&serde_json::json!({"nope": 1})).is_err());
        assert!(parse_identity("@bob:example.org").is_ok());
        assert!(parse_identity("bob@example.org").is_err());
        let data = PersonData {
            prototypes: vec![Prototype {
                face: Uuid::nil(),
                vector: vec![0.5; 4],
            }],
            ..Default::default()
        };
        let back: PersonData =
            serde_json::from_value(serde_json::to_value(&data).unwrap()).unwrap();
        assert_eq!(back, data);
        assert_eq!(data.public()["prototypes"], 1);
    }
}
