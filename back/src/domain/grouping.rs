//! Grouping models and their trees (feature 40 §7–§10): the group tree, decisions as the solver
//! reads them, the `grouping` service config, and the projection of members into tags. Pure.

pub mod concepts;

use crate::domain::tag::{Tag, TagPath, TagSource};
use chrono::NaiveDateTime;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

// ── The group tree ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct GroupNode {
    pub id: Uuid,
    pub parent_id: Option<Uuid>,
    pub slug: String,
    pub hidden: bool,
    pub member_count: i32,
}

impl From<&ModelGroup> for GroupNode {
    fn from(g: &ModelGroup) -> Self {
        Self {
            id: g.id,
            parent_id: g.parent_id,
            slug: g.slug.clone(),
            hidden: g.hidden,
            member_count: g.member_count,
        }
    }
}

/// A model's live (unmerged) groups as a tree.
#[derive(Debug, Clone, Default)]
pub struct Groups {
    nodes: Vec<GroupNode>,
    index: HashMap<Uuid, usize>,
}

/// What a label path under a primary root names (§9.1).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Resolution {
    /// The deepest group the labels walk to; a deeper suffix is a free subtag.
    pub group: Option<Uuid>,
    /// A first label naming no group: seeded by the routine (§7).
    pub seed: Option<String>,
}

impl Groups {
    pub fn new(nodes: Vec<GroupNode>) -> Self {
        let index = nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
        Self { nodes, index }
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
    /// label names nothing.
    pub fn resolve(&self, labels: &[&str]) -> Resolution {
        let Some(first) = labels.first() else {
            return Resolution::default();
        };
        let mut group = None;
        for label in labels {
            match self.child(group, label) {
                Some(n) => group = Some(n.id),
                None => break,
            }
        }
        let seed = group.is_none().then(|| first.to_string());
        Resolution { group, seed }
    }
}

/// A picture's decisions for one model: groups asserted by manual tags (closed over ancestors,
/// since a tag implies its ancestors), rejections, and labels awaiting a seeded group.
#[derive(Debug, Clone, Default)]
pub struct Decisions {
    pub asserted: HashSet<Uuid>,
    pub rejected: HashSet<Uuid>,
    pub seeds: Vec<String>,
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
            }
            if let Some(seed) = r.seed {
                if !d.seeds.contains(&seed) {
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
pub fn differs(solution: &[Member], derived: &[(Uuid, How)], seeds: &[String]) -> bool {
    if !seeds.is_empty() || solution.len() != derived.len() {
        return true;
    }
    solution
        .iter()
        .any(|m| !derived.contains(&(m.group_id, m.how)))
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
}

impl GroupingConfig {
    /// The kind-independent checks (§8); ownership, overlap and primary uniqueness need the DB.
    pub fn validate(mut self) -> Result<Self, String> {
        self.root = TagPath::parse(&self.root, false)?.as_ltree().to_string();
        self.unmatched = self.unmatched.as_deref().map(parse_slug).transpose()?;
        if self.min_group_size < 1 {
            return Err("min_group_size must be ≥ 1".into());
        }
        Ok(self)
    }

    pub fn is_primary(&self) -> bool {
        self.primary.unwrap_or(false)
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
        // With the default size there is nothing to wait for (the count trails the routine).
        self.min_group_size <= 1 || node.member_count >= self.min_group_size
    }

    /// The tree's path of a group, relative to `select.subtree` when set.
    pub fn group_path(&self, groups: &Groups, id: Uuid) -> Option<TagPath> {
        let chain = groups.chain(id);
        let skip = match self.select.subtree {
            Some(sub) => chain.iter().position(|n| n.id == sub)? + 1,
            None => 0,
        };
        Some(
            self.root_path()
                .join(chain[skip..].iter().map(|n| n.slug.as_str())),
        )
    }

    /// Tags this tree emits for a picture's members (§9 step 3). The `unmatched` bucket needs
    /// `analysed` (held until the picture can be scored) and no gating tag under the root.
    pub fn project(
        &self,
        groups: &Groups,
        members: &[Member],
        gating: &[TagPath],
        analysed: bool,
    ) -> Vec<TagPath> {
        let mut out: Vec<TagPath> = members
            .iter()
            .filter_map(|m| groups.get(m.group_id))
            .filter(|n| self.shows(groups, n))
            .filter_map(|n| self.group_path(groups, n.id))
            .collect();
        if out.is_empty() && analysed {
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
            hidden: false,
            member_count: 0,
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

    #[test]
    fn resolve_walks_to_the_deepest_group_and_seeds_unknown_tops() {
        let (g, doc, receipt) = tree();
        assert_eq!(
            g.resolve(&["Document", "Receipt", "2024"]).group,
            Some(receipt)
        );
        assert_eq!(g.resolve(&["Document", "Invoice"]).group, Some(doc));
        let r = g.resolve(&["Van", "Red"]);
        assert_eq!((r.group, r.seed.as_deref()), (None, Some("Van")));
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
        assert_eq!(d.seeds, ["Van"]);
        assert!(
            Decisions::read(&g, None, &manual, HashSet::new())
                .asserted
                .is_empty()
        );
    }

    #[test]
    fn project_applies_select_hidden_and_unmatched() {
        let (mut g, doc, receipt) = tree();
        let m = |id| Member {
            group_id: id,
            how: How::Auto,
            score: None,
        };
        let mut c = cfg("Kinds");
        c.unmatched = Some("Other".into());
        assert_eq!(
            c.project(&g, &[m(doc), m(receipt)], &[], true),
            tags(&["Kinds.Document.Receipt"])
        );
        assert_eq!(c.project(&g, &[], &[], true), tags(&["Kinds.Other"]));
        assert!(
            c.project(&g, &[], &[], false).is_empty(),
            "held until analysed"
        );
        // A tag under the root from any source suppresses the bucket.
        assert!(c.project(&g, &[], &tags(&["Kinds.Mine"]), true).is_empty());

        let mut sub = cfg("Documents");
        sub.select.subtree = Some(doc);
        assert_eq!(
            sub.project(&g, &[m(doc), m(receipt)], &[], true),
            tags(&["Documents.Receipt"])
        );

        g.nodes[1].hidden = true;
        g = Groups::new(g.nodes);
        assert_eq!(
            c.project(&g, &[m(doc), m(receipt)], &[], true),
            tags(&["Kinds.Document"])
        );
        c.select.include = vec![receipt];
        assert_eq!(
            c.project(&g, &[m(doc), m(receipt)], &[], true),
            tags(&["Kinds.Document.Receipt"])
        );
    }

    #[test]
    fn min_group_size_reads_member_counts() {
        let (mut g, doc, _) = tree();
        let mut c = cfg("Kinds");
        c.min_group_size = 2;
        let m = [Member {
            group_id: doc,
            how: How::Auto,
            score: None,
        }];
        assert!(c.project(&g, &m, &[], true).is_empty());
        g.nodes[0].member_count = 2;
        g = Groups::new(g.nodes);
        assert_eq!(c.project(&g, &m, &[], true), tags(&["Kinds.Document"]));
    }

    #[test]
    fn config_validation_and_unknown_options() {
        assert!(cfg(" Kinds ").validate().is_ok());
        assert!(cfg("SharedToMe.x").validate().is_err());
        let mut c = cfg("Kinds");
        c.unmatched = Some("a.b".into());
        assert!(c.validate().is_err());
        let bad = serde_json::json!({"model_id": Uuid::nil(), "root": "P", "by_category": true});
        assert!(serde_json::from_value::<GroupingConfig>(bad).is_err());
    }

    #[test]
    fn differs_on_placement_or_pending_seed() {
        let g = Uuid::new_v4();
        let sol = [Member {
            group_id: g,
            how: How::Manual,
            score: None,
        }];
        assert!(!differs(&sol, &[(g, How::Manual)], &[]));
        assert!(differs(&sol, &[(g, How::Auto)], &[]));
        assert!(differs(&[], &[], &["Van".into()]));
    }
}
