//! The model routine's work (feature 40 §7): seed groups, re-solve every in-scope picture, diff the
//! derived cache, and invalidate only the pictures whose placements flipped.

use super::{LoadedModel, load_model, trees};
use crate::domain::grouping::{Member, differs};
use crate::domain::tag::TagPath;
use crate::repository::grouping::{DerivedRow, GroupingRepository};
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
    pub rewritten: usize,
    /// Pictures invalidated for the pipeline.
    pub flipped: usize,
}

struct Solved {
    members: HashMap<Uuid, Vec<Member>>,
    seeds: Vec<String>,
    /// Rejections a manual tag now overrides: garbage (§10.3).
    shadowed: Vec<(Uuid, Uuid)>,
}

/// Refresh `model_id` over every in-scope picture, or only `pictures` (a picture-level wake);
/// `None` when the model no longer exists. Refuses while a prompt cannot be embedded.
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
    let rejections = GroupingRepository::rejections(db, model_id, pictures).await?;
    let mut loaded = load_model(db, text, model, &trees).await?;
    if loaded.unembedded > 0 {
        return Err(AppError::ServiceUnavailable(
            "prompt embeddings unavailable: not refreshing".into(),
        ));
    }
    let mut solved = solve_all(db, &loaded, &rejections, pictures).await?;
    let mut report = Refresh {
        user_id,
        ..Default::default()
    };
    if !solved.seeds.is_empty() {
        report.seeded = GroupingRepository::seed_top_groups(db, model_id, &solved.seeds).await?;
        loaded = load_model(db, text, loaded.model, &trees).await?;
        solved = solve_all(db, &loaded, &rejections, pictures).await?;
    }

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

/// Solve the live in-scope pictures (all, or `pictures`), streaming by id (§7.2 "retroactive").
async fn solve_all(
    db: &PgPool,
    loaded: &LoadedModel,
    rejections: &HashMap<Uuid, HashSet<Uuid>>,
    pictures: Option<&[Uuid]>,
) -> Result<Solved, AppError> {
    let root = loaded.primary.as_ref().map(|c| c.root.as_str());
    let mut out = Solved {
        members: HashMap::new(),
        seeds: Vec::new(),
        shadowed: Vec::new(),
    };
    let mut after = Uuid::nil();
    loop {
        let page = GroupingRepository::scoped_page(
            db,
            &loaded.model,
            root,
            MODEL_SET,
            pictures,
            after,
            PAGE,
        )
        .await?;
        for p in &page {
            let manual: Vec<TagPath> = p.manual.iter().map(TagPath::from_ltree).collect();
            let rejected = rejections.get(&p.id).cloned().unwrap_or_default();
            let d = loaded.decisions(&manual, rejected.clone());
            out.shadowed
                .extend(rejected.difference(&d.rejected).map(|g| (p.id, *g)));
            for s in &d.seeds {
                if !out.seeds.contains(s) {
                    out.seeds.push(s.clone());
                }
            }
            let members = loaded.solve(p.embedding.as_deref(), &d);
            if !members.is_empty() {
                out.members.insert(p.id, members);
            }
        }
        match page.last() {
            Some(last) if page.len() as i64 == PAGE => after = last.id,
            _ => return Ok(out),
        }
    }
}
