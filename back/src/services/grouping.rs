//! Grouping models in the backend (feature 40 §7–§10): loading a model for the pipeline and the
//! routine, tree validation, and the per-batch projection context of the pipeline.

pub mod board;
pub mod corrections;
pub mod faces;
pub mod people;
pub mod refresh;
pub mod timeline;

use crate::domain::grouping::concepts::{ConceptData, ConceptModel, prompt_score};
use crate::domain::grouping::people::{Face, FaceSolution, PeopleModel, PeopleSettings};
use crate::domain::geo::{Gazetteer, Place};
use crate::domain::grouping::timeline::{self as timeline_model, TimelineSettings};
use crate::services::ml::geo;
use crate::domain::grouping::{
    Decisions, GroupNode, GroupingConfig, GroupingKind, GroupingModel, Groups, Member, ModelGroup,
    differs, dot,
};
use crate::domain::pipeline::{PeopleFacts, PersonFact};
use crate::domain::tag::TagPath;
use crate::domain::tag_metadata::TagMetadata;
use crate::domain::tagging::{ServiceConfig, ServiceType, TaggingService, gate_decision};
use crate::repository::grouping::GroupingRepository;
use crate::repository::ml::MlRepository;
use crate::repository::picture::PictureRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::repository::user_settings::UserSettingsRepository;
use crate::services::ml::text::TextEncoder;
use crate::services::tag_metadata;
use archypix_common::error::AppError;
use archypix_ml::MODEL_SET;
use sqlx::{Executor, PgConnection, PgPool, Postgres};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

/// A grouping service with its parsed config.
#[derive(Debug, Clone)]
pub struct Tree {
    pub service: TaggingService,
    pub config: GroupingConfig,
}

impl Tree {
    /// An enabled primary: its manual tags decide, its grouping rows are removable.
    pub fn is_primary(&self) -> bool {
        self.service.enabled && self.config.is_primary()
    }
}

/// The model's enabled primary tree.
pub fn primary_tree(trees: &[Tree], model_id: Uuid) -> Option<&Tree> {
    trees
        .iter()
        .find(|t| t.config.model_id == model_id && t.is_primary())
}

/// The user's grouping trees (all, enabled or not), in pipeline order.
pub async fn trees<'e, E>(ex: E, user_id: Uuid) -> Result<Vec<Tree>, AppError>
where
    E: Executor<'e, Database = Postgres>,
{
    Ok(TaggingServiceRepository::list_by_owner(ex, user_id)
        .await?
        .into_iter()
        .filter(|s| s.service_type == ServiceType::Grouping)
        .filter_map(|service| {
            let config = service.grouping_config().ok()?;
            Some(Tree { service, config })
        })
        .collect())
}

/// A model's groups with its layout levels (`model_id` must exist).
pub async fn model_groups(
    conn: &mut PgConnection,
    model_id: Uuid,
) -> Result<(GroupingModel, Vec<ModelGroup>, Groups), AppError> {
    let model = GroupingRepository::get_model(&mut *conn, model_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let rows = GroupingRepository::list_groups(&mut *conn, model_id).await?;
    let groups = Groups::from_rows(&model, &rows);
    Ok((model, rows, groups))
}

/// What a kind solves with.
#[derive(Debug, Clone)]
pub enum KindModel {
    Concepts(ConceptModel),
    People(PeopleModel),
    /// The partition is the derived cache (§9.3); the settings gate the wakes.
    Timeline(TimelineSettings),
}

/// A model with its state, ready to solve (§9).
#[derive(Debug, Clone)]
pub struct LoadedModel {
    pub model: GroupingModel,
    pub groups: Groups,
    pub kind: KindModel,
    /// The enabled primary tree, whose manual tags are the decisions.
    pub primary: Option<GroupingConfig>,
    /// Prompts the text encoder failed on (never embedded, so no tag derives from them yet).
    pub unembedded: usize,
}

/// One picture's inputs to a solve; `faces` is `None` before the picture is analysed.
#[derive(Debug, Clone, Copy, Default)]
pub struct PictureInput<'a> {
    pub embedding: Option<&'a [f32]>,
    pub faces: Option<&'a [Face]>,
    /// The picture's cached members.
    pub prior: &'a [Member],
}

/// A picture's solve: members, plus the face counts for people.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Solution {
    pub members: Vec<Member>,
    pub faces: Option<FaceSolution>,
}

impl Solution {
    /// The solution as if faces smaller than `min` were not on the picture, whoever placed the people
    /// on them (feature 44 §3).
    pub fn without_small_faces(&self, min: f64) -> Self {
        let mut out = self.clone();
        if let Some(fs) = &mut out.faces {
            out.members
                .retain(|m| fs.sizes.get(&m.group_id).is_none_or(|s| *s >= min));
            fs.faces.retain(|f| f.size >= min);
        }
        out
    }
}

impl LoadedModel {
    pub fn groups(&self) -> &Groups {
        &self.groups
    }

    pub fn people(&self) -> Option<&PeopleModel> {
        match &self.kind {
            KindModel::People(p) => Some(p),
            _ => None,
        }
    }

    pub fn concepts(&self) -> Option<&ConceptModel> {
        match &self.kind {
            KindModel::Concepts(c) => Some(c),
            _ => None,
        }
    }

    pub fn decisions(
        &self,
        picture_id: Uuid,
        manual: &[TagPath],
        rejected: HashSet<Uuid>,
    ) -> Decisions {
        let mut d = Decisions::read(self.groups(), self.primary.as_ref(), manual, rejected);
        if let Some(drawn) = self.people().and_then(|p| p.drawn.get(&picture_id)) {
            d.drawn = drawn.clone();
        }
        d
    }

    pub fn solve(&self, input: PictureInput<'_>, d: &Decisions) -> Solution {
        match &self.kind {
            KindModel::Concepts(c) => Solution {
                members: c.solve(&self.groups, input.embedding, d),
                faces: None,
            },
            KindModel::People(p) => {
                let mut fs = p.solve(input.faces.unwrap_or_default(), d, input.prior);
                Solution {
                    members: std::mem::take(&mut fs.members),
                    faces: input.faces.map(|_| fs),
                }
            }
            KindModel::Timeline(_) => Solution {
                members: timeline_model::solve(&self.groups, d, input.prior),
                faces: None,
            },
        }
    }

    /// Whether the `unmatched` bucket may apply: analysed (no churn before), and for people an
    /// eligible free face (§9.2).
    pub fn unmatched_due(&self, s: &Solution, analysed: bool) -> bool {
        match &self.kind {
            KindModel::People(_) => s.faces.as_ref().is_some_and(|f| f.free_eligible() > 0),
            KindModel::Timeline(_) => true,
            KindModel::Concepts(_) => analysed,
        }
    }

    /// Timeline: a dirty in-scope picture wakes the routine when it may move the partition.
    fn timeline_due(&self, capture: Option<&Capture>, prior: &[Member]) -> bool {
        let KindModel::Timeline(s) = &self.kind else {
            return false;
        };
        capture.is_some_and(|&(at, gps)| {
            at.is_some_and(|at| timeline_model::moved(&self.groups, prior, at, gps, s.zone_radius_m))
        })
    }

    /// A manual tag under the primary root or a rejection.
    fn decided(&self, manual: &[TagPath], rejected: bool) -> bool {
        let root = self.primary.as_ref().map(GroupingConfig::root_path);
        rejected || root.is_some_and(|r| manual.iter().any(|t| r.is_ancestor_of(t)))
    }

    /// Whether the model's scope gates pass on `tags`.
    pub fn in_scope(&self, tags: &[TagPath]) -> bool {
        gate_decision(true, &self.model.requires, &self.model.excludes, tags).fired()
    }

    /// The people rule leaves' view of a solution (§11).
    pub fn facts(&self, s: &Solution) -> PeopleFacts {
        PeopleFacts {
            faces: s.faces.as_ref().map(|f| f.eligible() as i64),
            unknown_faces: s.faces.as_ref().map(|f| f.pool().count() as i64),
            aliases: self.people().map(|p| p.aliases.clone()).unwrap_or_default(),
            persons: s
                .members
                .iter()
                .map(|m| {
                    let cat = self
                        .groups
                        .get(m.group_id)
                        .and_then(|n| self.groups.category(n));
                    PersonFact {
                        id: m.group_id,
                        category: cat.map(str::to_string),
                        size: s.faces.as_ref().and_then(|f| f.sizes.get(&m.group_id).copied()),
                    }
                })
                .collect(),
        }
    }
}

/// Load `model` with its groups and kind state (prompt embeddings, or prototypes, pins and flags);
/// prompts the encoder failed on score nothing.
pub async fn load_model(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    model: GroupingModel,
    trees: &[Tree],
) -> Result<LoadedModel, AppError> {
    let rows = GroupingRepository::list_groups(db, model.id).await?;
    let groups = Groups::from_rows(&model, &rows);
    let mut unembedded = 0;
    let kind = match model.kind {
        GroupingKind::Concepts => {
            let mut prompts: Vec<String> = rows
                .iter()
                .flat_map(|g| ConceptData::from_group(g).prompts)
                .collect();
            prompts.sort();
            prompts.dedup();
            let embedded = text.embed_cached(db, &prompts).await?;
            unembedded = embedded.missing.len();
            KindModel::Concepts(ConceptModel::new(&rows, |p| {
                embedded.vectors.get(p).cloned()
            }))
        }
        GroupingKind::People => {
            let mut people = PeopleModel::new(&rows, &PeopleSettings::read(&model.settings));
            people.pins = GroupingRepository::pins(db, model.id).await?;
            people.flags = GroupingRepository::flags(db, model.user_id).await?;
            people.drawn = GroupingRepository::drawn_people(db, model.id).await?;
            people.aliases = GroupingRepository::merged_into(db, model.id).await?;
            KindModel::People(people)
        }
        GroupingKind::Timeline => KindModel::Timeline(TimelineSettings::read(&model.settings)),
    };
    let primary = primary_tree(trees, model.id).map(|t| t.config.clone());
    Ok(LoadedModel {
        model,
        groups,
        kind,
        primary,
        unembedded,
    })
}

// ── Covers (§12) ─────────────────────────────────────────────────────────────────────

/// A group as one enabled tree shows it.
struct Placement {
    path: TagPath,
    model_id: Uuid,
    primary: bool,
    group: ModelGroup,
}

/// The group each enabled tree shows at a path.
async fn placements(conn: &mut PgConnection, user_id: Uuid) -> Result<Vec<Placement>, AppError> {
    let mut out = Vec::new();
    for tree in trees(&mut *conn, user_id).await? {
        if !tree.service.enabled {
            continue;
        }
        let Ok((_, rows, groups)) = model_groups(&mut *conn, tree.config.model_id).await else {
            continue;
        };
        for group in rows {
            if let Some(path) = tree.config.group_path(&groups, group.id) {
                out.push(Placement {
                    path,
                    model_id: tree.config.model_id,
                    primary: tree.config.is_primary(),
                    group,
                });
            }
        }
    }
    Ok(out)
}

/// What the tag payload reads from a group at its path: the derived cover, the people auto-naming
/// flag, and the group's primary path, where its display name lives (§10.4).
pub struct GroupAtPath {
    pub cover: Option<(Uuid, Option<Vec<f32>>)>,
    pub unnamed: bool,
    pub primary_path: Option<String>,
}

/// The groups by tag path (ltree), for the tag payload's cover fallback, `unnamed` flag and name.
pub async fn groups_at_paths(
    conn: &mut PgConnection,
    user_id: Uuid,
) -> Result<HashMap<String, GroupAtPath>, AppError> {
    let placed = placements(conn, user_id).await?;
    let primary: HashMap<(Uuid, Uuid), String> = placed
        .iter()
        .filter(|p| p.primary)
        .map(|p| ((p.model_id, p.group.id), p.path.as_ltree().to_string()))
        .collect();
    Ok(placed
        .into_iter()
        .map(|p| {
            let at = GroupAtPath {
                unnamed: GroupNode::from(&p.group).unnamed,
                primary_path: primary.get(&(p.model_id, p.group.id)).cloned(),
                cover: p.group.cover_picture_id.map(|id| (id, p.group.cover_focus)),
            };
            (p.path.as_ltree().to_string(), at)
        })
        .collect())
}

/// Set as thumbnail: the face box when `tag` is a group placed on a face of `picture_id`.
pub async fn face_focus(
    conn: &mut PgConnection,
    user_id: Uuid,
    tag: &TagPath,
    picture_id: Uuid,
) -> Result<Option<Vec<f32>>, AppError> {
    for p in placements(&mut *conn, user_id).await? {
        if p.path == *tag {
            return GroupingRepository::member_face_box(&mut *conn, p.model_id, picture_id, p.group.id)
                .await;
        }
    }
    Ok(None)
}

// ── Tree validation (§8) ────────────────────────────────────────────────────────────

/// The `unmatched` bucket a new people primary gets by default (§8).
pub const PEOPLE_UNMATCHED: &str = "Unknown";

/// The tag levels a tree gives the people view defaults (§19): a people tree's root, and with
/// `by_category` its category levels (the person tiles' parents).
pub fn people_view_paths(model: &GroupingModel, cfg: &GroupingConfig) -> Vec<String> {
    if model.kind != GroupingKind::People || model.id != cfg.model_id {
        return vec![];
    }
    let root = cfg.root_path();
    let levels = if cfg.by_category {
        PeopleSettings::read(&model.settings).labels()
    } else {
        vec![]
    };
    std::iter::once(root.as_ltree().to_string())
        .chain(
            levels
                .iter()
                .map(|l| root.join([l.as_str()]).as_ltree().to_string()),
        )
        .collect()
}

/// Give the people view defaults to the levels in `after` not already in `before`, keeping fields
/// the user set. In the caller's transaction; returns whether anything was seeded (bust the cache).
pub async fn seed_view_defaults(
    conn: &mut PgConnection,
    user_id: Uuid,
    before: &[String],
    after: &[String],
) -> Result<bool, AppError> {
    let mut seeded = false;
    for path in after.iter().filter(|p| !before.contains(p)) {
        tag_metadata::modify(&mut *conn, user_id, path, TagMetadata::fill_people_defaults).await?;
        seeded = true;
    }
    Ok(seeded)
}

/// [`seed_view_defaults`] for a tree saved from `old` (`None`: created) to `new`: a new root, model,
/// or `by_category` turned on.
pub async fn seed_tree_view(
    conn: &mut PgConnection,
    user_id: Uuid,
    old: Option<&GroupingConfig>,
    new: &GroupingConfig,
) -> Result<bool, AppError> {
    let before = match old {
        Some(o) => tree_view_paths(&mut *conn, o).await?,
        None => vec![],
    };
    let after = tree_view_paths(&mut *conn, new).await?;
    seed_view_defaults(conn, user_id, &before, &after).await
}

async fn tree_view_paths(
    conn: &mut PgConnection,
    cfg: &GroupingConfig,
) -> Result<Vec<String>, AppError> {
    Ok(GroupingRepository::get_model(&mut *conn, cfg.model_id)
        .await?
        .map(|m| people_view_paths(&m, cfg))
        .unwrap_or_default())
}

/// Validate a `grouping` config on save (§8): ownership, primary, overlaps, groups, kind options.
/// A primary's filtering options are cleared. `service_id` is the tree itself (`None` on create).
pub async fn validate_tree(
    db: &PgPool,
    user_id: Uuid,
    service_id: Option<Uuid>,
    mut cfg: GroupingConfig,
) -> Result<GroupingConfig, AppError> {
    let bad = |m: String| Err(AppError::BadRequest(m));
    let model = GroupingRepository::get_model(db, cfg.model_id)
        .await?
        .filter(|m| m.user_id == user_id)
        .ok_or(AppError::NotFound)?;
    match model.kind {
        GroupingKind::Concepts => {
            if let Some(opt) = cfg.people_options().first() {
                return bad(format!("{opt} is a people tree option"));
            }
        }
        GroupingKind::People => {
            if cfg.select.subtree.is_some() {
                return bad("select.subtree is a concepts tree option".into());
            }
            let labels = PeopleSettings::read(&model.settings).labels();
            if let Some(c) = cfg.select.categories.iter().find(|c| !labels.contains(c)) {
                return bad(format!("{c} is not a category of the model"));
            }
        }
        GroupingKind::Timeline => {
            if let Some(opt) = cfg.people_options().first() {
                return bad(format!("{opt} is a people tree option"));
            }
            if cfg.select.subtree.is_some() {
                return bad("select.subtree is a concepts tree option".into());
            }
        }
    }
    if model.kind != GroupingKind::Timeline {
        if let Some(opt) = cfg.timeline_options().first() {
            return bad(format!("{opt} is a timeline tree option"));
        }
    }
    let root = cfg.root_path();
    let others: Vec<Tree> = trees(db, user_id)
        .await?
        .into_iter()
        .filter(|t| Some(t.service.id) != service_id)
        .collect();
    if let Some(t) = others.iter().find(|t| t.config.root_path().overlaps(&root)) {
        return bad(format!(
            "root {} overlaps the grouping root {}",
            cfg.root, t.config.root
        ));
    }
    if scope_overlaps(&model, &root) {
        return bad("the model's scope gates may not reference its own trees".into());
    }
    let siblings: Vec<&Tree> = others
        .iter()
        .filter(|t| t.config.model_id == cfg.model_id)
        .collect();
    let primary = cfg.primary.unwrap_or(siblings.is_empty());
    if primary && siblings.iter().any(|t| t.config.is_primary()) {
        return bad("the model already has a primary tree".into());
    }
    cfg.primary = Some(primary);
    if primary {
        if cfg.min_face_size.is_some() {
            return bad("min_face_size is not available on the main view".into());
        }
        cfg = cfg.without_filters();
    }
    if model.kind == GroupingKind::People && primary && service_id.is_none() {
        cfg.unmatched.get_or_insert_with(|| PEOPLE_UNMATCHED.into());
    }
    let groups: HashSet<Uuid> = GroupingRepository::list_groups(db, model.id)
        .await?
        .iter()
        .map(|g| g.id)
        .collect();
    let s = &cfg.select;
    if let Some(id) = s
        .include
        .iter()
        .chain(&s.exclude)
        .chain(&s.subtree)
        .find(|id| !groups.contains(id))
    {
        return bad(format!("group {id} is not in the model"));
    }
    Ok(cfg)
}

/// Rule person ids must name people of the user's people model (merged ones included); `400`.
pub async fn validate_person_ids(db: &PgPool, user_id: Uuid, ids: &[Uuid]) -> Result<(), AppError> {
    if ids.is_empty() {
        return Ok(());
    }
    let model = board::find_people_model(db, user_id).await?;
    let known: HashSet<Uuid> = match &model {
        Some(m) => GroupingRepository::list_groups(db, m.id)
            .await?
            .iter()
            .map(|g| g.id)
            .chain(GroupingRepository::merged_into(db, m.id).await?.into_keys())
            .collect(),
        None => HashSet::new(),
    };
    match ids.iter().find(|id| !known.contains(id)) {
        Some(id) => Err(AppError::BadRequest(format!("{id} is not a person"))),
        None => Ok(()),
    }
}

/// Whether a scope gate of `model` overlaps `root` (a cycle, §7).
pub fn scope_overlaps(model: &GroupingModel, root: &TagPath) -> bool {
    model
        .requires
        .iter()
        .chain(&model.excludes)
        .any(|a| TagPath::from_ltree(a.as_str()).overlaps(root))
}

// ── The pipeline's view (§9) ─────────────────────────────────────────────────────────

/// What a pipeline run reads from ML: the models referenced by an enabled grouping tree (and the
/// people model when a rule reads it), and the rules' `concept_score` prompt embeddings (§11).
pub struct RunModels {
    models: HashMap<Uuid, LoadedModel>,
    prompts: HashMap<String, Vec<f32>>,
    /// The rules' `similar_to` reference embeddings.
    references: HashMap<Uuid, Vec<f32>>,
    /// Rule services with a prompt the encoder could not embed, a reference without an analysis,
    /// or `place_*` fields without the gazetteer: they keep their tags this run.
    blocked: HashSet<Uuid>,
    /// The gazetteer, when a rule reads `place_*` fields.
    gazetteer: Option<Arc<Gazetteer>>,
}

impl RunModels {
    pub async fn load(
        db: &PgPool,
        text: &Arc<TextEncoder>,
        user_id: Uuid,
        services: &[TaggingService],
        configs: &HashMap<Uuid, ServiceConfig>,
    ) -> Result<Self, AppError> {
        let enabled = || services.iter().filter(|s| s.enabled);
        let rules = || enabled().filter_map(|s| Some((s.id, configs.get(&s.id)?)));
        let mut prompts: Vec<String> = rules().flat_map(|(_, c)| c.prompts().to_vec()).collect();
        prompts.sort();
        prompts.dedup();
        let embedded = if prompts.is_empty() {
            Default::default()
        } else {
            text.embed_cached(db, &prompts).await?
        };
        let mut refs: Vec<Uuid> = rules().flat_map(|(_, c)| c.references().to_vec()).collect();
        refs.sort();
        refs.dedup();
        let references = if refs.is_empty() {
            HashMap::new()
        } else {
            MlRepository::embeddings(db, &refs, MODEL_SET, Some(user_id)).await?
        };
        let gazetteer = match rules().any(|(_, c)| c.reads_places()) {
            true => geo::gazetteer(),
            false => None,
        };
        let blocked = rules()
            .filter(|(_, c)| {
                c.prompts().iter().any(|p| embedded.missing.contains(p))
                    || c.references().iter().any(|r| !references.contains_key(r))
                    || (c.reads_places() && gazetteer.is_none())
            })
            .map(|(id, _)| id)
            .collect();
        let mut run = Self {
            models: HashMap::new(),
            prompts: embedded.vectors,
            references,
            blocked,
            gazetteer,
        };
        let used: HashSet<Uuid> = enabled()
            .filter(|s| s.service_type == ServiceType::Grouping)
            .filter_map(|s| s.grouping_config().ok())
            .map(|c| c.model_id)
            .collect();
        let people_rules = enabled().any(|s| configs.get(&s.id).is_some_and(|c| c.reads_people()));
        if used.is_empty() && !people_rules {
            return Ok(run);
        }
        let trees = trees(db, user_id).await?;
        let faces = UserSettingsRepository::faces_enabled(db, user_id).await?;
        for model in GroupingRepository::list_models(db, user_id).await? {
            let people = model.kind == GroupingKind::People;
            if people && !faces {
                continue;
            }
            if used.contains(&model.id) || (people_rules && people) {
                let loaded = load_model(db, text, model, &trees).await?;
                run.models.insert(loaded.model.id, loaded);
            }
        }
        Ok(run)
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.prompts.is_empty() && self.references.is_empty()
    }

    /// The reverse-geocoded `gps` for the `place_*` fields (§11).
    pub fn place(&self, gps: Option<(f64, f64)>) -> Option<Place> {
        self.gazetteer.as_ref()?.place(gps?)
    }

    /// A rule service missing a prompt or reference embedding (feature 40 §11): it fails closed.
    pub fn blocked(&self, service_id: Uuid) -> bool {
        self.blocked.contains(&service_id)
    }

    fn reads_faces(&self) -> bool {
        self.models.values().any(|m| m.people().is_some())
    }
}

/// A picture's capture time and GPS position.
type Capture = (Option<chrono::NaiveDateTime>, Option<(f64, f64)>);

fn has_key<V>(m: &HashMap<Uuid, HashMap<Uuid, V>>, model: Uuid, picture: Uuid) -> bool {
    m.get(&model).is_some_and(|m| m.contains_key(&picture))
}

/// Per-batch inputs of the projection, and the lazily solved members (§9 steps 1–2, 5).
pub struct BatchModels<'a> {
    run: &'a RunModels,
    embeddings: HashMap<Uuid, Vec<f32>>,
    faces: HashMap<Uuid, Vec<Face>>,
    rejections: HashMap<Uuid, HashMap<Uuid, HashSet<Uuid>>>,
    derived: HashMap<Uuid, HashMap<Uuid, Vec<Member>>>,
    solved: HashMap<(Uuid, Uuid), Solution>,
    wake: HashMap<Uuid, Vec<Uuid>>,
    /// Timeline models only.
    captures: HashMap<Uuid, Capture>,
}

impl<'a> BatchModels<'a> {
    pub async fn load(
        db: &PgPool,
        run: &'a RunModels,
        picture_ids: &[Uuid],
    ) -> Result<Self, AppError> {
        let mut b = Self {
            run,
            embeddings: HashMap::new(),
            faces: HashMap::new(),
            rejections: HashMap::new(),
            derived: HashMap::new(),
            solved: HashMap::new(),
            wake: HashMap::new(),
            captures: HashMap::new(),
        };
        if run.is_empty() {
            return Ok(b);
        }
        b.embeddings = MlRepository::embeddings(db, picture_ids, MODEL_SET, None).await?;
        if run.models.values().any(|m| matches!(m.kind, KindModel::Timeline(_))) {
            b.captures = PictureRepository::captures(db, picture_ids).await?;
        }
        if run.reads_faces() {
            b.faces = MlRepository::faces(db, picture_ids, MODEL_SET).await?;
        }
        for &id in run.models.keys() {
            b.rejections.insert(
                id,
                GroupingRepository::rejections(db, id, Some(picture_ids)).await?,
            );
            b.derived.insert(
                id,
                GroupingRepository::derived(db, id, Some(picture_ids)).await?,
            );
        }
        Ok(b)
    }

    fn input(&self, model_id: Uuid, picture_id: Uuid) -> PictureInput<'_> {
        let embedding = self.embeddings.get(&picture_id).map(Vec::as_slice);
        // An analysed picture without faces has none.
        let faces = embedding.map(|_| self.faces.get(&picture_id).map_or(&[][..], Vec::as_slice));
        let prior = self
            .derived
            .get(&model_id)
            .and_then(|m| m.get(&picture_id))
            .map_or(&[][..], Vec::as_slice);
        PictureInput {
            embedding,
            faces,
            prior,
        }
    }

    /// The model's cached solve of a picture, solving it on first need (the handshake compares it
    /// with the derived cache).
    fn solve(&mut self, model: &LoadedModel, picture_id: Uuid, manual: &[TagPath]) -> &Solution {
        let key = (model.model.id, picture_id);
        if !self.solved.contains_key(&key) {
            let rejected = self
                .rejections
                .get(&key.0)
                .and_then(|r| r.get(&picture_id))
                .cloned()
                .unwrap_or_default();
            let decided = model.decided(manual, !rejected.is_empty());
            let d = model.decisions(picture_id, manual, rejected);
            let input = self.input(key.0, picture_id);
            let solution = model.solve(input, &d);
            let timeline =
                || decided || model.timeline_due(self.captures.get(&picture_id), input.prior);
            if differs(&solution.members, input.prior, &d.seeds)
                || (matches!(model.kind, KindModel::Timeline(_)) && timeline())
            {
                self.wake.entry(key.0).or_default().push(picture_id);
            }
            self.solved.insert(key, solution);
        }
        &self.solved[&key]
    }

    /// The tags tree `cfg` emits for a picture at its pipeline position: scope gates on the
    /// accumulated `gating` tags, then the lazily solved members (§9 step 3). Trashed rows are out.
    pub fn project(
        &mut self,
        cfg: &GroupingConfig,
        picture_id: Uuid,
        trashed: bool,
        manual: &[TagPath],
        gating: &[TagPath],
    ) -> Vec<TagPath> {
        let run = self.run;
        let Some(model) = run.models.get(&cfg.model_id) else {
            return Vec::new();
        };
        if trashed || !model.in_scope(gating) {
            return Vec::new();
        }
        let analysed = self.embeddings.contains_key(&picture_id);
        let solution = self.solve(model, picture_id, manual);
        let solution = match cfg.min_face_size {
            Some(min) => &solution.without_small_faces(min),
            None => solution,
        };
        if let Some(range) = cfg.faces_per_picture {
            if !solution
                .faces
                .as_ref()
                .is_some_and(|f| range.contains(f.eligible()))
            {
                return Vec::new();
            }
        }
        let due = model.unmatched_due(solution, analysed);
        if cfg.faces_per_picture.is_some() {
            // A face-count tree shows the people on its faces only (`Alone.Alice`).
            let on_faces: Vec<Member> = solution
                .members
                .iter()
                .filter(|m| m.face_id.is_some())
                .cloned()
                .collect();
            return cfg.project(model.groups(), &on_faces, gating, due);
        }
        cfg.project(model.groups(), &solution.members, gating, due)
    }

    /// The people model's solution for the rule leaves (§11), on the base `gating` tags; `None`
    /// without the model, out of its scope, or trashed.
    pub fn people_facts(
        &mut self,
        picture_id: Uuid,
        trashed: bool,
        manual: &[TagPath],
        gating: &[TagPath],
    ) -> Option<PeopleFacts> {
        let run = self.run;
        let model = run.models.values().find(|m| m.people().is_some())?;
        if trashed || !model.in_scope(gating) {
            return None;
        }
        let solution = self.solve(model, picture_id, manual).clone();
        Some(model.facts(&solution))
    }

    /// The rules' prompt scores for a picture (`PipelineInput::concept_scores`).
    pub fn concept_scores(&self, picture_id: Uuid) -> HashMap<String, f32> {
        let Some(e) = self.embeddings.get(&picture_id) else {
            return HashMap::new();
        };
        self.run
            .prompts
            .iter()
            .map(|(p, v)| (p.clone(), prompt_score(v, e)))
            .collect()
    }

    /// The rules' reference similarities for a picture (`PipelineInput::similarities`).
    pub fn similarities(&self, picture_id: Uuid) -> HashMap<Uuid, f32> {
        let Some(e) = self.embeddings.get(&picture_id) else {
            return HashMap::new();
        };
        self.run
            .references
            .iter()
            .map(|(id, v)| (*id, dot(v, e)))
            .collect()
    }

    /// After a picture's services ran: a model that did not solve it re-solves it when it caches a
    /// member for it, or when the picture is live, in scope (on the final `gating` tags) and holds
    /// a decision (out of every tree's gates), since learning reads every in-scope decision (§7.2).
    pub fn settle(
        &mut self,
        picture_id: Uuid,
        trashed: bool,
        manual: &[TagPath],
        gating: &[TagPath],
    ) {
        for (id, model) in &self.run.models {
            if self.solved.contains_key(&(*id, picture_id)) {
                continue;
            }
            let decided = || {
                model.decided(manual, has_key(&self.rejections, *id, picture_id))
                    || model.timeline_due(self.captures.get(&picture_id), &[])
            };
            if has_key(&self.derived, *id, picture_id)
                || (!trashed && model.in_scope(gating) && decided())
            {
                self.wake.entry(*id).or_default().push(picture_id);
            }
        }
    }

    /// Per model, the pictures whose cache disagreed with this batch's solution (the handshake).
    pub fn into_wakes(self) -> HashMap<Uuid, Vec<Uuid>> {
        self.wake
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::grouping::How;
    use crate::domain::grouping::people::SolvedFace;

    fn face(size: f64, free: bool) -> SolvedFace {
        SolvedFace {
            id: Uuid::new_v4(),
            size,
            free,
            held: false,
        }
    }

    fn on(face: Option<&SolvedFace>, how: How) -> Member {
        let mut m = Member::new(Uuid::new_v4(), how, None);
        m.face_id = face.map(|f| f.id);
        m
    }

    #[test]
    fn small_faces_go_whoever_placed_the_people_on_them() {
        let faces = [
            face(0.25, false),
            face(0.12, false),
            face(0.12, false),
            face(0.25, false),
            face(0.12, true),
            face(0.3, true),
        ];
        let members = vec![
            on(Some(&faces[0]), How::Auto),
            on(Some(&faces[1]), How::Auto),
            on(Some(&faces[2]), How::Pin),
            on(Some(&faces[3]), How::Manual),
            on(None, How::Manual),
            on(None, How::Pin),
        ];
        let mut sizes: HashMap<Uuid, f64> =
            members.iter().zip(&faces).take(4).map(|(m, f)| (m.group_id, f.size)).collect();
        sizes.insert(members[5].group_id, 0.12); // drawn; members[4] is on no known face
        let solution = Solution {
            members: members.clone(),
            faces: Some(FaceSolution {
                members: vec![],
                faces: faces.to_vec(),
                sizes,
            }),
        };
        let kept = solution.without_small_faces(0.25);
        assert_eq!(kept.members, [&members[0], &members[3], &members[4]].map(Clone::clone));
        let fs = kept.faces.unwrap();
        assert_eq!((fs.eligible(), fs.free_eligible()), (3, 1));
        assert_eq!(fs.pool().collect::<Vec<_>>(), [faces[5].id]);
        assert_eq!(solution.without_small_faces(0.1), solution);
    }
}
