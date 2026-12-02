//! The timeline routine's partition step (feature 40 §7.3): read the in-scope pictures, recompute
//! zones, events and series, write the groups, and hand the solve each picture's partition member.

use super::LoadedModel;
use super::refresh::for_each_page;
use crate::domain::geo::LatLng;
use crate::domain::grouping::timeline::{
    Kind, PriorGroup, Shot, TimelineData, TimelineSettings, partition,
};
use crate::domain::grouping::{How, Member, ModelGroup};
use crate::domain::tag::TagPath;
use crate::repository::grouping::{GroupPatch, GroupingRepository, PageFilter};
use crate::repository::pipeline::PipelineRepository;
use crate::services::ml::geo;
use archypix_common::error::{AppError, map_sqlx_error};
use chrono::NaiveDateTime;
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// One group as this run leaves it.
struct Target {
    id: Option<Uuid>,
    data: TimelineData,
    /// Index into the series targets.
    series: Option<usize>,
}

/// What one partition step did.
pub(super) struct Partitioned {
    /// Each picture's partition member: the solve's prior.
    pub members: HashMap<Uuid, Vec<Member>>,
    /// Groups created, updated or deleted.
    pub changed: usize,
    /// Members of deleted groups, invalidated (their cached rows went with the group).
    pub flipped: Vec<Uuid>,
}

/// Recompute the partition and write the model's groups. `503` while the gazetteer is unavailable.
pub(super) async fn refresh_partition(
    db: &PgPool,
    loaded: &LoadedModel,
    rejections: &HashMap<Uuid, HashSet<Uuid>>,
) -> Result<Partitioned, AppError> {
    let gazetteer = geo::gazetteer().await.ok_or(AppError::ServiceUnavailable(
        "the gazetteer is unavailable: not refreshing".into(),
    ))?;
    let geocode = |p: LatLng| gazetteer.place(p);
    let model_id = loaded.model.id;
    let settings = TimelineSettings::read(&loaded.model.settings);
    let rows = GroupingRepository::list_groups(db, model_id).await?;
    let data: HashMap<Uuid, TimelineData> = rows
        .iter()
        .filter_map(|g| Some((g.id, TimelineData::read(&g.data)?)))
        .collect();
    let auto = |g: &Uuid| {
        data.get(g)
            .is_some_and(|d| d.kind != Kind::Series && !d.manual)
    };
    let derived = GroupingRepository::derived(db, model_id, None).await?;

    let mut shots = Vec::new();
    let mut fixed: HashMap<Uuid, Vec<(NaiveDateTime, Option<LatLng>)>> = HashMap::new();
    for_each_page(db, loaded, PageFilter::All, false, false, |p, _| {
        let manual: Vec<TagPath> = p.manual.iter().map(TagPath::from_ltree).collect();
        let d = loaded.decisions(&manual, rejections.get(&p.id).cloned().unwrap_or_default());
        let asserted = d.last.filter(|g| data.contains_key(g));
        if let Some(g) = asserted {
            let points = fixed.entry(g).or_default();
            points.extend(p.captured_at.map(|at| (at, p.gps)));
        }
        let prior = asserted.filter(auto).or_else(|| {
            derived
                .get(&p.id)
                .and_then(|ms| ms.iter().map(|m| m.group_id).find(auto))
        });
        if let Some(at) = p.captured_at {
            shots.push(Shot {
                id: p.id,
                at,
                gps: p.gps,
                prior,
            });
        }
    })
    .await?;
    shots.sort_by_key(|s| (s.at, s.id));

    let priors: Vec<PriorGroup> = rows
        .iter()
        .filter_map(|g| {
            let d = data.get(&g.id).filter(|d| !d.manual)?;
            Some(PriorGroup {
                id: g.id,
                kind: d.kind,
                place: d.place.as_ref().map(|p| p.point()),
                starts_at: d.starts_at,
                ends_at: d.ends_at,
                detached: d.detached,
                parent: g.parent_id,
            })
        })
        .collect();
    let part = partition(&shots, &priors, &settings);

    let member_points = |members: &[usize]| -> Vec<(NaiveDateTime, Option<LatLng>)> {
        members
            .iter()
            .map(|&i| (shots[i].at, shots[i].gps))
            .collect()
    };
    let carry = |id: Option<Uuid>, mut d: TimelineData| {
        if let Some(old) = id.and_then(|g| data.get(&g)) {
            d.detached = old.detached;
        }
        d
    };
    let series: Vec<Target> = part
        .series
        .iter()
        .map(|s| {
            let members: Vec<usize> = s
                .events
                .iter()
                .flat_map(|&e| part.events[e].members.iter().copied())
                .collect();
            let mut d = TimelineData::describe(Kind::Series, &member_points(&members), &geocode);
            d.conflict = s.conflict;
            Target {
                id: s.id,
                data: d,
                series: None,
            }
        })
        .collect();
    let series_of: HashMap<usize, usize> = part
        .series
        .iter()
        .enumerate()
        .flat_map(|(i, s)| s.events.iter().map(move |&e| (e, i)))
        .collect();
    let mut targets: Vec<Target> = Vec::new();
    let mut priors_out: HashMap<Uuid, usize> = HashMap::new();
    for (kind, clusters) in [(Kind::Zone, &part.zones), (Kind::Event, &part.events)] {
        for (i, c) in clusters.iter().enumerate() {
            let mut d = TimelineData::describe(kind, &member_points(&c.members), &geocode);
            d.conflict = c.conflict;
            for &m in &c.members {
                priors_out.insert(shots[m].id, targets.len());
            }
            targets.push(Target {
                id: c.id,
                data: carry(c.id, d),
                series: (kind == Kind::Event)
                    .then(|| series_of.get(&i).copied())
                    .flatten(),
            });
        }
    }
    // Groups pictures are fixed in, outside the partition: manual events, and auto groups only
    // their tagged pictures still hold.
    let kept: HashSet<Uuid> = targets.iter().filter_map(|t| t.id).collect();
    for (g, members) in &fixed {
        let Some(old) = data
            .get(g)
            .filter(|d| d.kind != Kind::Series && !kept.contains(g))
        else {
            continue;
        };
        let mut d = TimelineData::describe(old.kind, members, &geocode);
        d.manual = old.manual;
        targets.push(Target {
            id: Some(*g),
            data: carry(Some(*g), d),
            series: None,
        });
    }

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let mut taken: HashSet<String> = rows.iter().map(|g| g.slug.clone()).collect();
    let mut changed = 0;
    let mut series_ids = Vec::with_capacity(series.len());
    for t in &series {
        series_ids.push(
            write(
                &mut tx,
                model_id,
                &rows,
                t,
                None,
                &settings,
                &mut taken,
                &mut changed,
            )
            .await?,
        );
    }
    let mut ids = Vec::with_capacity(targets.len());
    for t in &targets {
        let parent = t.series.map(|s| series_ids[s]);
        ids.push(
            write(
                &mut tx,
                model_id,
                &rows,
                t,
                parent,
                &settings,
                &mut taken,
                &mut changed,
            )
            .await?,
        );
    }
    let live: HashSet<Uuid> = series_ids.iter().chain(&ids).copied().collect();
    let gone: Vec<Uuid> = rows
        .iter()
        .filter(|g| data.contains_key(&g.id) && !live.contains(&g.id))
        .map(|g| g.id)
        .collect();
    let flipped = match gone.is_empty() {
        true => Vec::new(),
        false => GroupingRepository::member_pictures(&mut *tx, model_id, &gone).await?,
    };
    PipelineRepository::invalidate(&mut *tx, &flipped).await?;
    for g in &gone {
        GroupingRepository::delete_group(&mut *tx, model_id, *g).await?;
    }
    tx.commit().await.map_err(map_sqlx_error)?;

    let members = priors_out
        .into_iter()
        .map(|(p, t)| (p, vec![Member::new(ids[t], How::Auto, None)]))
        .collect();
    Ok(Partitioned {
        members,
        changed: changed + gone.len(),
        flipped,
    })
}

/// Create the target's group (a fresh, unique name) or update its data and parent when they
/// changed; returns its id.
#[allow(clippy::too_many_arguments)]
async fn write(
    conn: &mut PgConnection,
    model_id: Uuid,
    rows: &[ModelGroup],
    t: &Target,
    parent: Option<Uuid>,
    settings: &TimelineSettings,
    taken: &mut HashSet<String>,
    changed: &mut usize,
) -> Result<Uuid, AppError> {
    let value = serde_json::to_value(&t.data).expect("timeline data serializes");
    let Some(id) = t.id else {
        let base = settings.name(&t.data);
        let slug = (1..)
            .map(|n| match n {
                1 => base.clone(),
                n => format!("{base}_{n}"),
            })
            .find(|s| !taken.contains(s))
            .expect("a free suffix");
        taken.insert(slug.clone());
        *changed += 1;
        return Ok(
            GroupingRepository::create_group(&mut *conn, model_id, &slug, parent, &value)
                .await?
                .id,
        );
    };
    let old = rows.iter().find(|g| g.id == id);
    if old.is_none_or(|g| g.parent_id != parent || !same(&g.data, &value)) {
        let patch = GroupPatch {
            parent_id: Some(parent),
            data: Some(&value),
            ..Default::default()
        };
        GroupingRepository::update_group(&mut *conn, model_id, id, &patch).await?;
        *changed += 1;
    }
    Ok(id)
}

fn same(a: &Value, b: &Value) -> bool {
    TimelineData::read(a) == TimelineData::read(b)
}
