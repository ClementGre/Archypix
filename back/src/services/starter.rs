//! Starter pack (feature 41 §2): the default organization a new account gets, and the pieces a user
//! adds or removes later. Every piece is built through the same create paths as the API.

use crate::domain::grouping::GroupingKind;
use crate::domain::grouping::concepts::ConceptData;
use crate::domain::tag::TagPath;
use crate::domain::tagging::{NewService, ServicePatch, ServiceType};
use crate::infra::settings::keys;
use crate::repository::grouping::GroupingRepository;
use crate::repository::hierarchy::HierarchyRepository;
use crate::repository::tag::TagRepository;
use crate::repository::tagging::TaggingServiceRepository;
use crate::repository::user_settings::UserSettingsRepository;
use crate::services;
use crate::services::grouping::board::{self, NewGroup, NewModel};
use crate::state::AppState;
use archypix_common::error::AppError;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    Years,
    Timeline,
    People,
    Kinds,
    Videos,
    Portraits,
    Library,
}

impl Piece {
    pub const ALL: [Piece; 7] = [
        Piece::Years,
        Piece::Timeline,
        Piece::People,
        Piece::Kinds,
        Piece::Videos,
        Piece::Portraits,
        Piece::Library,
    ];

    /// The tag roots the piece produces; it is not added over a root that already has pictures.
    fn roots(self) -> &'static [&'static str] {
        match self {
            Piece::Years => &["Years"],
            Piece::Timeline => &["Timeline", "Trips", "Places"],
            Piece::People => &["People"],
            Piece::Kinds => &["Kinds"],
            Piece::Videos => &["Videos"],
            Piece::Portraits => &["Portraits"],
            Piece::Library => &[],
        }
    }

    /// The roots it decorates in the tag tree (§2.2 `layout`): its own, or the Library's `Camera`.
    fn layout_roots(self) -> &'static [&'static str] {
        match self {
            Piece::Library => &["Camera"],
            p => p.roots(),
        }
    }

    fn parse(s: &str) -> Option<Piece> {
        serde_json::from_value(Value::String(s.to_string())).ok()
    }
}

/// Order, colour and `show_when_empty` of the starter roots in the tag tree (§2.2 `layout`).
const ROOT_LAYOUT: [(&str, &str); 7] = [
    ("Trips", "#0ea5e9"),
    ("Places", "#14b8a6"),
    ("People", "#ec4899"),
    ("Years", "#f59e0b"),
    ("Kinds", "#8b5cf6"),
    ("Timeline", "#64748b"),
    ("Camera", "#22c55e"),
];

/// The kinds the Library lists, in precedence order (§2.3).
const LIBRARY_KINDS: [&str; 3] = ["Screenshot", "Document", "Receipt"];
const LIBRARY_NAME: &str = "Library";
const RULE_PIECES: [(Piece, &str); 2] = [(Piece::Videos, "Videos"), (Piece::Portraits, "Portraits")];

#[derive(Debug, Serialize)]
pub struct PieceState {
    pub id: Piece,
    /// Already set up (found by its roots / name).
    pub present: bool,
    /// Can be added now: faces on for `people`, and none of its roots holds pictures yet.
    pub available: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct StarterEdit {
    #[serde(default)]
    pub add: Vec<Piece>,
    #[serde(default)]
    pub remove: Vec<Piece>,
}

/// What a piece created, found again by its roots / name.
#[derive(Default)]
struct Found {
    services: Vec<Uuid>,
    models: Vec<Uuid>,
    hierarchies: Vec<Uuid>,
}

impl Found {
    fn is_empty(&self) -> bool {
        self.services.is_empty() && self.models.is_empty() && self.hierarchies.is_empty()
    }
}

async fn find(state: &AppState, user_id: Uuid, piece: Piece) -> Result<Found, AppError> {
    let mut found = Found::default();
    match piece {
        Piece::Years => {
            for s in TaggingServiceRepository::list_by_owner(&state.db, user_id).await? {
                let years = s.service_type == ServiceType::Segmentation
                    && s.segmentation_config().is_ok_and(|c| c.root_tag == "Years");
                if years {
                    found.services.push(s.id);
                }
            }
        }
        Piece::Timeline | Piece::People | Piece::Kinds => {
            let roots: HashSet<&str> = piece.roots().iter().copied().collect();
            let mut models: Vec<Uuid> = services::grouping::trees(&state.db, user_id)
                .await?
                .into_iter()
                .filter(|t| roots.contains(t.config.root.as_str()))
                .map(|t| t.config.model_id)
                .collect();
            models.sort();
            models.dedup();
            found.models = models;
        }
        Piece::Videos | Piece::Portraits => {
            let tag = RULE_PIECES.iter().find(|(p, _)| *p == piece).expect("rule piece").1;
            for s in TaggingServiceRepository::list_by_owner(&state.db, user_id).await? {
                let assigns = s.service_type == ServiceType::Rule
                    && s.rule_config().is_ok_and(|c| c.rules.iter().any(|r| r.assign_tag == tag));
                if assigns {
                    found.services.push(s.id);
                }
            }
        }
        Piece::Library => {
            found.hierarchies = HierarchyRepository::list_by_owner(&state.db, user_id)
                .await?
                .into_iter()
                .filter(|h| h.name == LIBRARY_NAME)
                .map(|h| h.id)
                .collect();
        }
    }
    Ok(found)
}

/// `GET /me/starter`: every piece, present or not, and whether it can be added.
pub async fn states(state: &AppState, user_id: Uuid) -> Result<Vec<PieceState>, AppError> {
    let faces = UserSettingsRepository::faces_enabled(&state.db, user_id).await?;
    let mut out = Vec::with_capacity(Piece::ALL.len());
    for piece in Piece::ALL {
        let present = !find(state, user_id, piece).await?.is_empty();
        let mut available = !present && (piece != Piece::People || faces);
        for root in piece.roots() {
            available = available
                && !TagRepository::subtree_has_pictures(&state.db, user_id, root, true).await?;
        }
        out.push(PieceState { id: piece, present, available });
    }
    Ok(out)
}

/// Add the missing pieces among `edit.add` (skipping unavailable ones) and remove `edit.remove`.
#[tracing::instrument(skip(state, edit), fields(user_id = %user_id))]
pub async fn apply(
    state: &AppState,
    user_id: Uuid,
    edit: &StarterEdit,
) -> Result<Vec<PieceState>, AppError> {
    for &piece in &edit.remove {
        remove(state, user_id, piece).await?;
    }
    let current = states(state, user_id).await?;
    // `ALL` puts Library last: its kind folders come from the Kinds model's groups.
    for piece in Piece::ALL {
        let available = current.iter().any(|s| s.id == piece && s.available);
        if edit.add.contains(&piece) && available {
            add(state, user_id, piece).await?;
        }
    }
    states(state, user_id).await
}

/// Seed a new account with the instance's `starter_pack` (§2.1). Best effort: an account is never
/// refused over its defaults.
pub async fn seed_new_user(state: &AppState, user_id: Uuid) {
    let add = state
        .settings
        .get(keys::STARTER_PACK)
        .iter()
        .filter_map(|s| Piece::parse(s.trim()))
        .collect();
    let edit = StarterEdit { add, remove: vec![] };
    if let Err(e) = apply(state, user_id, &edit).await {
        tracing::warn!(%user_id, error = %e, "starter pack seeding failed");
    }
}

async fn remove(state: &AppState, user_id: Uuid, piece: Piece) -> Result<(), AppError> {
    let found = find(state, user_id, piece).await?;
    for id in found.services {
        services::tagging::delete_service(&state.db, state.cache.as_ref(), user_id, id, false)
            .await?;
    }
    for id in found.models {
        board::delete_model(&state.db, user_id, id, false).await?;
    }
    for id in found.hierarchies {
        services::hierarchy::delete_hierarchy(&state.db, user_id, id).await?;
    }
    let roots: Vec<String> = piece.layout_roots().iter().map(|r| r.to_string()).collect();
    services::tag_metadata::delete(&state.db, state.cache.as_ref(), user_id, &roots).await?;
    state.routines.pipeline.trigger(user_id);
    Ok(())
}

async fn add(state: &AppState, user_id: Uuid, piece: Piece) -> Result<(), AppError> {
    match piece {
        Piece::Years => {
            let config = json!({
                "version": 1,
                "root_tag": "Years",
                "catch_all": {"name": "Undated", "include_undated": true},
                "bands": [{"from": null, "to": null, "template": "{year}"}],
            });
            create(state, user_id, ServiceType::Segmentation, "Years", config).await?;
        }
        Piece::Timeline => {
            let model = new_model(state, user_id, GroupingKind::Timeline, "Timeline").await?;
            let trees = [
                ("Timeline", json!({"primary": true, "layout": ["year"]})),
                ("Trips", json!({"primary": false, "layout": ["year"], "select": {"kinds": ["events"]}})),
                ("Places", json!({"primary": false, "select": {"kinds": ["zones"]}})),
            ];
            for (root, options) in trees {
                tree(state, user_id, model, root, options).await?;
            }
        }
        Piece::People => {
            let model = board::people_model(&state.db, user_id).await?.id;
            tree(state, user_id, model, "People", json!({"primary": true, "unmatched": "Unknown"}))
                .await?;
        }
        Piece::Kinds => {
            let model = new_model(state, user_id, GroupingKind::Concepts, "Kinds").await?;
            for label in state.settings.get(keys::ML_CONCEPTS_DEFAULT_LIST) {
                let group = NewGroup {
                    slug: concept_slug(&label),
                    parent_id: None,
                    data: ConceptData { prompts: vec![label], ..Default::default() },
                };
                board::create_group(&state.db, user_id, model, group).await?;
            }
            tree(state, user_id, model, "Kinds", json!({"primary": true})).await?;
        }
        Piece::Videos | Piece::Portraits => {
            let predicate = match piece {
                Piece::Videos => json!({"field": "mime_type", "starts_with": "video/"}),
                _ => json!({"field": "face_count", "eq": 1}),
            };
            let tag = RULE_PIECES.iter().find(|(p, _)| *p == piece).expect("rule piece").1;
            let config = json!({"rules": [{"id": Uuid::new_v4(), "predicate": predicate, "assign_tag": tag}]});
            let id = create(state, user_id, ServiceType::Rule, tag, config).await?;
            // An extra: shown in Automations, off until the user turns it on (§2.2).
            let off = ServicePatch { enabled: Some(false), ..Default::default() };
            services::tagging::update_service(&state.db, state.cache.as_ref(), user_id, id, &off, false)
                .await?;
        }
        Piece::Library => {
            let kinds = library_kinds(state, user_id).await?;
            services::hierarchy::create_hierarchy(&state.db, user_id, LIBRARY_NAME, &library_config(&kinds))
                .await?;
        }
    }
    root_layout(state, user_id, piece).await
}

/// `screenshot` → `Screenshot`, the slug the front's starter concepts use too.
fn concept_slug(label: &str) -> String {
    let mut chars = label.chars();
    let capitalized: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    TagPath::slugify_label(&capitalized)
}

async fn create(
    state: &AppState,
    user_id: Uuid,
    service_type: ServiceType,
    name: &str,
    config: Value,
) -> Result<Uuid, AppError> {
    let fields = NewService {
        name: name.to_string(),
        requires: vec![],
        excludes: vec![],
        prune_shadowed_manual_tags: false,
        keep_manual_tags: vec![],
    };
    Ok(services::tagging::create_service(state, user_id, service_type, &fields, Some(config)).await?.id)
}

async fn new_model(state: &AppState, user_id: Uuid, kind: GroupingKind, name: &str) -> Result<Uuid, AppError> {
    let model = NewModel {
        kind,
        name: name.to_string(),
        requires: vec![],
        excludes: vec![],
        settings: None,
    };
    Ok(board::create_model(&state.db, user_id, model).await?.id)
}

async fn tree(state: &AppState, user_id: Uuid, model: Uuid, root: &str, mut options: Value) -> Result<(), AppError> {
    options["model_id"] = json!(model);
    options["root"] = json!(root);
    create(state, user_id, ServiceType::Grouping, root, options).await?;
    Ok(())
}

/// The Library's kind folders: [`LIBRARY_KINDS`] that the Kinds model has, as wire paths.
async fn library_kinds(state: &AppState, user_id: Uuid) -> Result<Vec<String>, AppError> {
    let Some(model) = find(state, user_id, Piece::Kinds).await?.models.first().copied() else {
        return Ok(vec![]);
    };
    let slugs: HashSet<String> = GroupingRepository::list_groups(&state.db, model)
        .await?
        .into_iter()
        .filter(|g| g.parent_id.is_none())
        .map(|g| g.slug)
        .collect();
    Ok(LIBRARY_KINDS
        .iter()
        .filter(|k| slugs.contains(**k))
        .map(|k| format!("Kinds.{k}"))
        .collect())
}

/// One folder per picture (§2.3): Kinds > Trips > Years, each excluding what the folders before it list.
fn library_config(kinds: &[String]) -> Value {
    let kind_nodes: Vec<Value> = kinds
        .iter()
        .enumerate()
        .map(|(i, path)| {
            json!({"id": format!("n_kind_{i}"), "kind": "mirror", "tagRoot": path, "keepDir": true,
                   "exclude": kinds[..i]})
        })
        .collect();
    let mut nodes = vec![json!({
        "id": "n_camera", "kind": "drop", "name": "Camera", "trashedDuplicate": "ignore",
        "onAdd": [{"op": "assign", "path": "Camera"}],
    })];
    if !kind_nodes.is_empty() {
        nodes.push(json!({"id": "n_kinds", "kind": "static", "name": "Kinds", "children": kind_nodes}));
    }
    let mut years_exclude = vec!["Trips".to_string()];
    years_exclude.extend_from_slice(kinds);
    nodes.push(json!({"id": "n_trips", "kind": "mirror", "tagRoot": "Trips", "keepDir": true,
                      "exclude": kinds, "writeBackEnabled": false}));
    nodes.push(json!({"id": "n_years", "kind": "mirror", "tagRoot": "Years", "keepDir": true,
                      "exclude": years_exclude, "writeBackEnabled": false}));
    json!({"safeDeleteMode": "singleBranch", "naming": "original", "writeBack": true,
           "nodes": nodes})
}

/// The piece's roots in the tag tree: colour, starter order, shown before they hold pictures.
async fn root_layout(state: &AppState, user_id: Uuid, piece: Piece) -> Result<(), AppError> {
    let roots = piece.layout_roots();
    let patches: Vec<Value> = ROOT_LAYOUT
        .iter()
        .enumerate()
        .filter(|(_, (root, _))| roots.contains(root))
        .map(|(i, (root, color))| {
            json!({"tag_path": root, "color": color, "sort_index": i, "show_when_empty": true})
        })
        .collect();
    if patches.is_empty() {
        return Ok(());
    }
    let patches = serde_json::from_value(Value::Array(patches)).expect("valid metadata patches");
    services::tag_metadata::upsert(&state.db, state.cache.as_ref(), user_id, patches).await?;
    Ok(())
}
