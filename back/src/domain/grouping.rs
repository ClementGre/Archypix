//! Grouping models and their trees (feature 40 §7–§10): the group tree, decisions as the solver
//! reads them, the `grouping` service config, and the projection of members into tags. Pure.

pub mod concepts;
pub mod people;
pub mod timeline;

use crate::domain::tag::{Tag, TagPath, TagSource};
use crate::domain::tag_metadata::validate_display_name;
use chrono::NaiveDateTime;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[sqlx(type_name = "grouping_kind", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum GroupingKind {
    People,
    Concepts,
    Timeline,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct GroupingModel {
    pub id: Uuid,
    pub user_id: Uuid,
    pub kind: GroupingKind,
    pub name: String,
    /// Scope gates (ltree[] as text[]).
    pub requires: Vec<String>,
    pub excludes: Vec<String>,
    pub settings: Value,
    /// Written by the model routine only (people: [`people::ModelState`]).
    #[serde(skip)]
    pub state: Value,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ModelGroup {
    pub id: Uuid,
    pub model_id: Uuid,
    pub slug: String,
    pub parent_id: Option<Uuid>,
    pub hidden: bool,
    pub merged_into: Option<Uuid>,
    pub member_count: i32,
    pub cover_picture_id: Option<Uuid>,
    pub cover_focus: Option<Vec<f32>>,
    /// Kind-specific fields (concepts: [`concepts::ConceptData`]).
    pub data: Value,
    pub created_at: NaiveDateTime,
    pub updated_at: NaiveDateTime,
}

/// How a derived member was placed (§2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Pin,
    Manual,
    Auto,
}

impl How {
    pub fn as_str(self) -> &'static str {
        match self {
            How::Pin => "pin",
            How::Manual => "manual",
            How::Auto => "auto",
        }
    }

    pub fn parse(s: &str) -> Option<How> {
        match s {
            "pin" => Some(How::Pin),
            "manual" => Some(How::Manual),
            "auto" => Some(How::Auto),
            _ => None,
        }
    }
}

/// One solver result for a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub group_id: Uuid,
    pub how: How,
    pub score: Option<f32>,
    /// People: the face it is placed on (`None`: face unknown).
    pub face_id: Option<Uuid>,
    /// People: the placement feeds the person's prototypes (§7.1).
    pub anchored: bool,
}

impl Member {
    pub fn new(group_id: Uuid, how: How, score: Option<f32>) -> Self {
        Self {
            group_id,
            how,
            score,
            face_id: None,
            anchored: false,
        }
    }

    /// What the tags and the face API show (score and anchoring aside).
    pub fn placement(&self) -> (Uuid, How, Option<Uuid>) {
        (self.group_id, self.how, self.face_id)
    }
}

/// Dot product (cosine of unit vectors).
pub(crate) fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// serde for vectors in `model_groups.data`: base64 of little-endian `f32`s.
pub mod b64_f32 {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(v: &[f32], s: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f32>, D::Error> {
        let bytes = STANDARD
            .decode(String::deserialize(d)?)
            .map_err(D::Error::custom)?;
        if bytes.len() % 4 != 0 {
            return Err(D::Error::custom("not a whole number of f32"));
        }
        Ok(bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }
}

/// Validate a group slug: one tag label.
pub fn parse_slug(raw: &str) -> Result<String, String> {
    let slug = raw.trim();
    if slug.contains('.') {
        return Err(format!("slug {slug:?} must be a single tag label"));
    }
    TagPath::parse(slug, false).map(|p| p.as_ltree().to_string())
}

/// The label a name slugifies to, accents stripped (`Élodie` → `Elodie`); `None` when nothing is
/// left. Capped well under the ltree label limit.
pub fn name_slug(name: &str) -> Option<String> {
    let plain: String = name.nfd().filter(|c| !is_combining_mark(*c)).collect();
    let slug = TagPath::slugify_label(&plain);
    let slug: String = slug.chars().take(MAX_NAME_LABEL).collect();
    let slug = slug.trim_end_matches('_');
    (slug != "untitled" || name.trim().eq_ignore_ascii_case("untitled")).then(|| slug.to_string())
}

const MAX_NAME_LABEL: usize = 100;

/// The label of a group named `name` (§10.4): its [`name_slug`] (else `Someone`), suffixed `_2`,
/// `_3`… while `taken`, with `name` as its display name when the label differs. `Err` on a name
/// that is no valid display name.
pub fn name_label(
    name: &str,
    taken: impl Fn(&str) -> bool,
) -> Result<(String, Option<String>), String> {
    let name = validate_display_name(name)?;
    let base = name_slug(&name).unwrap_or_else(|| "Someone".into());
    let label = std::iter::once(base.clone())
        .chain((2..).map(|n| format!("{base}_{n}")))
        .find(|l| !taken(l))
        .expect("an unbounded sequence");
    let display = (label != name).then_some(name);
    Ok((label, display))
}

// ── The group tree ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct GroupNode {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub slug: String,
    pub hidden: bool,
    pub member_count: i32,
    /// People: `data.category` as stored.
    pub category: Option<String>,
    /// People: auto-named (`Person_N`).
    pub unnamed: bool,
    /// Timeline: what layouts and `select` read.
    pub timeline: Option<timeline::TimelineNode>,
}

impl From<&ModelGroup> for GroupNode {
    fn from(g: &ModelGroup) -> Self {
        Self {
            id: g.id,
            parent_id: g.parent_id,
            slug: g.slug.clone(),
            hidden: g.hidden,
            member_count: g.member_count,
            category: g
                .data
                .get("category")
                .and_then(Value::as_str)
                .map(str::to_string),
            unnamed: g
                .data
                .get("unnamed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            timeline: timeline::TimelineData::read(&g.data).map(|d| d.node()),
        }
    }
}

/// A model's live (unmerged) groups as a tree.
#[derive(Debug, Clone, Default)]
pub struct Groups {
    nodes: Vec<GroupNode>,
    index: HashMap<Uuid, usize>,
    /// People: the category labels, the default one last (the `by_category` layout level).
    categories: Vec<String>,
    /// Timeline: labels resolve wherever they sit, and `abroad_only` compares with the country of
    /// the largest zone.
    timeline: bool,
    main_country: Option<String>,
}

/// A label naming no group, seeded by the routine (§7), with the layout level it was under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seed {
    pub slug: String,
    pub category: Option<String>,
}

/// What a label path under a primary root names (§9.1).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Resolution {
    /// The deepest group the labels walk to; a deeper suffix is a free subtag.
    pub group: Option<Uuid>,
    /// A first label (below the layout levels) naming no group.
    pub seed: Option<Seed>,
}

impl Groups {
    pub fn new(nodes: Vec<GroupNode>) -> Self {
        let index = nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
        Self {
            nodes,
            index,
            categories: Vec::new(),
            timeline: false,
            main_country: None,
        }
    }

    /// The live groups of `model` (rows from `list_groups`), with its layout levels.
    pub fn from_rows(model: &GroupingModel, rows: &[ModelGroup]) -> Self {
        let mut g = Self::new(rows.iter().map(GroupNode::from).collect());
        match model.kind {
            GroupingKind::People => {
                g.categories = people::PeopleSettings::read(&model.settings).labels();
            }
            GroupingKind::Timeline => {
                g.timeline = true;
                g.main_country = g
                    .nodes
                    .iter()
                    .filter_map(|n| Some((n, n.timeline.as_ref()?)))
                    .filter(|(_, t)| t.kind == timeline::Kind::Zone)
                    .max_by_key(|(n, _)| n.member_count)
                    .and_then(|(_, t)| t.country_code.clone());
            }
            GroupingKind::Concepts => {}
        }
        g
    }

    pub fn is_timeline(&self) -> bool {
        self.timeline
    }

    /// Timeline: the country `abroad_only` compares with (the zone with the most members).
    pub fn main_country(&self) -> Option<&str> {
        self.main_country.as_deref()
    }

    /// Timeline: the group a label names (slugs are unique model-wide).
    pub fn by_slug(&self, label: &str) -> Option<&GroupNode> {
        self.nodes.iter().find(|n| n.slug == label)
    }

    /// Timeline: a derived layout level's label (a year, or a group's country or region).
    fn is_timeline_level(&self, label: &str) -> bool {
        label.len() == 4 && label.bytes().all(|b| b.is_ascii_digit())
            || self.nodes.iter().filter_map(|n| n.timeline.as_ref()).any(|t| {
                [&t.country, &t.region]
                    .into_iter()
                    .flatten()
                    .any(|v| TagPath::slugify_label(v) == label)
            })
    }

    /// Timeline: the last label naming a group, else the first label that is no derived level
    /// seeds an event (§9.1).
    fn resolve_timeline(&self, labels: &[&str]) -> Resolution {
        if let Some(g) = labels.iter().rev().find_map(|l| self.by_slug(l)) {
            return Resolution {
                group: Some(g.id),
                seed: None,
            };
        }
        Resolution {
            group: None,
            seed: labels
                .iter()
                .find(|l| !self.is_timeline_level(l))
                .map(|l| Seed {
                    slug: l.to_string(),
                    category: None,
                }),
        }
    }

    /// People: a category label (a layout level, not a group).
    pub fn is_level(&self, label: &str) -> bool {
        self.categories.iter().any(|c| c == label)
    }

    /// People: the node's category, the default one when unset or unknown.
    pub fn category<'a>(&'a self, n: &'a GroupNode) -> Option<&'a str> {
        let default = self.categories.last()?;
        Some(
            n.category
                .as_deref()
                .filter(|c| self.is_level(c))
                .unwrap_or(default),
        )
    }

    /// People: `category` as stored on a group (`None` for the default one).
    pub fn stored_category(&self, label: &str) -> Option<String> {
        (self.categories.last().map(String::as_str) != Some(label)).then(|| label.to_string())
    }

    pub fn get(&self, id: Uuid) -> Option<&GroupNode> {
        self.index.get(&id).map(|&i| &self.nodes[i])
    }

    pub fn iter(&self) -> impl Iterator<Item = &GroupNode> {
        self.nodes.iter()
    }

    pub fn children(&self, parent: Option<Uuid>) -> impl Iterator<Item = &GroupNode> {
        self.nodes.iter().filter(move |n| n.parent_id == parent)
    }

    pub fn child(&self, parent: Option<Uuid>, slug: &str) -> Option<&GroupNode> {
        self.children(parent).find(|n| n.slug == slug)
    }

    /// `id`'s chain from the top group down to itself.
    pub fn chain(&self, id: Uuid) -> Vec<&GroupNode> {
        let mut out = Vec::new();
        let mut cur = self.get(id);
        while let Some(n) = cur {
            out.push(n);
            cur = n.parent_id.and_then(|p| self.get(p));
        }
        out.reverse();
        out
    }

    pub fn is_under_or_self(&self, id: Uuid, ancestor: Uuid) -> bool {
        self.chain(id).iter().any(|n| n.id == ancestor)
    }

    /// The labels of `id` below the tree root (the concept tree is the layout).
    pub fn labels(&self, id: Uuid) -> Vec<&str> {
        self.chain(id)
            .into_iter()
            .map(|n| n.slug.as_str())
            .collect()
    }

    /// Walk `labels` down the tree (§9.1): the deepest matching group, or a seed when even the first
    /// label names nothing. A first label that is a layout level (and no group) is skipped, so
    /// stale paths from another layout still assert by label (§10.1).
    pub fn resolve(&self, labels: &[&str]) -> Resolution {
        let Some(first) = labels.first() else {
            return Resolution::default();
        };
        if self.child(None, first).is_none() && self.is_level(first) {
            let mut r = self.resolve(&labels[1..]);
            if let Some(s) = r.seed.as_mut() {
                s.category = self.stored_category(first);
            }
            return r;
        }
        let mut group = None;
        for label in labels {
            match self.child(group, label) {
                Some(n) => group = Some(n.id),
                None => break,
            }
        }
        let seed = group.is_none().then(|| Seed {
            slug: first.to_string(),
            category: None,
        });
        Resolution { group, seed }
    }
}

/// A picture's decisions for one model: groups asserted by manual tags (closed over ancestors,
/// since a tag implies its ancestors), rejections, and labels awaiting a seeded group.
#[derive(Debug, Clone, Default)]
pub struct Decisions {
    pub asserted: HashSet<Uuid>,
    /// The group of the newest manual tag naming one (`manual` comes oldest first).
    pub last: Option<Uuid>,
    pub rejected: HashSet<Uuid>,
    pub seeds: Vec<Seed>,
    /// People: persons on a user-drawn face of the picture (§10.5), placed without a face.
    pub drawn: Vec<Uuid>,
}

impl Decisions {
    /// Read the manual tags under the primary `root` (§9.1). Without a primary, no tag decides.
    pub fn read(
        groups: &Groups,
        primary: Option<&GroupingConfig>,
        manual: &[TagPath],
        rejected: HashSet<Uuid>,
    ) -> Self {
        let mut d = Decisions {
            rejected,
            ..Default::default()
        };
        let Some(cfg) = primary else { return d };
        for tag in manual {
            let Some(r) = cfg.resolve(groups, tag) else {
                continue;
            };
            if let Some(g) = r.group {
                d.asserted.extend(groups.chain(g).iter().map(|n| n.id));
                d.last = Some(g);
            }
            if let Some(seed) = r.seed {
                if !d.seeds.iter().any(|s| s.slug == seed.slug) {
                    d.seeds.push(seed);
                }
            }
        }
        // A manual tag beats a rejection of the same group.
        d.rejected.retain(|g| !d.asserted.contains(g));
        d
    }
}

/// Whether the picture's solution differs from the derived cache (§3 inv. 8): placements, or a
/// label still waiting for its group.
pub fn differs(solution: &[Member], derived: &[Member], seeds: &[Seed]) -> bool {
    if !seeds.is_empty() || solution.len() != derived.len() {
        return true;
    }
    solution
        .iter()
        .any(|m| !derived.iter().any(|d| d.placement() == m.placement()))
}

// ── The `grouping` service config (§8) ────────────────────────────────────────────

/// Which groups a tree shows.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Select {
    /// Non-empty ⇒ only these groups (hidden ones included).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude: Vec<Uuid>,
    /// Concepts: the tree shows this concept's subtree, the concept itself at the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtree: Option<Uuid>,
    /// People: only persons of these categories.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    /// Timeline: only these kinds (series go with events).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<SelectKind>,
    /// Timeline: events (and series) spanning at least this many days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_days: Option<u32>,
    /// Timeline: only groups in another country than the largest zone's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub abroad_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectKind {
    Events,
    Zones,
}

/// A timeline tree's nesting level above the group (§8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutLevel {
    Country,
    Region,
    Year,
    Series,
}

/// What a timeline tree tags: each event, or a whole series as one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Leaf {
    #[default]
    Event,
    Series,
}

impl Leaf {
    fn is_event(&self) -> bool {
        *self == Leaf::Event
    }
}

/// People: a picture's eligible, unflagged face count must lie in `[min, max]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaceRange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

impl FaceRange {
    pub fn contains(&self, n: usize) -> bool {
        self.min.is_none_or(|m| n >= m as usize) && self.max.is_none_or(|m| n <= m as usize)
    }
}

fn default_true() -> bool {
    true
}

fn default_min_group_size() -> i32 {
    1
}

/// `service_type = "grouping"` config. `primary` is resolved on save (on for a model's first tree).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupingConfig {
    pub model_id: Uuid,
    #[serde(default)]
    pub primary: Option<bool>,
    pub root: String,
    /// Slug of the bucket for in-scope pictures with nothing under the root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmatched: Option<String>,
    #[serde(default = "default_true")]
    pub unnamed: bool,
    #[serde(default = "default_min_group_size")]
    pub min_group_size: i32,
    #[serde(default)]
    pub select: Select,
    /// People: nest persons under their category (`People.Family.Alice`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_category: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faces_per_picture: Option<FaceRange>,
    /// People views: smaller faces are ignored unless the user placed someone on them (feature 44).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_face_size: Option<f64>,
    /// Timeline: nesting levels above the group, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layout: Vec<LayoutLevel>,
    #[serde(default, skip_serializing_if = "Leaf::is_event")]
    pub leaf: Leaf,
}

impl GroupingConfig {
    /// The kind-independent checks (§8); ownership, overlap and primary uniqueness need the DB.
    pub fn validate(mut self) -> Result<Self, String> {
        self.root = TagPath::parse(&self.root, false)?.as_ltree().to_string();
        self.unmatched = self.unmatched.as_deref().map(parse_slug).transpose()?;
        if self.min_group_size < 1 {
            return Err("min_group_size must be ≥ 1".into());
        }
        if let Some(FaceRange {
            min: Some(a),
            max: Some(b),
        }) = self.faces_per_picture
        {
            if a > b {
                return Err("faces_per_picture: min must be ≤ max".into());
            }
        }
        self.min_face_size
            .map(people::validate_min_face_size)
            .transpose()?;
        self.select.categories = self
            .select
            .categories
            .iter()
            .map(|c| parse_slug(c))
            .collect::<Result<_, _>>()?;
        let levels: HashSet<LayoutLevel> = self.layout.iter().copied().collect();
        if levels.len() != self.layout.len() {
            return Err("layout levels must be distinct".into());
        }
        Ok(self)
    }

    /// The options only a `timeline` tree takes (§8), by name.
    pub fn timeline_options(&self) -> Vec<&'static str> {
        let s = &self.select;
        [
            (!self.layout.is_empty(), "layout"),
            (!self.leaf.is_event(), "leaf"),
            (!s.kinds.is_empty(), "select.kinds"),
            (s.min_days.is_some(), "select.min_days"),
            (s.abroad_only, "select.abroad_only"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect()
    }

    /// The options only a `people` tree takes (§8), by name.
    pub fn people_options(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.by_category {
            out.push("by_category");
        }
        if self.faces_per_picture.is_some() {
            out.push("faces_per_picture");
        }
        if self.min_face_size.is_some() {
            out.push("min_face_size");
        }
        if !self.select.categories.is_empty() {
            out.push("select.categories");
        }
        out
    }

    /// A `root.<category>` path of a `by_category` tree: a derived level, not a group (§8).
    pub fn is_level_path(&self, groups: &Groups, path: &TagPath) -> bool {
        if groups.is_timeline() {
            return path.labels_under(&self.root_path()).is_some_and(|l| {
                !l.is_empty()
                    && l.len() <= self.layout.len()
                    && l.iter().all(|x| groups.by_slug(x).is_none() && groups.is_timeline_level(x))
            });
        }
        self.by_category
            && path.labels_under(&self.root_path()).is_some_and(|l| {
                l.len() == 1 && groups.child(None, l[0]).is_none() && groups.is_level(l[0])
            })
    }

    pub fn is_primary(&self) -> bool {
        self.primary.unwrap_or(false)
    }

    /// A primary shows every group (§8): its filtering options are cleared. `select.subtree` is
    /// layout (it roots the paths), so it stays.
    pub fn without_filters(self) -> Self {
        Self {
            unnamed: true,
            min_group_size: default_min_group_size(),
            select: Select {
                subtree: self.select.subtree,
                ..Select::default()
            },
            faces_per_picture: None,
            min_face_size: None,
            ..self
        }
    }

    pub fn root_path(&self) -> TagPath {
        TagPath::from_ltree(self.root.as_str())
    }

    /// The `unmatched` bucket's path.
    pub fn unmatched_path(&self) -> Option<TagPath> {
        self.unmatched
            .as_deref()
            .map(|u| self.root_path().join([u]))
    }

    /// What `tag` names in this tree (§9.1); `None` when it is not under the root.
    pub fn resolve(&self, groups: &Groups, tag: &TagPath) -> Option<Resolution> {
        let labels = tag.labels_under(&self.root_path())?;
        if self.unmatched.is_some() && labels.first().copied() == self.unmatched.as_deref() {
            return Some(Resolution::default());
        }
        if groups.is_timeline() {
            return Some(groups.resolve_timeline(&labels));
        }
        Some(match self.select.subtree {
            Some(sub) => {
                let mut full = groups.labels(sub);
                full.extend(labels);
                let mut r = groups.resolve(&full);
                // Seeding only happens at the model's top level.
                r.seed = None;
                if r.group.is_none_or(|g| !groups.is_under_or_self(g, sub)) {
                    r.group = None;
                }
                r
            }
            None => groups.resolve(&labels),
        })
    }

    fn shows(&self, groups: &Groups, node: &GroupNode) -> bool {
        let s = &self.select;
        if !s.include.is_empty() {
            if !s.include.contains(&node.id) {
                return false;
            }
        } else if node.hidden {
            return false;
        }
        if s.exclude.contains(&node.id) {
            return false;
        }
        if let Some(sub) = s.subtree {
            if !groups.is_under_or_self(node.id, sub) {
                return false;
            }
        }
        if !self.unnamed && node.unnamed && !s.include.contains(&node.id) {
            return false;
        }
        if let Some(t) = &node.timeline {
            let kind = match t.kind {
                timeline::Kind::Zone => SelectKind::Zones,
                _ => SelectKind::Events,
            };
            if !s.kinds.is_empty() && !s.kinds.contains(&kind) {
                return false;
            }
            if s.min_days.is_some_and(|m| t.kind != timeline::Kind::Zone && t.days < m) {
                return false;
            }
            if s.abroad_only
                && (t.country_code.is_none() || t.country_code == groups.main_country)
            {
                return false;
            }
        }
        if !s.categories.is_empty()
            && !groups
                .category(node)
                .is_some_and(|c| s.categories.iter().any(|x| x == c))
        {
            return false;
        }
        // With the default size there is nothing to wait for (the count trails the routine).
        self.min_group_size <= 1 || node.member_count >= self.min_group_size
    }

    /// The tree's path of a group, relative to `select.subtree` when set.
    pub fn group_path(&self, groups: &Groups, id: Uuid) -> Option<TagPath> {
        if let Some(t) = groups.get(id)?.timeline.as_ref() {
            return Some(self.timeline_path(groups, id, t));
        }
        let chain = groups.chain(id);
        let skip = match self.select.subtree {
            Some(sub) => chain.iter().position(|n| n.id == sub)? + 1,
            None => 0,
        };
        let level = self
            .by_category
            .then(|| groups.category(chain.first()?))
            .flatten();
        Some(
            self.root_path().join(
                level
                    .into_iter()
                    .chain(chain[skip..].iter().map(|n| n.slug.as_str())),
            ),
        )
    }

    /// Timeline: root, the layout levels that apply (a series level only for an event in one, no
    /// year for a zone, an unknown place skips its levels), then the group.
    fn timeline_path(&self, groups: &Groups, id: Uuid, t: &timeline::TimelineNode) -> TagPath {
        let node = groups.get(id).expect("checked");
        let levels: Vec<String> = self
            .layout
            .iter()
            .filter_map(|l| match l {
                LayoutLevel::Country => t.country.as_deref().map(TagPath::slugify_label),
                LayoutLevel::Region => t.region.as_deref().map(TagPath::slugify_label),
                LayoutLevel::Year => t
                    .year
                    .filter(|_| t.kind != timeline::Kind::Zone)
                    .map(|y| y.to_string()),
                LayoutLevel::Series => node
                    .parent_id
                    .filter(|_| t.kind == timeline::Kind::Event)
                    .and_then(|p| groups.get(p))
                    .map(|p| p.slug.clone()),
            })
            .collect();
        self.root_path()
            .join(levels.iter().map(String::as_str).chain([node.slug.as_str()]))
    }

    /// Timeline: `leaf: series` tags a series in place of its events; else series are levels.
    fn emits(&self, node: &GroupNode) -> bool {
        match node.timeline.as_ref().map(|t| t.kind) {
            Some(timeline::Kind::Series) => self.leaf == Leaf::Series,
            Some(timeline::Kind::Event) => self.leaf == Leaf::Event || node.parent_id.is_none(),
            _ => true,
        }
    }

    /// Tags this tree emits for a picture's members (§9 step 3). The `unmatched` bucket needs
    /// `unmatched_due` (concepts: analysed; people: and an eligible free face) and no gating tag
    /// under the root.
    pub fn project(
        &self,
        groups: &Groups,
        members: &[Member],
        gating: &[TagPath],
        unmatched_due: bool,
    ) -> Vec<TagPath> {
        let mut out: Vec<TagPath> = members
            .iter()
            .filter_map(|m| groups.get(m.group_id))
            .filter(|n| self.emits(n) && self.shows(groups, n))
            .filter_map(|n| self.group_path(groups, n.id))
            .collect();
        if out.is_empty() && unmatched_due {
            let root = self.root_path();
            if let Some(bucket) = self.unmatched_path() {
                if !gating.iter().any(|t| root.is_ancestor_or_self(t)) {
                    out.push(bucket);
                }
            }
        }
        TagPath::fold_deepest(out)
    }
}

/// Which grouping rows a user may remove (§10.3): those of primary trees, except their `unmatched`
/// buckets. Every other non-manual row is locked.
#[derive(Debug, Clone, Default)]
pub struct Removability {
    pub primary_services: Vec<Uuid>,
    pub locked_paths: Vec<String>,
}

impl Removability {
    /// The Rust twin of `repository::tag::push_removable`.
    pub fn allows(&self, tag: &Tag) -> bool {
        match tag.source {
            TagSource::Manual => true,
            TagSource::Grouping => {
                let path = TagPath::from_ltree(tag.tag_path.as_str());
                tag.source_id
                    .is_some_and(|s| self.primary_services.contains(&s))
                    && !self
                        .locked_paths
                        .iter()
                        .any(|l| TagPath::from_ltree(l.as_str()).is_ancestor_or_self(&path))
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: Uuid, parent: Option<Uuid>, slug: &str) -> GroupNode {
        GroupNode {
            id,
            parent_id: parent,
            slug: slug.into(),
            ..Default::default()
        }
    }

    fn tree() -> (Groups, Uuid, Uuid) {
        let (doc, receipt) = (Uuid::new_v4(), Uuid::new_v4());
        let groups = Groups::new(vec![
            node(doc, None, "Document"),
            node(receipt, Some(doc), "Receipt"),
        ]);
        (groups, doc, receipt)
    }

    fn cfg(root: &str) -> GroupingConfig {
        serde_json::from_value(serde_json::json!({"model_id": Uuid::nil(), "root": root})).unwrap()
    }

    fn tags(items: &[&str]) -> Vec<TagPath> {
        items.iter().map(|s| TagPath::from_ltree(*s)).collect()
    }

    fn auto(id: Uuid) -> Member {
        Member::new(id, How::Auto, None)
    }

    #[test]
    fn resolve_walks_to_the_deepest_group_and_seeds_unknown_tops() {
        let (g, doc, receipt) = tree();
        assert_eq!(
            g.resolve(&["Document", "Receipt", "2024"]).group,
            Some(receipt)
        );
        assert_eq!(g.resolve(&["Document", "Invoice"]).group, Some(doc));
        let r = g.resolve(&["Van", "Red"]);
        assert_eq!(
            (r.group, r.seed.map(|s| s.slug)),
            (None, Some("Van".to_string()))
        );
    }

    #[test]
    fn decisions_close_over_ancestors_and_beat_rejections() {
        let (g, doc, receipt) = tree();
        let mut c = cfg("Kinds");
        c.unmatched = Some("Other".into());
        let manual = tags(&[
            "Kinds.Document.Receipt",
            "Kinds.Van",
            "Kinds.Other.X",
            "Elsewhere",
        ]);
        let d = Decisions::read(&g, Some(&c), &manual, HashSet::from([doc]));
        assert_eq!(d.asserted, HashSet::from([doc, receipt]));
        assert!(d.rejected.is_empty());
        assert_eq!(
            d.seeds,
            [Seed {
                slug: "Van".into(),
                category: None
            }]
        );
        assert!(
            Decisions::read(&g, None, &manual, HashSet::new())
                .asserted
                .is_empty()
        );
    }

    #[test]
    fn project_applies_select_hidden_and_unmatched() {
        let (mut g, doc, receipt) = tree();
        let mut c = cfg("Kinds");
        c.unmatched = Some("Other".into());
        assert_eq!(
            c.project(&g, &[auto(doc), auto(receipt)], &[], true),
            tags(&["Kinds.Document.Receipt"])
        );
        assert_eq!(c.project(&g, &[], &[], true), tags(&["Kinds.Other"]));
        assert!(c.project(&g, &[], &[], false).is_empty(), "not due");
        // A tag under the root from any source suppresses the bucket.
        assert!(c.project(&g, &[], &tags(&["Kinds.Mine"]), true).is_empty());

        let mut sub = cfg("Documents");
        sub.select.subtree = Some(doc);
        assert_eq!(
            sub.project(&g, &[auto(doc), auto(receipt)], &[], true),
            tags(&["Documents.Receipt"])
        );

        g.nodes[1].hidden = true;
        g = Groups::new(g.nodes);
        assert_eq!(
            c.project(&g, &[auto(doc), auto(receipt)], &[], true),
            tags(&["Kinds.Document"])
        );
        c.select.include = vec![receipt];
        assert_eq!(
            c.project(&g, &[auto(doc), auto(receipt)], &[], true),
            tags(&["Kinds.Document.Receipt"])
        );
    }

    #[test]
    fn min_group_size_reads_member_counts() {
        let (mut g, doc, _) = tree();
        let mut c = cfg("Kinds");
        c.min_group_size = 2;
        let m = [auto(doc)];
        assert!(c.project(&g, &m, &[], true).is_empty());
        g.nodes[0].member_count = 2;
        g = Groups::new(g.nodes);
        assert_eq!(c.project(&g, &m, &[], true), tags(&["Kinds.Document"]));
    }

    /// People: categories nest under `by_category`, levels are skipped when reading tags, and
    /// `unnamed` / `select.categories` filter.
    #[test]
    fn people_layout_levels() {
        let (alice, carol, p7) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut a = node(alice, None, "Alice");
        a.category = Some("Family".into());
        let mut p = node(p7, None, "Person_7");
        p.unnamed = true;
        let mut g = Groups::new(vec![a, node(carol, None, "Carol"), p]);
        g.categories = vec!["Family".into(), "Others".into()];
        let mut c = cfg("People");
        c.by_category = true;
        assert_eq!(
            c.project(&g, &[auto(alice), auto(carol), auto(p7)], &[], true),
            tags(&[
                "People.Family.Alice",
                "People.Others.Carol",
                "People.Others.Person_7"
            ])
        );
        let manual = tags(&[
            "People.Family.Alice",
            "People.Carol",
            "People.Family.Dan",
            "People.Others",
        ]);
        let d = Decisions::read(&g, Some(&c), &manual, HashSet::new());
        assert_eq!(
            d.asserted,
            HashSet::from([alice, carol]),
            "stale flat paths still assert"
        );
        assert_eq!(
            d.seeds,
            [Seed {
                slug: "Dan".into(),
                category: Some("Family".into())
            }]
        );
        assert!(c.is_level_path(&g, &TagPath::from_ltree("People.Family")));
        assert!(!c.is_level_path(&g, &TagPath::from_ltree("People.Alice")));

        c.unnamed = false;
        c.select.categories = vec!["Others".into()];
        assert_eq!(
            c.project(&g, &[auto(alice), auto(carol), auto(p7)], &[], true),
            tags(&["People.Others.Carol"])
        );
        assert!(c.people_options().contains(&"by_category"));
    }

    /// Home (zone, FR), Rome_2024_05 (IT), and the series Brittany of Vannes_2023_08 and
    /// Vannes_2024_08 (FR).
    fn timeline_groups() -> (Groups, [Uuid; 5]) {
        use timeline::{Kind, TimelineNode};
        let ids = [(); 5].map(|_| Uuid::new_v4());
        let t = |i: usize, p: Option<usize>, slug: &str, kind, cc: &str, year, days| GroupNode {
            timeline: Some(TimelineNode {
                kind,
                starts_at: None,
                ends_at: None,
                point: None,
                year: Some(year),
                country: Some(if cc == "IT" { "Italy" } else { "France" }.into()),
                country_code: Some(cc.into()),
                region: Some(if cc == "IT" { "Lazio" } else { "Brittany" }.into()),
                days,
            }),
            member_count: 10,
            ..node(ids[i], p.map(|p| ids[p]), slug)
        };
        let mut g = Groups::new(vec![
            t(0, None, "Home", Kind::Zone, "FR", 2020, 300),
            t(1, None, "Rome_2024_05", Kind::Event, "IT", 2024, 4),
            t(2, None, "Brittany", Kind::Series, "FR", 2023, 10),
            t(3, Some(2), "Vannes_2023_08", Kind::Event, "FR", 2023, 5),
            t(4, Some(2), "Vannes_2024_08", Kind::Event, "FR", 2024, 5),
        ]);
        g.timeline = true;
        g.main_country = Some("FR".into());
        (g, ids)
    }

    fn timeline_cfg(extra: Value) -> GroupingConfig {
        let mut v = serde_json::json!({"model_id": Uuid::nil(), "root": "Trips"});
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value::<GroupingConfig>(v).unwrap().validate().unwrap()
    }

    #[test]
    fn timeline_layouts_and_leaves() {
        let (g, [home, rome, brittany, vannes, _]) = timeline_groups();
        let members = |ids: &[Uuid]| ids.iter().map(|i| auto(*i)).collect::<Vec<_>>();
        let by_year = timeline_cfg(serde_json::json!({"layout": ["year"]}));
        assert_eq!(
            by_year.project(&g, &members(&[rome, home]), &[], true),
            tags(&["Trips.2024.Rome_2024_05", "Trips.Home"])
        );
        let series = timeline_cfg(serde_json::json!({"layout": ["series"]}));
        assert_eq!(
            series.project(&g, &members(&[vannes, brittany]), &[], true),
            tags(&["Trips.Brittany.Vannes_2023_08"])
        );
        assert_eq!(
            series.project(&g, &members(&[rome]), &[], true),
            tags(&["Trips.Rome_2024_05"]),
            "no series level outside a series"
        );
        let whole = timeline_cfg(serde_json::json!({"leaf": "series", "layout": ["country"]}));
        assert_eq!(
            whole.project(&g, &members(&[vannes, brittany]), &[], true),
            tags(&["Trips.France.Brittany"])
        );
        let both = timeline_cfg(serde_json::json!({"layout": ["country", "year"]}));
        assert_eq!(
            both.project(&g, &members(&[rome]), &[], true),
            tags(&["Trips.Italy.2024.Rome_2024_05"])
        );
        let zones = timeline_cfg(serde_json::json!({"select": {"kinds": ["zones"]}}));
        assert_eq!(zones.project(&g, &members(&[home]), &[], true), tags(&["Trips.Home"]));
        assert!(zones.project(&g, &members(&[rome]), &[], true).is_empty());
        let abroad = timeline_cfg(serde_json::json!({"select": {"abroad_only": true, "min_days": 3}}));
        assert_eq!(abroad.project(&g, &members(&[rome]), &[], true).len(), 1);
        assert!(abroad.project(&g, &members(&[vannes, brittany]), &[], true).is_empty());
        assert!(abroad.project(&g, &members(&[home]), &[], true).is_empty());
        assert!(by_year.timeline_options().contains(&"layout"));
        let twice = serde_json::json!({"model_id": Uuid::nil(), "root": "T", "layout": ["year", "year"]});
        assert!(serde_json::from_value::<GroupingConfig>(twice).unwrap().validate().is_err());
    }

    #[test]
    fn timeline_labels_resolve_anywhere_and_levels_are_derived() {
        let (g, [_, rome, brittany, vannes, _]) = timeline_groups();
        let cfg = timeline_cfg(serde_json::json!({"layout": ["country", "year"]}));
        let r = |p: &str| cfg.resolve(&g, &TagPath::from_ltree(p)).unwrap();
        assert_eq!(r("Trips.Italy.2024.Rome_2024_05.Day_1").group, Some(rome));
        assert_eq!(r("Trips.2023.Rome_2024_05").group, Some(rome), "a stale path");
        assert_eq!(r("Trips.Brittany.Vannes_2023_08").group, Some(vannes));
        assert_eq!(r("Trips.Brittany").group, Some(brittany));
        let level = r("Trips.France.2024");
        assert_eq!((level.group, level.seed), (None, None));
        assert_eq!(r("Trips.2024.Day_at_lake").seed.unwrap().slug, "Day_at_lake");
        assert!(cfg.is_level_path(&g, &TagPath::from_ltree("Trips.2024")));
        assert!(cfg.is_level_path(&g, &TagPath::from_ltree("Trips.France")));
        assert!(!cfg.is_level_path(&g, &TagPath::from_ltree("Trips.Brittany")));
        // The newest manual tag wins (T1).
        let manual = tags(&["Trips.2024.Rome_2024_05", "Trips.2023.Vannes_2023_08"]);
        let d = Decisions::read(&g, Some(&cfg), &manual, HashSet::new());
        assert_eq!(d.last, Some(vannes));
    }

    #[test]
    fn timeline_solve() {
        let (g, [home, rome, brittany, vannes, _]) = timeline_groups();
        let groups_of = |m: Vec<Member>| m.into_iter().map(|m| (m.group_id, m.how)).collect::<Vec<_>>();
        let d = Decisions::default();
        assert_eq!(groups_of(timeline::solve(&g, &d, &[auto(rome)])), [(rome, How::Auto)]);
        assert_eq!(
            groups_of(timeline::solve(&g, &d, &[auto(vannes), auto(brittany)])),
            [(vannes, How::Auto), (brittany, How::Auto)]
        );
        let fixed = Decisions {
            last: Some(home),
            asserted: HashSet::from([home]),
            ..Default::default()
        };
        assert_eq!(groups_of(timeline::solve(&g, &fixed, &[auto(rome)])), [(home, How::Manual)]);
        let rejected = Decisions {
            rejected: HashSet::from([rome]),
            ..Default::default()
        };
        assert!(timeline::solve(&g, &rejected, &[auto(rome)]).is_empty());
        let series_out = Decisions {
            rejected: HashSet::from([brittany]),
            ..Default::default()
        };
        assert_eq!(
            groups_of(timeline::solve(&g, &series_out, &[auto(vannes), auto(brittany)])),
            [(vannes, How::Auto)]
        );
    }

    #[test]
    fn config_validation_and_unknown_options() {
        assert!(cfg(" Kinds ").validate().is_ok());
        assert!(cfg("SharedToMe.x").validate().is_err());
        let mut c = cfg("Kinds");
        c.unmatched = Some("a.b".into());
        assert!(c.validate().is_err());
        let mut c = cfg("People");
        c.faces_per_picture = Some(FaceRange {
            min: Some(3),
            max: Some(1),
        });
        assert!(c.validate().is_err());
        for (size, ok) in [(0.07, true), (1.0, true), (0.0, false), (1.2, false)] {
            let mut c = cfg("People");
            c.min_face_size = Some(size);
            assert_eq!(c.validate().is_ok(), ok, "{size}");
        }
        let mut c = cfg("People");
        c.min_face_size = Some(0.07);
        assert!(c.people_options().contains(&"min_face_size"));
        assert_eq!(serde_json::to_value(&c).unwrap()["min_face_size"], 0.07);
        let bad = serde_json::json!({"model_id": Uuid::nil(), "root": "P", "nope": true});
        assert!(serde_json::from_value::<GroupingConfig>(bad).is_err());
    }

    #[test]
    fn a_primary_keeps_its_subtree_but_no_filter() {
        let sub = Uuid::new_v4();
        let mut c = cfg("Kinds");
        c.select = Select {
            subtree: Some(sub),
            include: vec![Uuid::new_v4()],
            ..Default::default()
        };
        c.min_group_size = 3;
        let c = c.without_filters();
        assert_eq!(c.select.subtree, Some(sub), "layout, not a filter");
        assert!(c.select.include.is_empty() && c.min_group_size == 1);
    }

    #[test]
    fn name_labels_slugify_dedup_and_keep_the_name() {
        let none = |_: &str| false;
        let ok = |n: &str| name_label(n, none).unwrap();
        assert_eq!(ok("Alice"), ("Alice".into(), None));
        assert_eq!(
            ok(" Élodie Dupont "),
            ("Elodie_Dupont".into(), Some("Élodie Dupont".into()))
        );
        assert_eq!(ok("李"), ("Someone".into(), Some("李".into())));
        assert_eq!(name_slug("李"), None);
        assert!(name_label("  ", none).is_err());
        assert!(name_label(&"a".repeat(500), none).is_err());
        assert_eq!(name_slug(&"abc ".repeat(40)).unwrap().len(), 99, "capped, no trailing _");
        let taken = |l: &str| l == "Alice" || l == "Alice_2";
        assert_eq!(
            name_label("Alice", taken).unwrap(),
            ("Alice_3".into(), Some("Alice".into()))
        );
    }

    #[test]
    fn differs_on_placement_or_pending_seed() {
        let g = Uuid::new_v4();
        let sol = [Member::new(g, How::Manual, Some(0.4))];
        assert!(!differs(&sol, &[Member::new(g, How::Manual, None)], &[]));
        assert!(differs(&sol, &[Member::new(g, How::Auto, None)], &[]));
        let mut on_face = sol[0].clone();
        on_face.face_id = Some(Uuid::new_v4());
        assert!(differs(&[on_face], &sol, &[]), "the face moved");
        let seed = Seed {
            slug: "Van".into(),
            category: None,
        };
        assert!(differs(&[], &[], &[seed]));
    }
}
