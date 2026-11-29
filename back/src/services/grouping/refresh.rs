//! The model routine's work (feature 40 §7): seed groups, learn probes, re-solve the in-scope
//! pictures, diff the derived cache, and invalidate only the pictures whose placements flipped.

use super::{LoadedModel, load_model, trees};
use crate::domain::grouping::concepts::{Examples, PROBE_BACKGROUND, Probe};
use crate::domain::grouping::{GroupingKind, Member, differs};
use crate::domain::tag::TagPath;
use crate::repository::grouping::{
    DerivedRow, GroupingRepository, PageFilter, ScopeQuery, ScopedPicture,
};
use crate::repository::pipeline::PipelineRepository;
use crate::services::ml::text::TextEncoder;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_ml::MODEL_SET;
use sqlx::PgPool;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

const PAGE: i64 = 1000;

/// What one refresh changed.
#[derive(Debug, Default)]
pub struct Refresh {
    pub user_id: Uuid,
    pub seeded: u64,
    /// Probes trained or dropped (each makes the run a full re-solve).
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
struct Decided {
    examples: HashMap<Uuid, Examples>,
    seeds: Vec<String>,
}

/// Refresh `model_id` over every in-scope picture, or only `pictures` (a picture-level wake);
/// `None` when the model no longer exists. A changed probe widens the run to every picture.
/// Refuses while a prompt cannot be embedded.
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
        report.seeded = GroupingRepository::seed_top_groups(db, model_id, &decided.seeds).await?;
        loaded = load_model(db, text, loaded.model, &trees).await?;
        decided = read_decided(db, &loaded, &rejections, false).await?;
    }
    let learned = match loaded.model.kind {
        GroupingKind::Concepts => learn(db, &mut loaded, &rejections, decided).await?,
        GroupingKind::People | GroupingKind::Timeline => Learned {
            probes: Vec::new(),
            rescore: false,
        },
    };
    report.learned = learned.probes.len();
    // A changed probe rescores every picture: learning is retroactive (§7.2).
    let pictures = pictures.filter(|_| !learned.rescore);
    let solved = solve_all(db, &loaded, &rejections, pictures).await?;

    let derived = GroupingRepository::derived(db, model_id, pictures).await?;
    let pictures: BTreeSet<Uuid> = derived
        .keys()
        .chain(solved.members.keys())
        .copied()
        .collect();
    let none = Vec::new();
    let mut rewrite = Vec::new();
    let mut flipped: HashSet<Uuid> = HashSet::new();
    for pid in pictures {
        let new = solved.members.get(&pid).unwrap_or(&none);
        let old = derived.get(&pid).unwrap_or(&none);
        let placed: Vec<_> = old.iter().map(|m| (m.group_id, m.how)).collect();
        if differs(new, &placed, &[]) {
            flipped.insert(pid);
            rewrite.push(pid);
        } else if new.iter().any(|m| !old.contains(m)) {
            rewrite.push(pid);
        }
    }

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

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    for (group_id, probe) in &learned.probes {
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
    GroupingRepository::refresh_member_counts(&mut *tx, model_id).await?;
    if !rewrite.is_empty() || learned.rescore {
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
    if !crossed.is_empty() {
        flipped.extend(GroupingRepository::member_pictures(&mut *tx, model_id, &crossed).await?);
        flipped.extend(
            derived
                .iter()
                .filter(|(_, ms)| ms.iter().any(|m| crossed.contains(&m.group_id)))
                .map(|(pid, _)| *pid),
        );
    }
    let flipped: Vec<Uuid> = flipped.into_iter().collect();
    PipelineRepository::invalidate(&mut *tx, &flipped).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    report.rewritten = rewrite.len();
    report.flipped = flipped.len();
    Ok(Some(report))
}

/// Page through the in-scope pictures matching `filter`.
async fn for_each_page(
    db: &PgPool,
    loaded: &LoadedModel,
    filter: PageFilter<'_>,
    embeddings: bool,
    mut f: impl FnMut(ScopedPicture),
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
        page.into_iter().for_each(&mut f);
        match next.flatten() {
            Some(last) => after = last,
            None => return Ok(()),
        }
    }
}

/// Examples come from analysed pictures only; `embeddings` loads their vectors (else ids only,
/// enough for the digest).
async fn read_decided(
    db: &PgPool,
    loaded: &LoadedModel,
    rejections: &HashMap<Uuid, HashSet<Uuid>>,
    embeddings: bool,
) -> Result<Decided, AppError> {
    let mut out = Decided::default();
    for_each_page(db, loaded, PageFilter::Decided, embeddings, |p| {
        let manual: Vec<TagPath> = p.manual.iter().map(TagPath::from_ltree).collect();
        let d = loaded.decisions(&manual, rejections.get(&p.id).cloned().unwrap_or_default());
        for s in d.seeds {
            if !out.seeds.contains(&s) {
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
    })
    .await?;
    Ok(out)
}

/// Probes to write (`None`: back to zero-shot), and whether any changes scores.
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
    let ids: Vec<Uuid> = loaded.concepts.concepts.keys().copied().collect();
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
    decided: Decided,
) -> Result<Learned, AppError> {
    let examples = with_siblings(loaded, decided.examples);
    let stale: Vec<(Uuid, Option<String>)> = loaded
        .concepts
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
    let mut out = Learned {
        probes: Vec::new(),
        rescore: false,
    };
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
    let jobs: Vec<_> = stale
        .into_iter()
        .map(|(id, digest)| {
            let parent = loaded.groups().get(id).and_then(|n| n.parent_id);
            let prompts = loaded.concepts.concepts[&id].prompts.clone();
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
    for (id, probe) in trained {
        let concept = loaded.concepts.concepts.get_mut(&id).expect("listed above");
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
) -> Result<Solved, AppError> {
    let mut out = Solved {
        members: HashMap::new(),
        shadowed: Vec::new(),
    };
    let filter = pictures.map_or(PageFilter::All, PageFilter::Ids);
    for_each_page(db, loaded, filter, true, |p| {
        let manual: Vec<TagPath> = p.manual.iter().map(TagPath::from_ltree).collect();
        let rejected = rejections.get(&p.id).cloned().unwrap_or_default();
        let d = loaded.decisions(&manual, rejected.clone());
        out.shadowed
            .extend(rejected.difference(&d.rejected).map(|g| (p.id, *g)));
        let members = loaded.solve(p.embedding.as_deref(), &d);
        if !members.is_empty() {
            out.members.insert(p.id, members);
        }
    })
    .await?;
    Ok(out)
}
