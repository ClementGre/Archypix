//! The people model's learning in its routine (feature 40 §7.1): prototypes from anchored faces,
//! bootstrap from group photos, discovery over the pool, auto-merge into named people, suggestions.

use super::corrections::merge;
use super::refresh::Decided;
use super::{KindModel, LoadedModel};
use crate::domain::grouping::people::{
    self, HintWho, MAX_PROTOTYPES, MergeCandidate, ModelState, PersonData, Pin, Prototype,
    Suggestion,
};
use crate::domain::grouping::{How, ModelGroup, dot, name_slug};
use crate::domain::tag_metadata::validate_display_name;
use crate::repository::grouping::{GroupPatch, GroupingRepository};
use crate::repository::ml::MlRepository;
use crate::repository::pipeline::PipelineRepository;
use crate::repository::tag_metadata::TagMetadataRepository;
use crate::services::grouping::board;
use crate::services::tag_metadata::{move_metadata, set_display_name};
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_ml::MODEL_SET;
use archypix_ml::thresholds;
use chrono::Utc;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Pool faces discovery clusters at most (HDBSCAN is quadratic in 512-d), the most recent first.
pub const DISCOVERY_POOL_MAX: i64 = 2000;
/// Discovery waits for the user's ML backlog to drain, or this long since its last run (§7.1).
const DISCOVERY_EVERY: chrono::TimeDelta = chrono::TimeDelta::hours(1);

/// What [`grow`] did.
#[derive(Debug, Default)]
pub struct Grown {
    /// People with new prototypes (bootstrapped, discovered) or that absorbed a merge.
    pub changed: Vec<Uuid>,
    /// Pictures to re-solve beyond the changed prototypes' neighbourhood.
    pub pictures: Vec<Uuid>,
    /// Groups were created or merged: reload the model.
    pub regrouped: bool,
}

fn prototypes_json(p: &[Prototype]) -> serde_json::Value {
    serde_json::to_value(p).expect("prototypes serialize")
}

fn people_mut(loaded: &mut LoadedModel) -> Option<&mut people::PeopleModel> {
    match &mut loaded.kind {
        KindModel::People(p) => Some(p),
        _ => None,
    }
}

/// Rebuild the prototypes (k-medoids over anchored faces) of `persons`; returns those whose
/// prototypes moved materially ([`people::moved`]). See §19 phase 6 for the unanchored case.
pub(super) async fn refresh_prototypes(
    db: &PgPool,
    loaded: &mut LoadedModel,
    persons: &[Uuid],
) -> Result<Vec<Uuid>, AppError> {
    let Some(model) = loaded.people() else {
        return Ok(Vec::new());
    };
    if persons.is_empty() {
        return Ok(Vec::new());
    }
    let model_id = loaded.model.id;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let live: Vec<&ModelGroup> = rows.iter().filter(|g| persons.contains(&g.id)).collect();
    let ids: Vec<Uuid> = live.iter().map(|g| g.id).collect();
    let mut anchored = GroupingRepository::anchored_faces(db, model_id, &ids).await?;
    let rejected = GroupingRepository::rejected_faces(db, model_id, MODEL_SET, &ids).await?;
    let flags = model.flags.clone();
    let jobs: Vec<(Uuid, PersonData, Vec<(Uuid, Vec<f32>)>, HashSet<Uuid>)> = live
        .into_iter()
        .map(|g| {
            let bad = rejected.get(&g.id).cloned().unwrap_or_default();
            (
                g.id,
                PersonData::from_group(g),
                anchored.remove(&g.id).unwrap_or_default(),
                bad,
            )
        })
        .collect();
    let rebuilt = tokio::task::spawn_blocking(move || {
        jobs.into_iter()
            .map(|(id, data, faces, bad)| {
                let old: Vec<Prototype> = data.prototypes.clone();
                let new: Vec<Prototype> = if !faces.is_empty() {
                    people::medoids(&faces, MAX_PROTOTYPES)
                        .into_iter()
                        .map(|(face, vector)| Prototype { face, vector })
                        .collect()
                } else if data.anchored {
                    Vec::new()
                } else {
                    // Bootstrapped or discovered, never placed yet: kept, minus refuted faces.
                    old.iter()
                        .filter(|p| !flags.contains(&p.face) && !bad.contains(&p.face))
                        .cloned()
                        .collect()
                };
                (id, data, old, new, !faces.is_empty())
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let mut changed = Vec::new();
    for (id, data, old, new, anchored_now) in rebuilt {
        let vectors = |p: &[Prototype]| p.iter().map(|x| x.vector.clone()).collect::<Vec<_>>();
        if anchored_now && !data.anchored {
            let t = serde_json::Value::Bool(true);
            GroupingRepository::set_group_data_key(db, model_id, id, "anchored", Some(&t)).await?;
        }
        if !people::moved(&vectors(&old), &vectors(&new)) {
            continue;
        }
        set_prototypes(db, loaded, id, new).await?;
        changed.push(id);
    }
    Ok(changed)
}

async fn set_prototypes(
    db: &PgPool,
    loaded: &mut LoadedModel,
    person: Uuid,
    protos: Vec<Prototype>,
) -> Result<(), AppError> {
    let v = prototypes_json(&protos);
    GroupingRepository::set_group_data_key(db, loaded.model.id, person, "prototypes", Some(&v))
        .await?;
    if let Some(m) = people_mut(loaded) {
        m.persons
            .insert(person, protos.into_iter().map(|p| p.vector).collect());
    }
    Ok(())
}

/// Changed people beyond this re-solve the whole model instead.
const AFFECTED_MAX_PEOPLE: usize = 64;

/// The pictures changed people may move (§7.1 incremental): faces within `SIM_PLAUSIBLE` of their
/// prototypes, their cached members, and their manual tags; `None`: re-solve everything.
pub(super) async fn affected(
    db: &PgPool,
    loaded: &LoadedModel,
    changed: &[Uuid],
    decided: &Decided,
) -> Result<Option<Vec<Uuid>>, AppError> {
    let Some(model) = loaded.people() else {
        return Ok(Some(Vec::new()));
    };
    if changed.len() > AFFECTED_MAX_PEOPLE {
        return Ok(None);
    }
    let vectors: Vec<Vec<f32>> = changed
        .iter()
        .flat_map(|p| model.persons.get(p).into_iter().flatten().cloned())
        .collect();
    let mut out: HashSet<Uuid> = GroupingRepository::pictures_near(
        db,
        &loaded.model,
        MODEL_SET,
        &vectors,
        thresholds::get().sim_plausible,
    )
    .await?
    .into_iter()
    .collect();
    for p in changed {
        if let Some(ex) = decided.examples.get(p) {
            out.extend(ex.positives.iter().map(|(id, _)| *id));
        }
    }
    out.extend(GroupingRepository::member_pictures(db, loaded.model.id, changed).await?);
    let mut out: Vec<Uuid> = out.into_iter().collect();
    out.sort();
    Ok(Some(out))
}

/// Bootstrap, discovery and auto-merge (§7.1), once prototypes have settled.
pub(super) async fn grow(
    db: &PgPool,
    loaded: &mut LoadedModel,
    decided: &Decided,
) -> Result<Grown, AppError> {
    let mut out = Grown::default();
    if loaded.people().is_none() {
        return Ok(out);
    }
    bootstrap(db, loaded, &mut out).await?;
    discover(db, loaded, &mut out).await?;
    auto_merge(db, loaded, decided, &mut out).await?;
    let conflicts = name_from_hints(db, loaded, decided, &mut out).await?;
    suggest(db, loaded, decided, conflicts).await?;
    Ok(out)
}

/// Whether the user tagged `person` (a manual tag under the primary root).
fn tagged(decided: &Decided, person: Uuid) -> bool {
    decided
        .examples
        .get(&person)
        .is_some_and(|e| !e.positives.is_empty())
}

/// People as auto-merge and merge suggestions read them.
fn merge_candidates(rows: &[ModelGroup], decided: &Decided) -> Vec<MergeCandidate> {
    rows.iter()
        .map(|g| {
            let data = PersonData::from_group(g);
            MergeCandidate {
                id: g.id,
                unnamed: data.unnamed,
                tagged: tagged(decided, g.id),
                prototypes: data.prototypes.into_iter().map(|p| p.vector).collect(),
            }
        })
        .filter(|c| !c.prototypes.is_empty())
        .collect()
}

/// Board suggestions (§7.1, §14): named pairs within `SIM_MERGE`, recomputed only when the people,
/// their prototypes or the threshold changed, plus the hint `conflicts`.
async fn suggest(
    db: &PgPool,
    loaded: &mut LoadedModel,
    decided: &Decided,
    conflicts: Vec<Suggestion>,
) -> Result<(), AppError> {
    let model_id = loaded.model.id;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    // Dismissals naming a person gone (merged, deleted) can never match again.
    let stored = GroupingRepository::get_model(db, model_id).await?;
    let stale: Vec<String> = stored
        .map(|m| ModelState::read(&m.state).dismissed)
        .unwrap_or_default()
        .into_iter()
        .filter(|k| {
            Suggestion::key_groups(k)
                .iter()
                .any(|id| rows.iter().all(|g| g.id != *id))
        })
        .collect();
    if !stale.is_empty() {
        GroupingRepository::remove_model_state_items(db, model_id, "dismissed", &stale).await?;
    }
    let candidates = merge_candidates(&rows, decided);
    let digest = {
        let mut h = Sha256::new();
        h.update(thresholds::get().sim_merge.to_le_bytes());
        for g in &rows {
            let data = PersonData::from_group(g);
            h.update(g.id.as_bytes());
            h.update([u8::from(data.unnamed), u8::from(tagged(decided, g.id))]);
            data.prototypes
                .iter()
                .for_each(|p| h.update(p.face.as_bytes()));
        }
        hex::encode(&h.finalize()[..16])
    };
    let mut state = ModelState::read(&loaded.model.state);
    let mut next: Vec<Suggestion> = if state.suggested_from.as_deref() == Some(digest.as_str()) {
        state
            .suggestions
            .iter()
            .filter(|s| matches!(s, Suggestion::Merge { .. }))
            .cloned()
            .collect()
    } else {
        tokio::task::spawn_blocking(move || people::merge_suggestions(&candidates))
            .await
            .map_err(|e| AppError::InternalServerError(e.to_string()))?
    };
    next.extend(conflicts);
    if next == state.suggestions && state.suggested_from.as_deref() == Some(digest.as_str()) {
        return Ok(());
    }
    state.suggestions = next;
    state.suggested_from = Some(digest);
    let state = serde_json::to_value(&state).expect("model state serializes");
    GroupingRepository::set_model_state(db, loaded.model.id, &state).await?;
    loaded.model.state = state;
    Ok(())
}

/// An unnamed person (without manual tags) whose hinted faces agree (`people::naming_hint`) takes
/// the hint's name, and its identity for an identity hint (§14): the label is slugified, a free
/// name is kept as the display name at the primary path. Returns the people whose hints conflict,
/// as suggestions.
async fn name_from_hints(
    db: &PgPool,
    loaded: &LoadedModel,
    decided: &Decided,
    out: &mut Grown,
) -> Result<Vec<Suggestion>, AppError> {
    let model_id = loaded.model.id;
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let unnamed: Vec<&ModelGroup> = rows
        .iter()
        .filter(|g| PersonData::from_group(g).unnamed)
        // A manual tag is the user's own naming of the person.
        .filter(|g| {
            decided
                .examples
                .get(&g.id)
                .is_none_or(|e| e.positives.is_empty())
        })
        .collect();
    if unnamed.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = unnamed.iter().map(|g| g.id).collect();
    let mut hints: HashMap<Uuid, Vec<HintWho>> = HashMap::new();
    for (g, who) in GroupingRepository::member_hints(db, model_id, &ids).await? {
        hints.entry(g).or_default().push(who);
    }
    let conflicts: Vec<Suggestion> = unnamed
        .iter()
        .filter_map(|g| {
            let hints = people::hint_conflict(hints.get(&g.id)?)?;
            Some(Suggestion::HintConflict { group: g.id, hints })
        })
        .collect();
    let paths: HashMap<Uuid, String> = rows
        .iter()
        .zip(board::group_names(db, &loaded.model, &rows).await?)
        .filter_map(|(g, (path, _))| Some((g.id, path?)))
        .collect();
    let linked: HashSet<String> = rows
        .iter()
        .filter_map(|g| PersonData::from_group(g).identity)
        .collect();
    let mut taken: HashSet<String> = rows
        .iter()
        .filter(|g| g.parent_id.is_none())
        .map(|g| g.slug.clone())
        .collect();
    let user_id = loaded.model.user_id;
    let trees = super::trees(db, user_id).await?;
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    for g in unnamed {
        let Some(who) = hints.get(&g.id).and_then(|h| people::naming_hint(h)) else {
            continue;
        };
        let Some(text) = who.text() else { continue };
        // A taken label is likely the same person: left to a merge, not a `_2`. No label at all
        // (`李`): the free label stays, with the name as display name.
        let slug = match name_slug(text) {
            Some(s)
                if taken.contains(&s)
                    || board::label_taken(loaded.groups(), &trees, model_id, None, &s) =>
            {
                continue;
            }
            s => s,
        };
        let display = validate_display_name(text)
            .ok()
            .filter(|d| matches!(who, HintWho::Name(_)) && slug.as_deref() != Some(d.as_str()));
        match (paths.get(&g.id), &slug) {
            (Some(old), _) => {
                let path = match &slug {
                    Some(s) => old
                        .rsplit_once('.')
                        .map_or(s.clone(), |(p, _)| format!("{p}.{s}")),
                    None => old.clone(),
                };
                move_metadata(&mut tx, user_id, old, &path).await?;
                let named = TagMetadataRepository::find_many(&mut *tx, user_id, &[path.clone()])
                    .await?
                    .iter()
                    .any(|m| m.display_name.is_some());
                if display.is_some() && !named {
                    set_display_name(&mut tx, user_id, &path, display).await?;
                } else if slug.is_none() {
                    continue;
                }
            }
            (None, None) => continue,
            (None, Some(_)) => {}
        }
        let mut data = PersonData::from_group(g);
        data.unnamed = false;
        if let HintWho::Identity(i) = &who
            && !linked.contains(i)
        {
            data.identity = Some(i.clone());
        }
        let data = serde_json::to_value(&data).expect("person data serializes");
        let patch = GroupPatch {
            slug: slug.as_deref(),
            data: Some(&data),
            ..Default::default()
        };
        GroupingRepository::update_group(&mut *tx, model_id, g.id, &patch).await?;
        let members = GroupingRepository::member_pictures(&mut *tx, model_id, &[g.id]).await?;
        PipelineRepository::invalidate(&mut *tx, &members).await?;
        taken.extend(slug);
        out.regrouped = true;
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(conflicts)
}

/// A person without prototypes, manually tagged but unplaced on ≥ 3 pictures, takes the face those
/// pictures share as its first prototypes.
async fn bootstrap(db: &PgPool, loaded: &mut LoadedModel, out: &mut Grown) -> Result<(), AppError> {
    let model_id = loaded.model.id;
    let pending: Vec<(Uuid, Vec<Uuid>)> = GroupingRepository::face_unknown(db, model_id)
        .await?
        .into_iter()
        .filter(|(p, pics)| pics.len() >= 3 && loaded.people().is_some_and(|m| !m.known(*p)))
        .collect();
    for (person, pictures) in pending {
        let faces = MlRepository::faces(db, &pictures, MODEL_SET).await?;
        let derived = GroupingRepository::derived(db, model_id, Some(&pictures)).await?;
        let model = loaded.people().expect("a people model");
        // Candidates: free or automatically placed faces.
        let candidates: Vec<Vec<(Uuid, Vec<f32>)>> = pictures
            .iter()
            .map(|pid| {
                let fixed: HashSet<Uuid> = derived
                    .get(pid)
                    .into_iter()
                    .flatten()
                    .filter(|m| m.how != How::Auto)
                    .filter_map(|m| m.face_id)
                    .collect();
                faces
                    .get(pid)
                    .into_iter()
                    .flatten()
                    .filter(|f| !fixed.contains(&f.id) && !model.flags.contains(&f.id))
                    .filter(|f| !matches!(model.pins.get(&f.id), Some(Pin::Person(_))))
                    .map(|f| (f.id, f.embedding.clone()))
                    .collect()
            })
            .collect();
        let Some(kept) = people::bootstrap(&candidates) else {
            continue;
        };
        let chosen: Vec<(Uuid, Vec<f32>)> = candidates
            .into_iter()
            .flatten()
            .filter(|(id, _)| kept.contains(id))
            .collect();
        let protos = medoid_prototypes(chosen).await?;
        set_prototypes(db, loaded, person, protos).await?;
        out.changed.push(person);
        out.pictures.extend(pictures);
    }
    Ok(())
}

async fn medoid_prototypes(faces: Vec<(Uuid, Vec<f32>)>) -> Result<Vec<Prototype>, AppError> {
    tokio::task::spawn_blocking(move || {
        people::medoids(&faces, MAX_PROTOTYPES)
            .into_iter()
            .map(|(face, vector)| Prototype { face, vector })
            .collect()
    })
    .await
    .map_err(|e| AppError::InternalServerError(e.to_string()))
}

/// HDBSCAN over the pool proposes `Person_N` (§7.1): when the user's backlog is drained, else at
/// most hourly, and only for a pool that changed (vectors are loaded only then).
async fn discover(db: &PgPool, loaded: &mut LoadedModel, out: &mut Grown) -> Result<(), AppError> {
    let model = &loaded.model;
    let mut state = ModelState::read(&model.state);
    let now = Utc::now().naive_utc();
    let hourly = state
        .discovered_at
        .is_none_or(|t| now - t >= DISCOVERY_EVERY);
    if !hourly
        && MlRepository::status_counts(db, Some(model.user_id))
            .await?
            .pending
            > 0
    {
        return Ok(());
    }
    let mut ids = GroupingRepository::pool_faces(db, model, MODEL_SET, DISCOVERY_POOL_MAX).await?;
    ids.sort();
    let digest = {
        let mut h = Sha256::new();
        let t = thresholds::get();
        h.update(t.sim_auto.to_le_bytes());
        h.update(t.sim_merge.to_le_bytes());
        ids.iter().for_each(|id| h.update(id.as_bytes()));
        hex::encode(&h.finalize()[..16])
    };
    if state.discovered_pool.as_deref() == Some(digest.as_str()) {
        return Ok(());
    }
    let pool = MlRepository::face_embeddings(db, &ids).await?;
    let existing: Vec<Vec<f32>> = loaded
        .people()
        .map(|p| p.persons.values().flatten().cloned().collect())
        .unwrap_or_default();
    let merge_at = thresholds::get().sim_merge;
    let clusters = tokio::task::spawn_blocking(move || {
        people::discover(&pool)
            .into_iter()
            .map(|c| {
                let protos = people::medoids(&c, MAX_PROTOTYPES);
                (c, protos)
            })
            // Close to an existing person: its faces are that person's to take, not a new one.
            .filter(|(_, protos)| {
                protos
                    .first()
                    .is_some_and(|(_, m)| existing.iter().all(|e| dot(e, m) < merge_at))
            })
            .map(|(_, protos)| protos)
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let rows = GroupingRepository::list_groups(db, model.id).await?;
    let taken = |slug: &str| rows.iter().any(|g| g.parent_id.is_none() && g.slug == slug);
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    for protos in clusters {
        let slug = loop {
            state.persons_named += 1;
            let s = format!("Person_{}", state.persons_named);
            if !taken(&s) {
                break s;
            }
        };
        let data = PersonData {
            unnamed: true,
            prototypes: protos
                .into_iter()
                .map(|(face, vector)| Prototype { face, vector })
                .collect(),
            ..Default::default()
        };
        let data = serde_json::to_value(data).expect("person data serializes");
        let g = GroupingRepository::create_group(&mut *tx, model.id, &slug, None, &data).await?;
        out.changed.push(g.id);
        out.regrouped = true;
    }
    state.discovered_at = Some(now);
    state.discovered_pool = Some(digest);
    let state = serde_json::to_value(&state).expect("model state serializes");
    GroupingRepository::set_model_state(&mut *tx, model.id, &state).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    loaded.model.state = state;
    Ok(())
}

/// Unnamed people (without manual tags) within `SIM_MERGE` of a named person merge into it.
async fn auto_merge(
    db: &PgPool,
    loaded: &LoadedModel,
    decided: &Decided,
    out: &mut Grown,
) -> Result<(), AppError> {
    let rows: Vec<ModelGroup> = GroupingRepository::list_groups(db, loaded.model.id).await?;
    let merges = people::merges(&merge_candidates(&rows, decided));
    if merges.is_empty() {
        return Ok(());
    }
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let mut moved: HashMap<Uuid, Uuid> = HashMap::new();
    for (from, into) in merges {
        out.pictures
            .extend(GroupingRepository::member_pictures(&mut *tx, loaded.model.id, &[from]).await?);
        merge(&mut tx, loaded.model.kind, loaded.model.id, from, into).await?;
        moved.insert(from, into);
        if !out.changed.contains(&into) {
            out.changed.push(into);
        }
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    out.changed.retain(|p| !moved.contains_key(p));
    out.regrouped = true;
    Ok(())
}
