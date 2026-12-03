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
    let gazetteer = geo::gazetteer().ok_or(AppError::ServiceUnavailable(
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

    // Pictures fixed in a zone or event by a manual tag stay out of the clustering: they only
    // describe their group.
    let mut shots = Vec::new();
    let mut fixed: HashMap<Uuid, Vec<(NaiveDateTime, Option<LatLng>)>> = HashMap::new();
    for_each_page(db, loaded, PageFilter::All, false, false, |p, _| {
        let manual: Vec<TagPath> = p.manual.iter().map(TagPath::from_ltree).collect();
        let d = loaded.decisions(p.id, &manual, rejections.get(&p.id).cloned().unwrap_or_default());
        let asserted = d
            .last
            .filter(|g| data.get(g).is_some_and(|d| d.kind != Kind::Series));
        if let Some(g) = asserted {
            let points = fixed.entry(g).or_default();
            points.extend(p.captured_at.map(|at| (at, p.gps)));
            return;
        }
        let Some(at) = p.captured_at else { return };
        let prior = derived
            .get(&p.id)
            .and_then(|ms| ms.iter().map(|m| m.group_id).find(auto));
        shots.push(Shot {
            id: p.id,
            at,
            gps: p.gps,
            prior,
        });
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

    // A group's description: its clustered members and the pictures fixed in `fold`, with `own`'s
    // user flags.
    let describe = |kind: Kind, members: &[usize], fold: &[Option<Uuid>], own: Option<Uuid>| {
        let mut points: Vec<(NaiveDateTime, Option<LatLng>)> = members
            .iter()
            .map(|&i| (shots[i].at, shots[i].gps))
            .collect();
        fold.iter()
            .flatten()
            .filter_map(|g| fixed.get(g))
            .for_each(|f| points.extend(f));
        let mut d = TimelineData::describe(kind, &points, &geocode);
        if let Some(old) = own.and_then(|g| data.get(&g)) {
            d.detached = old.detached;
            d.manual = old.manual;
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
            let events: Vec<Option<Uuid>> = s.events.iter().map(|&e| part.events[e].id).collect();
            let mut d = describe(Kind::Series, &members, &events, s.id);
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
            let mut d = describe(kind, &c.members, &[c.id], c.id);
            d.conflict = c.conflict;
            for &m in &c.members {
                priors_out.insert(shots[m].id, targets.len());
            }
            targets.push(Target {
                id: c.id,
                data: d,
                series: (kind == Kind::Event)
                    .then(|| series_of.get(&i).copied())
                    .flatten(),
            });
        }
    }
    // Groups only their fixed pictures still hold: manual events, and auto groups left with none
    // clustered.
    let kept: HashSet<Uuid> = targets.iter().filter_map(|t| t.id).collect();
    for g in fixed.keys().filter(|g| !kept.contains(g)) {
        targets.push(Target {
            id: Some(*g),
            data: describe(data[g].kind, &[], &[Some(*g)], Some(*g)),
            series: None,
        });
    }

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let mut w = Writer {
        model_id,
        rows: &rows,
        settings: &settings,
        taken: rows.iter().map(|g| g.slug.clone()).collect(),
        changed: 0,
        renoded: Vec::new(),
    };
    let mut series_ids = Vec::with_capacity(series.len());
    for t in &series {
        series_ids.push(w.write(&mut tx, t, None).await?);
    }
    let mut ids = Vec::with_capacity(targets.len());
    for t in &targets {
        let parent = t.series.map(|s| series_ids[s]);
        ids.push(w.write(&mut tx, t, parent).await?);
    }
    let live: HashSet<Uuid> = series_ids.iter().chain(&ids).copied().collect();
    let gone: Vec<Uuid> = rows
        .iter()
        .filter(|g| data.contains_key(&g.id) && !live.contains(&g.id))
        .map(|g| g.id)
        .collect();
    // Deleted groups take their cached rows along, and a group whose layout levels or `select`
    // facts moved re-projects every member: neither shows up as a flip.
    let stale: Vec<Uuid> = gone.iter().chain(&w.renoded).copied().collect();
    let flipped = match stale.is_empty() {
        true => Vec::new(),
        false => GroupingRepository::member_pictures(&mut *tx, model_id, &stale).await?,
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
        changed: w.changed + gone.len(),
        flipped,
    })
}

/// Writes the targets' groups.
struct Writer<'a> {
    model_id: Uuid,
    rows: &'a [ModelGroup],
    settings: &'a TimelineSettings,
    taken: HashSet<String>,
    changed: usize,
    /// Kept groups whose projected node changed.
    renoded: Vec<Uuid>,
}

impl Writer<'_> {
    /// Create the target's group (a fresh, unique name) or update its data and parent when they
    /// changed; returns its id.
    async fn write(
        &mut self,
        conn: &mut PgConnection,
        t: &Target,
        parent: Option<Uuid>,
    ) -> Result<Uuid, AppError> {
        let value = serde_json::to_value(&t.data).expect("timeline data serializes");
        let Some(id) = t.id else {
            let base = self.settings.name(&t.data);
            let slug = (1..)
                .map(|n| match n {
                    1 => base.clone(),
                    n => format!("{base}_{n}"),
                })
                .find(|s| !self.taken.contains(s))
                .expect("a free suffix");
            self.taken.insert(slug.clone());
            self.changed += 1;
            let g =
                GroupingRepository::create_group(&mut *conn, self.model_id, &slug, parent, &value);
            return Ok(g.await?.id);
        };
        let old = self.rows.iter().find(|g| g.id == id);
        let old_data = old.and_then(|g| TimelineData::read(&g.data));
        if old.is_none_or(|g| g.parent_id != parent) || old_data.as_ref() != Some(&t.data) {
            if old_data.is_some_and(|d| d.node().projects_unlike(&t.data.node())) {
                self.renoded.push(id);
            }
            let patch = GroupPatch {
                parent_id: Some(parent),
                data: Some(&value),
                ..Default::default()
            };
            GroupingRepository::update_group(&mut *conn, self.model_id, id, &patch).await?;
            self.changed += 1;
        }
        Ok(id)
    }
}
