//! The model routine's work (feature 40 §7): seed, learn, re-solve the in-scope pictures, diff the
//! derived cache, and invalidate only the pictures whose placements flipped.

use super::people::{self as learn_people, Grown};
use super::{LoadedModel, PictureInput, load_model, trees};
use crate::domain::grouping::concepts::{Examples, PROBE_BACKGROUND, Probe};
use crate::domain::grouping::people::Face;
use crate::domain::grouping::{GroupingKind, Groups, Member, Seed, differs};
use crate::domain::tag::TagPath;
use crate::repository::grouping::{
    DerivedRow, GroupingRepository, PageFilter, ScopeQuery, ScopedPicture,
};
use crate::repository::ml::MlRepository;
use crate::repository::pipeline::PipelineRepository;
use crate::repository::user_settings::UserSettingsRepository;
use crate::services::ml::text::TextEncoder;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_ml::MODEL_SET;
use serde_json::json;
use sqlx::PgPool;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

const PAGE: i64 = 1000;
/// Re-solve rounds per run while person prototypes keep changing; the rest converges on the next
/// wake (the handshake).
const MAX_ROUNDS: usize = 4;

/// What one refresh changed.
#[derive(Debug, Default)]
pub struct Refresh {
    pub user_id: Uuid,
    pub seeded: u64,
    /// Probes trained or dropped, or persons whose prototypes changed.
    pub learned: usize,
    pub rewritten: usize,
    /// Pictures invalidated for the pipeline.
    pub flipped: usize,
}

struct Solved {
    members: HashMap<Uuid, Vec<Member>>,
    /// Rejections a manual tag now overrides: garbage (§10.3).
    shadowed: Vec<(Uuid, Uuid)>,
}

/// The decided pictures (a manual tag under the primary root or a rejection), as examples per
/// group, and the labels awaiting a seeded group.
#[derive(Default)]
pub(super) struct Decided {
    pub examples: HashMap<Uuid, Examples>,
    pub seeds: Vec<Seed>,
}

/// Refresh `model_id` over every in-scope picture, or only `pictures` (a picture-level wake);
/// `None` when the model is gone. Refuses while a prompt cannot be embedded (§7, §19 phases 3–6).
#[tracing::instrument(skip(db, text, pictures), fields(pictures = pictures.map(<[Uuid]>::len)))]
pub async fn refresh_model(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    model_id: Uuid,
    pictures: Option<&[Uuid]>,
) -> Result<Option<Refresh>, AppError> {
    let Some(model) = GroupingRepository::get_model(db, model_id).await? else {
        return Ok(None);
    };
    let user_id = model.user_id;
    // No picture to re-solve: only the people grow (`ModelRoutines::wake_grow`).
    if pictures.is_some_and(<[Uuid]>::is_empty) && model.kind != GroupingKind::People {
        return Ok(Some(Refresh { user_id, ..Default::default() }));
    }
    if model.kind == GroupingKind::People
        && !UserSettingsRepository::faces_enabled(db, user_id).await?
    {
        return Ok(None);
    }
    let trees = trees(db, user_id).await?;
    let mut loaded = load_model(db, text, model, &trees).await?;
    if loaded.unembedded > 0 {
        return Err(AppError::ServiceUnavailable(
            "prompt embeddings unavailable: not refreshing".into(),
        ));
    }
    let rejections = GroupingRepository::rejections(db, model_id, None).await?;
    let mut report = Refresh {
        user_id,
        ..Default::default()
    };
    let mut decided = read_decided(db, &loaded, &rejections, false).await?;
    if !decided.seeds.is_empty() {
        let seeds: Vec<(String, serde_json::Value)> = decided
            .seeds
            .iter()
            .map(|s| {
                let data = match (&s.category, loaded.model.kind) {
                    // A new label: an event of exactly its tagged pictures (§7.3).
                    (_, GroupingKind::Timeline) => json!({ "kind": "event", "manual": true }),
                    (Some(c), _) => json!({ "category": c }),
                    (None, _) => json!({}),
                };
                (s.slug.clone(), data)
            })
            .collect();
        report.seeded = GroupingRepository::seed_top_groups(db, model_id, &seeds).await?;
        loaded = load_model(db, text, loaded.model, &trees).await?;
        decided = read_decided(db, &loaded, &rejections, false).await?;
    }
    let learned = match loaded.model.kind {
        GroupingKind::Concepts => learn(db, &mut loaded, &rejections, &decided).await?,
        GroupingKind::People | GroupingKind::Timeline => Learned::default(),
    };
    report.learned = learned.probes.len();
    // Timeline: the whole partition is recomputed, so every picture is re-solved against it.
    let mut flipped_all: HashSet<Uuid> = HashSet::new();
    let partition = match loaded.model.kind {
        GroupingKind::Timeline => {
            let p = super::timeline::refresh_partition(db, &loaded, &rejections).await?;
            report.learned += p.changed;
            flipped_all.extend(p.flipped);
            loaded = load_model(db, text, loaded.model, &trees).await?;
            Some(p.members)
        }
        _ => None,
    };

    let old_counts: HashMap<Uuid, i32> = loaded
        .groups()
        .iter()
        .map(|g| (g.id, g.member_count))
        .collect();
    let mins: Vec<i32> = trees
        .iter()
        .filter(|t| t.config.model_id == model_id && t.config.min_group_size > 1)
        .map(|t| t.config.min_group_size)
        .collect();

    // A changed probe rescores every picture: learning is retroactive (§7.2).
    let mut targets: Option<Vec<Uuid>> = pictures
        .filter(|_| !learned.rescore && partition.is_none())
        .map(<[Uuid]>::to_vec);
    let mut probes = Some(learned.probes);
    let mut grown = false;
    let mut touched_all: HashSet<Uuid> = HashSet::new();
    let mut pending: Option<Vec<Uuid>> = None;
    for round_no in 0..MAX_ROUNDS {
        let round = resolve(
            db,
            &loaded,
            &rejections,
            targets.as_deref(),
            probes.take(),
            partition.as_ref(),
        )
        .await?;
        report.rewritten += round.rewritten;
        flipped_all.extend(round.flipped);
        if loaded.people().is_none() {
            break;
        }
        // People: rebuild the prototypes of the people whose placements moved (§7.1).
        let touched: Vec<Uuid> = match targets {
            None => loaded.groups().iter().map(|g| g.id).collect(),
            Some(_) => round.touched.into_iter().collect(),
        };
        touched_all.extend(&touched);
        let mut changed = learn_people::refresh_prototypes(db, &mut loaded, &touched).await?;
        let mut extra = Vec::new();
        // Once prototypes settle: bootstrap, discovery and auto-merge (§7.1).
        if changed.is_empty() && !grown {
            grown = true;
            let g: Grown = learn_people::grow(db, &mut loaded, &decided).await?;
            if g.regrouped {
                loaded = load_model(db, text, loaded.model, &trees).await?;
            }
            changed = learn_people::refresh_prototypes(db, &mut loaded, &g.changed).await?;
            for p in g.changed {
                if !changed.contains(&p) {
                    changed.push(p);
                }
            }
            extra = g.pictures;
        }
        report.learned += changed.len();
        if changed.is_empty() && extra.is_empty() {
            break;
        }
        targets = learn_people::affected(db, &loaded, &changed, &decided)
            .await?
            .map(|mut next| {
                next.extend(extra);
                next.sort();
                next.dedup();
                next
            });
        if round_no + 1 == MAX_ROUNDS {
            // Out of rounds: the pipeline re-solves the rest and its handshake wakes us for them.
            pending = Some(match &targets {
                Some(t) => t.clone(),
                None => GroupingRepository::member_pictures(db, model_id, &[]).await?,
            });
        }
    }

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    if let Some(rest) = pending.filter(|r| !r.is_empty()) {
        PipelineRepository::invalidate(&mut *tx, &rest).await?;
        flipped_all.extend(rest);
    }
    GroupingRepository::refresh_member_counts(&mut *tx, model_id).await?;
    if partition.is_some() {
        GroupingRepository::refresh_timeline_covers(&mut tx, model_id).await?;
        // `abroad_only` compares with the largest zone's country: a new one re-projects everything.
        let rows = GroupingRepository::list_groups(&mut *tx, model_id).await?;
        let main = Groups::from_rows(&loaded.model, &rows);
        if main.main_country() != loaded.groups().main_country() {
            let all = GroupingRepository::member_pictures(&mut *tx, model_id, &[]).await?;
            PipelineRepository::invalidate(&mut *tx, &all).await?;
            flipped_all.extend(all);
        }
    } else if report.rewritten > 0 || learned.rescore || !touched_all.is_empty() {
        GroupingRepository::refresh_covers(&mut *tx, model_id).await?;
    }
    // A group crossing a tree's `min_group_size` flips every one of its members.
    let crossed: Vec<Uuid> = GroupingRepository::list_groups(&mut *tx, model_id)
        .await?
        .iter()
        .filter(|g| {
            let old = old_counts.get(&g.id).copied().unwrap_or(0);
            mins.iter().any(|&m| (old >= m) != (g.member_count >= m))
        })
        .map(|g| g.id)
        .collect();
    let mut crossed_flips = Vec::new();
    if !crossed.is_empty() {
        crossed_flips = GroupingRepository::member_pictures(&mut *tx, model_id, &crossed).await?;
        crossed_flips.retain(|p| !flipped_all.contains(p));
        PipelineRepository::invalidate(&mut *tx, &crossed_flips).await?;
    }
    tx.commit().await.map_err(map_sqlx_error)?;
    report.flipped = flipped_all.len() + crossed_flips.len();
    Ok(Some(report))
}

/// One round's outcome.
struct Round {
    rewritten: usize,
    flipped: Vec<Uuid>,
    /// Groups in the old or new members of the rewritten pictures.
    touched: HashSet<Uuid>,
}

/// Solve `targets` (all when `None`), rewrite the rows that changed and invalidate the flipped
/// pictures, in one transaction (with the round's probes, when given). The solve's prior is the
/// derived cache, or the timeline `partition`.
async fn resolve(
    db: &PgPool,
    loaded: &LoadedModel,
    rejections: &HashMap<Uuid, HashSet<Uuid>>,
    targets: Option<&[Uuid]>,
    probes: Option<Vec<(Uuid, Option<Probe>)>>,
    partition: Option<&HashMap<Uuid, Vec<Member>>>,
) -> Result<Round, AppError> {
    let model_id = loaded.model.id;
    let derived = GroupingRepository::derived(db, model_id, targets).await?;
    let solved = solve_all(
        db,
        loaded,
        rejections,
        targets,
        partition.unwrap_or(&derived),
    )
    .await?;
    let pictures: BTreeSet<Uuid> = derived
        .keys()
        .chain(solved.members.keys())
        .copied()
        .collect();
    let none = Vec::new();
    let mut rewrite = Vec::new();
    let mut flipped = Vec::new();
    let mut touched = HashSet::new();
    for pid in pictures {
        let new = solved.members.get(&pid).unwrap_or(&none);
        let old = derived.get(&pid).unwrap_or(&none);
        let flip = differs(new, old, &[]);
        if flip || new.iter().any(|m| !old.contains(m)) {
            rewrite.push(pid);
            touched.extend(new.iter().chain(old).map(|m| m.group_id));
        }
        if flip {
            flipped.push(pid);
        }
    }
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    for (group_id, probe) in probes.iter().flatten() {
        let value = probe
            .as_ref()
            .map(|p| serde_json::to_value(p).expect("probe serializes"));
        GroupingRepository::set_group_data_key(
            &mut *tx,
            model_id,
            *group_id,
            "probe",
            value.as_ref(),
        )
        .await?;
    }
    for chunk in rewrite.chunks(PAGE as usize) {
        let rows: Vec<DerivedRow> = chunk
            .iter()
            .flat_map(|pid| {
                solved
                    .members
                    .get(pid)
                    .into_iter()
                    .flatten()
                    .map(|m| DerivedRow {
                        picture_id: *pid,
                        member: m.clone(),
                    })
            })
            .collect();
        GroupingRepository::replace_derived(&mut *tx, model_id, chunk, &rows).await?;
    }
    GroupingRepository::delete_rejections(&mut *tx, model_id, &solved.shadowed).await?;
    PipelineRepository::invalidate(&mut *tx, &flipped).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(Round {
        rewritten: rewrite.len(),
        flipped,
        touched,
    })
}

/// Page through the in-scope pictures matching `filter`; with `faces`, each page's faces come along
/// (by picture).
pub(super) async fn for_each_page(
    db: &PgPool,
    loaded: &LoadedModel,
    filter: PageFilter<'_>,
    embeddings: bool,
    faces: bool,
    mut f: impl FnMut(ScopedPicture, &HashMap<Uuid, Vec<Face>>),
) -> Result<(), AppError> {
    let sq = ScopeQuery {
        root: loaded.primary.as_ref().map(|c| c.root.as_str()),
        model_set: MODEL_SET,
        filter,
        embeddings,
    };
    let mut after = Uuid::nil();
    loop {
        let page = GroupingRepository::scoped_page(db, &loaded.model, &sq, after, PAGE).await?;
        let next = (page.len() as i64 == PAGE).then(|| page.last().map(|p| p.id));
        let by_picture = if faces {
            let ids: Vec<Uuid> = page.iter().filter(|p| p.analysed).map(|p| p.id).collect();
            MlRepository::faces(db, &ids, MODEL_SET).await?
        } else {
            HashMap::new()
        };
        page.into_iter().for_each(|p| f(p, &by_picture));
        match next.flatten() {
            Some(last) => after = last,
            None => return Ok(()),
        }
    }
}

/// Examples come from analysed pictures only; `embeddings` loads their vectors (else ids only,
/// enough for the digest and for people).
pub(super) async fn read_decided(
    db: &PgPool,
    loaded: &LoadedModel,
    rejections: &HashMap<Uuid, HashSet<Uuid>>,
    embeddings: bool,
) -> Result<Decided, AppError> {
    let mut out = Decided::default();
    for_each_page(
        db,
        loaded,
        PageFilter::Decided,
        embeddings,
        false,
        |p, _| {
            let manual: Vec<TagPath> = p.manual.iter().map(TagPath::from_ltree).collect();
            let d = loaded.decisions(p.id, &manual, rejections.get(&p.id).cloned().unwrap_or_default());
            for s in d.seeds {
                if !out.seeds.iter().any(|o| o.slug == s.slug) {
                    out.seeds.push(s);
                }
            }
            if !p.analysed {
                return;
            }
            let e = p.embedding.unwrap_or_default();
            for g in &d.asserted {
                let ex = out.examples.entry(*g).or_default();
                ex.positives.push((p.id, e.clone()));
            }
            for g in &d.rejected {
                let ex = out.examples.entry(*g).or_default();
                ex.rejections.push((p.id, e.clone()));
            }
        },
    )
    .await?;
    Ok(out)
}

/// Probes to write (`None`: back to zero-shot), and whether any changes scores.
#[derive(Default)]
struct Learned {
    probes: Vec<(Uuid, Option<Probe>)>,
    rescore: bool,
}

/// Each concept's examples gain its siblings' positives (§7.2: children compete under one parent).
fn with_siblings(
    loaded: &LoadedModel,
    mut examples: HashMap<Uuid, Examples>,
) -> HashMap<Uuid, Examples> {
    let groups = loaded.groups();
    let ids: Vec<Uuid> = groups.iter().map(|n| n.id).collect();
    for id in ids {
        let parent = groups.get(id).and_then(|n| n.parent_id);
        let own: HashSet<Uuid> = examples
            .get(&id)
            .map(|e| e.positives.iter().map(|(p, _)| *p).collect())
            .unwrap_or_default();
        let mut seen = own.clone();
        let siblings: Vec<(Uuid, Vec<f32>)> = groups
            .children(parent)
            .filter(|n| n.id != id)
            .filter_map(|n| examples.get(&n.id))
            .flat_map(|e| e.positives.iter())
            .filter(|(p, _)| seen.insert(*p))
            .cloned()
            .collect();
        examples.entry(id).or_default().siblings = siblings;
    }
    examples
}

/// Retrain the probes whose examples changed (§7.2) and apply them to `loaded`.
async fn learn(
    db: &PgPool,
    loaded: &mut LoadedModel,
    rejections: &HashMap<Uuid, HashSet<Uuid>>,
    decided: &Decided,
) -> Result<Learned, AppError> {
    let Some(concepts) = loaded.concepts() else {
        return Ok(Learned::default());
    };
    let examples = with_siblings(loaded, decided.examples.clone());
    let stale: Vec<(Uuid, Option<String>)> = concepts
        .concepts
        .iter()
        .filter_map(|(id, c)| {
            let digest = examples
                .get(id)
                .filter(|e| e.learnable())
                .map(|e| e.digest(&c.prompts));
            let stored = c.probe.as_ref().map(|p| p.examples.as_str());
            (digest.as_deref() != stored).then_some((*id, digest))
        })
        .collect();
    let mut out = Learned::default();
    if stale.is_empty() {
        return Ok(out);
    }
    let mut examples = HashMap::new();
    // Background per parent: where the concept is scored (§7.2 hierarchy).
    let mut background: HashMap<Option<Uuid>, Vec<(Uuid, Vec<f32>)>> = HashMap::new();
    if stale.iter().any(|(_, d)| d.is_some()) {
        let decided = read_decided(db, loaded, rejections, true).await?;
        examples = with_siblings(loaded, decided.examples);
        for (id, _) in stale.iter().filter(|(_, d)| d.is_some()) {
            let parent = loaded.groups().get(*id).and_then(|n| n.parent_id);
            if background.contains_key(&parent) {
                continue;
            }
            let sq = ScopeQuery {
                root: None,
                model_set: MODEL_SET,
                filter: parent.map_or(PageFilter::Analysed, PageFilter::MembersOf),
                embeddings: true,
            };
            let sample = GroupingRepository::scoped_page(
                db,
                &loaded.model,
                &sq,
                Uuid::nil(),
                PROBE_BACKGROUND,
            )
            .await?
            .into_iter()
            .filter_map(|p| Some((p.id, p.embedding?)))
            .collect();
            background.insert(parent, sample);
        }
    }
    let concepts = loaded.concepts().expect("a concepts model");
    let jobs: Vec<_> = stale
        .into_iter()
        .map(|(id, digest)| {
            let parent = loaded.groups().get(id).and_then(|n| n.parent_id);
            let prompts = concepts.concepts[&id].prompts.clone();
            let ex = examples.remove(&id).unwrap_or_default();
            (id, digest, ex, prompts, parent)
        })
        .collect();
    let trained = tokio::task::spawn_blocking(move || {
        jobs.into_iter()
            .map(|(id, digest, ex, prompts, parent)| {
                let bg = background.get(&parent).map_or(&[][..], Vec::as_slice);
                (id, digest.and_then(|d| ex.train(d, &prompts, bg)))
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|e| AppError::InternalServerError(e.to_string()))?;
    let super::KindModel::Concepts(concepts) = &mut loaded.kind else {
        unreachable!("checked above")
    };
    for (id, probe) in trained {
        let concept = concepts.concepts.get_mut(&id).expect("listed above");
        if concept.probe == probe {
            continue;
        }
        let weights = |p: &Option<Probe>| {
            p.as_ref()
                .filter(|p| p.is_trained())
                .map(|p| (p.weights.clone(), p.bias))
        };
        out.rescore |= weights(&concept.probe) != weights(&probe);
        concept.probe = probe.clone();
        out.probes.push((id, probe));
    }
    Ok(out)
}

/// Solve the live in-scope pictures (all, or `pictures`), streaming by id (§7.2 "retroactive").
async fn solve_all(
    db: &PgPool,
    loaded: &LoadedModel,
    rejections: &HashMap<Uuid, HashSet<Uuid>>,
    pictures: Option<&[Uuid]>,
    prior: &HashMap<Uuid, Vec<Member>>,
) -> Result<Solved, AppError> {
    let mut out = Solved {
        members: HashMap::new(),
        shadowed: Vec::new(),
    };
    let filter = pictures.map_or(PageFilter::All, PageFilter::Ids);
    let faces = loaded.people().is_some();
    for_each_page(db, loaded, filter, !faces, faces, |p, by_picture| {
        let manual: Vec<TagPath> = p.manual.iter().map(TagPath::from_ltree).collect();
        let rejected = rejections.get(&p.id).cloned().unwrap_or_default();
        let d = loaded.decisions(p.id, &manual, rejected.clone());
        out.shadowed
            .extend(rejected.difference(&d.rejected).map(|g| (p.id, *g)));
        let input = PictureInput {
            embedding: p.embedding.as_deref(),
            faces: p
                .analysed
                .then(|| by_picture.get(&p.id).map_or(&[][..], Vec::as_slice)),
            prior: prior.get(&p.id).map_or(&[][..], Vec::as_slice),
        };
        let members = loaded.solve(input, &d).members;
        if !members.is_empty() {
            out.members.insert(p.id, members);
        }
    })
    .await?;
    Ok(out)
}
