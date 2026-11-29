//! Grouping models in the backend (feature 40 §7–§10): loading a model for the pipeline and the
//! routine, tree validation, and the per-batch projection context of the pipeline.

pub mod board;
pub mod corrections;
pub mod refresh;

use crate::domain::grouping::concepts::{ConceptData, ConceptModel};
use crate::domain::grouping::{
    Decisions, GroupNode, GroupingConfig, GroupingKind, GroupingModel, Groups, Member, differs,
};
use crate::domain::tag::TagPath;
use crate::domain::tagging::{ServiceType, TaggingService, gate_decision};
use crate::repository::grouping::GroupingRepository;
use crate::repository::ml::MlRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::services::ml::text::TextEncoder;
use archypix_common::error::AppError;
use archypix_ml::MODEL_SET;
use sqlx::{Executor, PgPool, Postgres};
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

/// A model with its state, ready to solve (§9).
#[derive(Debug, Clone)]
pub struct LoadedModel {
    pub model: GroupingModel,
    pub concepts: ConceptModel,
    /// The enabled primary tree, whose manual tags are the decisions.
    pub primary: Option<GroupingConfig>,
    /// Prompts the text encoder failed on (never embedded, so no tag derives from them yet).
    pub unembedded: usize,
}

impl LoadedModel {
    pub fn groups(&self) -> &Groups {
        &self.concepts.groups
    }

    pub fn decisions(&self, manual: &[TagPath], rejected: HashSet<Uuid>) -> Decisions {
        Decisions::read(self.groups(), self.primary.as_ref(), manual, rejected)
    }

    pub fn solve(&self, embedding: Option<&[f32]>, d: &Decisions) -> Vec<Member> {
        match self.model.kind {
            GroupingKind::Concepts => self.concepts.solve(embedding, d),
            // Created from phases 6 / 11 on.
            GroupingKind::People | GroupingKind::Timeline => Vec::new(),
        }
    }

    /// Whether the model's scope gates pass on `tags`.
    pub fn in_scope(&self, tags: &[TagPath]) -> bool {
        gate_decision(true, &self.model.requires, &self.model.excludes, tags).fired()
    }
}

/// Load `model` with its groups and prompt embeddings; prompts the encoder failed on score nothing.
pub async fn load_model(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    model: GroupingModel,
    trees: &[Tree],
) -> Result<LoadedModel, AppError> {
    let rows = GroupingRepository::list_groups(db, model.id).await?;
    let mut prompts: Vec<String> = rows
        .iter()
        .flat_map(|g| ConceptData::from_group(g).prompts)
        .collect();
    prompts.sort();
    prompts.dedup();
    let embedded = text.embed_cached(db, &prompts).await?;
    let groups = Groups::new(rows.iter().map(GroupNode::from).collect());
    let concepts = ConceptModel::new(groups, &rows, |p| embedded.vectors.get(p).cloned());
    let primary = primary_tree(trees, model.id).map(|t| t.config.clone());
    Ok(LoadedModel {
        model,
        concepts,
        primary,
        unembedded: embedded.missing.len(),
    })
}

// ── Tree validation (§8) ────────────────────────────────────────────────────────────

/// Validate a `grouping` config on save (§8): ownership, one primary per model (default: the first
/// tree), no root or scope overlap, groups of the model. `service_id` is the tree itself.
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
    if model.kind != GroupingKind::Concepts {
        return bad("only concepts models have trees yet".into());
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

/// Whether a scope gate of `model` overlaps `root` (a cycle, §7).
pub fn scope_overlaps(model: &GroupingModel, root: &TagPath) -> bool {
    model
        .requires
        .iter()
        .chain(&model.excludes)
        .any(|a| TagPath::from_ltree(a.as_str()).overlaps(root))
}

// ── The pipeline's view (§9) ─────────────────────────────────────────────────────────

/// The models a pipeline run projects: those referenced by an enabled grouping tree.
pub struct RunModels {
    models: HashMap<Uuid, LoadedModel>,
}

impl RunModels {
    pub async fn load(
        db: &PgPool,
        text: &Arc<TextEncoder>,
        user_id: Uuid,
        services: &[TaggingService],
    ) -> Result<Self, AppError> {
        let mut models = HashMap::new();
        let used: HashSet<Uuid> = services
            .iter()
            .filter(|s| s.enabled && s.service_type == ServiceType::Grouping)
            .filter_map(|s| s.grouping_config().ok())
            .map(|c| c.model_id)
            .collect();
        if used.is_empty() {
            return Ok(Self { models });
        }
        let trees = trees(db, user_id).await?;
        for model in GroupingRepository::list_models(db, user_id).await? {
            if used.contains(&model.id) {
                let loaded = load_model(db, text, model, &trees).await?;
                models.insert(loaded.model.id, loaded);
            }
        }
        Ok(Self { models })
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }
}

/// Per-batch inputs of the projection, and the lazily solved members (§9 steps 1–2, 5).
pub struct BatchModels<'a> {
    run: &'a RunModels,
    embeddings: HashMap<Uuid, Vec<f32>>,
    rejections: HashMap<Uuid, HashMap<Uuid, HashSet<Uuid>>>,
    derived: HashMap<Uuid, HashMap<Uuid, Vec<Member>>>,
    solved: HashMap<(Uuid, Uuid), Vec<Member>>,
    wake: HashMap<Uuid, Vec<Uuid>>,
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
            rejections: HashMap::new(),
            derived: HashMap::new(),
            solved: HashMap::new(),
            wake: HashMap::new(),
        };
        if run.is_empty() {
            return Ok(b);
        }
        b.embeddings = MlRepository::embeddings(db, picture_ids, MODEL_SET).await?;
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
        let Some(model) = self.run.models.get(&cfg.model_id) else {
            return Vec::new();
        };
        if trashed || !model.in_scope(gating) {
            return Vec::new();
        }
        let key = (model.model.id, picture_id);
        if !self.solved.contains_key(&key) {
            let rejected = self
                .rejections
                .get(&key.0)
                .and_then(|r| r.get(&picture_id))
                .cloned()
                .unwrap_or_default();
            let d = model.decisions(manual, rejected);
            let members = model.solve(self.embeddings.get(&picture_id).map(Vec::as_slice), &d);
            let cached: Vec<_> = self
                .derived
                .get(&key.0)
                .and_then(|m| m.get(&picture_id))
                .map(|m| m.iter().map(|m| (m.group_id, m.how)).collect())
                .unwrap_or_default();
            if differs(&members, &cached, &d.seeds) {
                self.wake.entry(key.0).or_default().push(picture_id);
            }
            self.solved.insert(key, members);
        }
        let analysed = self.embeddings.contains_key(&picture_id);
        cfg.project(model.groups(), &self.solved[&key], gating, analysed)
    }

    /// Per model, the pictures whose cache disagreed with this batch's solution (the handshake).
    pub fn into_wakes(self) -> HashMap<Uuid, Vec<Uuid>> {
        self.wake
    }
}
