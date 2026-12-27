//! The timeline model (feature 40 §7.3): zones, events and series from capture times and GPS,
//! sticky to the previous run's groups, their place and names, and the per-picture solve (§9.3).

use super::{Decisions, Groups, How, Member};
use crate::domain::geo::{Index, LatLng, Place, distance_m};
use crate::domain::segmentation::NameTemplate;
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Zone,
    Event,
    Series,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Zone => "Zone",
            Kind::Event => "Event",
            Kind::Series => "Series",
        }
    }
}

/// What removing a series-level tag does (§7.3).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeriesRemoval {
    #[default]
    Picture,
    Event,
    Series,
}

/// The text placeholders of the name templates, beside feature 20's calendar ones.
pub const NAME_PLACEHOLDERS: &[&str] = &["place", "country", "region"];

/// A DBSCAN core cell has pictures of at least this many days within the zone radius.
const ZONE_CORE: usize = 5;
/// Zone cells are this fine (degrees, ≈ 100 m).
const CELL_DEG: f64 = 1e-3;
/// In-zone bursts (`events_in_zones`): consecutive pictures at most this far apart.
const BURST_GAP_HOURS: f64 = 3.0;
/// Points medoids and place names are computed from.
const SAMPLE: usize = 64;
/// Place widening: a name covering more than this share of the members.
const DOMINANT: f64 = 0.5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Names {
    pub event: String,
    pub series: String,
    pub zone: String,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            event: "{place}_{year}_{month}".into(),
            series: "{place}".into(),
            zone: "{place}".into(),
        }
    }
}

/// `grouping_models.settings` of a timeline model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TimelineSettings {
    pub zone_radius_m: f64,
    pub zone_min_days: u32,
    pub zone_min_months: u32,
    pub max_gap_hours: f64,
    pub min_pictures: u32,
    pub events_in_zones: bool,
    pub series_radius_m: f64,
    pub names: Names,
    pub series_removal: SeriesRemoval,
    /// Place-level corrections (board): forced zones, refused zones, split series.
    pub zones: Vec<LatLng>,
    pub not_zones: Vec<LatLng>,
    pub no_series: Vec<LatLng>,
}

impl Default for TimelineSettings {
    fn default() -> Self {
        Self {
            zone_radius_m: 1000.0,
            zone_min_days: 10,
            zone_min_months: 3,
            max_gap_hours: 36.0,
            min_pictures: 10,
            events_in_zones: false,
            series_radius_m: 20_000.0,
            names: Names::default(),
            series_removal: SeriesRemoval::Picture,
            zones: Vec::new(),
            not_zones: Vec::new(),
            no_series: Vec::new(),
        }
    }
}

fn valid_point(p: &LatLng) -> bool {
    (-90.0..=90.0).contains(&p.0) && (-180.0..=180.0).contains(&p.1)
}

impl TimelineSettings {
    pub fn parse(v: &Value) -> Result<Self, String> {
        let s: Self = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        let range = |name: &str, x: f64, lo: f64, hi: f64| {
            (x > lo && x <= hi)
                .then_some(())
                .ok_or(format!("{name} must be in ({lo}, {hi}]"))
        };
        range("zone_radius_m", s.zone_radius_m, 0.0, 50_000.0)?;
        range("series_radius_m", s.series_radius_m, 0.0, 2_000_000.0)?;
        range("max_gap_hours", s.max_gap_hours, 0.0, 24.0 * 60.0)?;
        if s.min_pictures < 1 {
            return Err("min_pictures must be ≥ 1".into());
        }
        for t in [&s.names.event, &s.names.series, &s.names.zone] {
            NameTemplate::parse(t, NAME_PLACEHOLDERS)?;
        }
        for list in [&s.zones, &s.not_zones, &s.no_series] {
            if list.len() > 1000 || !list.iter().all(valid_point) {
                return Err("corrections must be ≤ 1000 valid [lat, lng] points".into());
            }
        }
        Ok(s)
    }

    pub fn read(v: &Value) -> Self {
        Self::parse(v).unwrap_or_default()
    }

    fn template(&self, kind: Kind) -> NameTemplate {
        let t = match kind {
            Kind::Zone => &self.names.zone,
            Kind::Event => &self.names.event,
            Kind::Series => &self.names.series,
        };
        NameTemplate::parse(t, NAME_PLACEHOLDERS)
            .or_else(|_| NameTemplate::parse("{place}", NAME_PLACEHOLDERS))
            .expect("the default template parses")
    }

    /// A fresh group's label (made unique by the caller).
    pub fn name(&self, data: &TimelineData) -> String {
        let place = data.place.as_ref();
        let named = |n: &str| match (n, place) {
            ("place", Some(p)) => p.label.clone(),
            ("country", Some(p)) => p.place.country.clone(),
            ("region", Some(p)) => p.place.region.clone().unwrap_or(p.place.country.clone()),
            _ => data.kind.word().to_string(),
        };
        self.template(data.kind)
            .render(data.starts_at.unwrap_or_default(), named)
    }
}

/// A group's place: its medoid, the widened `{place}` name and the dominant names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupPlace {
    pub lat: f64,
    pub lng: f64,
    pub label: String,
    #[serde(flatten)]
    pub place: Place,
}

impl GroupPlace {
    pub fn point(&self) -> LatLng {
        (self.lat, self.lng)
    }
}

/// `model_groups.data` of a timeline group, routine-written except the user flags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineData {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<GroupPlace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_at: Option<NaiveDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<NaiveDateTime>,
    #[serde(default)]
    pub days: u32,
    /// From a new label: exactly its tagged pictures.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual: bool,
    /// Kept out of series (`series_removal: event`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub detached: bool,
    /// Would have merged with another group of its kind: both kept (§7.3 stability).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub conflict: bool,
}

impl TimelineData {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            place: None,
            starts_at: None,
            ends_at: None,
            days: 0,
            manual: false,
            detached: false,
            conflict: false,
        }
    }

    /// A timeline group's data, if `v` is one.
    pub fn read(v: &Value) -> Option<Self> {
        v.get("kind")?;
        serde_json::from_value(v.clone()).ok()
    }

    /// Times, days and place of members at `members` (time, GPS).
    pub fn describe(
        kind: Kind,
        members: &[(NaiveDateTime, Option<LatLng>)],
        geocode: &dyn Fn(LatLng) -> Option<Place>,
    ) -> Self {
        let days: BTreeSet<NaiveDate> = members.iter().map(|(t, _)| t.date()).collect();
        let points: Vec<LatLng> = members.iter().filter_map(|(_, p)| *p).collect();
        Self {
            place: describe_place(&points, geocode),
            starts_at: members.iter().map(|(t, _)| *t).min(),
            ends_at: members.iter().map(|(t, _)| *t).max(),
            days: days.len() as u32,
            ..Self::new(kind)
        }
    }

    /// The node view the projection reads.
    pub fn node(&self) -> TimelineNode {
        let place = self.place.as_ref().map(|p| &p.place);
        TimelineNode {
            kind: self.kind,
            year: self.starts_at.map(|t| t.year()),
            country: place.map(|p| p.country.clone()),
            country_code: place.map(|p| p.country_code.clone()),
            region: place.and_then(|p| p.region.clone()),
            days: self.days,
            starts_at: self.starts_at,
            ends_at: self.ends_at,
            point: self.place.as_ref().map(GroupPlace::point),
        }
    }
}

/// What the tree layout and `select` read of a timeline group.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineNode {
    pub kind: Kind,
    pub year: Option<i32>,
    pub country: Option<String>,
    pub country_code: Option<String>,
    pub region: Option<String>,
    pub days: u32,
    pub starts_at: Option<NaiveDateTime>,
    pub ends_at: Option<NaiveDateTime>,
    pub point: Option<LatLng>,
}

impl TimelineNode {
    /// Whether the layout levels and `select` facts differ (the members re-project).
    pub fn projects_unlike(&self, o: &Self) -> bool {
        (
            self.kind,
            self.year,
            &self.country,
            &self.country_code,
            &self.region,
            self.days,
        ) != (
            o.kind,
            o.year,
            &o.country,
            &o.country_code,
            &o.region,
            o.days,
        )
    }
}

/// Whether a dated picture may move the partition (the pipeline's wake gate): placed nowhere,
/// captured outside its group's span, or its GPS now off its zone or inside one.
pub fn moved(
    groups: &Groups,
    prior: &[Member],
    at: NaiveDateTime,
    gps: Option<LatLng>,
    zone_radius_m: f64,
) -> bool {
    let node = prior.iter().find_map(|m| {
        groups
            .get(m.group_id)?
            .timeline
            .as_ref()
            .filter(|t| t.kind != Kind::Series)
    });
    let Some(t) = node else { return true };
    if t.starts_at.is_some_and(|a| at < a) || t.ends_at.is_some_and(|b| at > b) {
        return true;
    }
    let near = |p: Option<LatLng>| {
        p.is_some_and(|p| gps.is_some_and(|g| distance_m(g, p) <= zone_radius_m))
    };
    match t.kind {
        Kind::Zone => gps.is_some() && !near(t.point),
        _ => groups
            .iter()
            .filter_map(|n| n.timeline.as_ref())
            .any(|z| z.kind == Kind::Zone && near(z.point)),
    }
}

// ── Places ──────────────────────────────────────────────────────────────────────

/// At most `n` evenly spaced items.
fn sample<T: Copy>(items: &[T], n: usize) -> Vec<T> {
    let step = items.len().div_ceil(n).max(1);
    items.iter().step_by(step).copied().collect()
}

/// The sampled point minimising the summed distance to the sample.
pub fn medoid(points: &[LatLng]) -> Option<LatLng> {
    let s = sample(points, SAMPLE);
    s.iter().copied().min_by(|a, b| {
        let cost = |p: &LatLng| s.iter().map(|q| distance_m(*p, *q)).sum::<f64>();
        cost(a).total_cmp(&cost(b))
    })
}

/// The most frequent value and its share.
fn mode<'a>(values: impl Iterator<Item = &'a str>) -> Option<(&'a str, f64)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut n = 0;
    for v in values {
        *counts.entry(v).or_default() += 1;
        n += 1;
    }
    let (v, c) = counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))?;
    Some((v, c as f64 / n as f64))
}

/// The medoid, and `{place}`: the dominant city, widening to admin2, region, then country when
/// members spread further (§7.3); a multi-country group sits in its dominant country.
fn describe_place(
    points: &[LatLng],
    geocode: &dyn Fn(LatLng) -> Option<Place>,
) -> Option<GroupPlace> {
    let centre = medoid(points)?;
    let places: Vec<Place> = sample(points, SAMPLE)
        .into_iter()
        .filter_map(geocode)
        .collect();
    let (country, _) = mode(places.iter().map(|p| p.country_code.as_str()))?;
    let local: Vec<&Place> = places
        .iter()
        .filter(|p| p.country_code == country)
        .collect();
    let region = mode(local.iter().filter_map(|p| p.region.as_deref())).map(|r| r.0);
    let base = local
        .iter()
        .find(|p| p.region.as_deref() == region)
        .copied()
        .unwrap_or(local[0]);
    let dominant = |f: &dyn Fn(&Place) -> Option<&str>| {
        mode(places.iter().filter_map(f)).filter(|(_, share)| *share > DOMINANT)
    };
    let label = dominant(&|p| Some(p.city.as_str()))
        .or_else(|| dominant(&|p| p.admin2.as_deref()))
        .or_else(|| dominant(&|p| p.region.as_deref()))
        .map_or(base.country.as_str(), |(v, _)| v)
        .to_string();
    // Rounded (≈ 0.1 m) so the stored JSON reads back equal.
    let round = |x: f64| (x * 1e6).round() / 1e6;
    Some(GroupPlace {
        lat: round(centre.0),
        lng: round(centre.1),
        label,
        place: base.clone(),
    })
}

// ── The partition (§7.3) ──────────────────────────────────────────────────────────

/// A dated in-scope picture; `prior` is its zone or event of the previous run (or the auto group
/// it is fixed in).
#[derive(Debug, Clone)]
pub struct Shot {
    pub id: Uuid,
    pub at: NaiveDateTime,
    pub gps: Option<LatLng>,
    pub prior: Option<Uuid>,
}

/// A group of the previous run the partition sticks to (manual events excluded).
#[derive(Debug, Clone)]
pub struct PriorGroup {
    pub id: Uuid,
    pub kind: Kind,
    pub place: Option<LatLng>,
    pub starts_at: Option<NaiveDateTime>,
    pub ends_at: Option<NaiveDateTime>,
    pub detached: bool,
    pub parent: Option<Uuid>,
}

/// Zone or event members (indices into the shots), with the previous group it continues.
#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub id: Option<Uuid>,
    pub members: Vec<usize>,
    pub conflict: bool,
}

/// A series: indices into [`Partition::events`].
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesCluster {
    pub id: Option<Uuid>,
    pub events: Vec<usize>,
    pub conflict: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Partition {
    pub zones: Vec<Cluster>,
    pub events: Vec<Cluster>,
    pub series: Vec<SeriesCluster>,
}

/// Split `members` among the previous groups they overlap: none → a new cluster, one → it
/// continues, several → each keeps its own, the others go to the nearest by `distance` (all
/// flagged).
fn stick(
    members: Vec<usize>,
    prior: impl Fn(usize) -> Option<Uuid>,
    distance: impl Fn(usize, &Uuid) -> f64,
) -> Vec<Cluster> {
    let olds: Vec<Uuid> = members
        .iter()
        .filter_map(|&m| prior(m))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if olds.len() <= 1 {
        return vec![Cluster {
            id: olds.first().copied(),
            members,
            conflict: false,
        }];
    }
    let mut by: HashMap<Uuid, Vec<usize>> = HashMap::new();
    for m in members {
        let g = prior(m).unwrap_or_else(|| {
            *olds
                .iter()
                .min_by(|a, b| distance(m, a).total_cmp(&distance(m, b)))
                .expect("several olds")
        });
        by.entry(g).or_default().push(m);
    }
    olds.into_iter()
        .filter_map(|g| {
            Some(Cluster {
                id: Some(g),
                members: by.remove(&g)?,
                conflict: true,
            })
        })
        .collect()
}

/// One cluster per previous group: separate runs that continue the same group (a lowered gap or
/// radius, a deletion mid-trip) are united.
fn merge_ids(clusters: Vec<Cluster>) -> Vec<Cluster> {
    let mut out: Vec<Cluster> = Vec::with_capacity(clusters.len());
    let mut at: HashMap<Uuid, usize> = HashMap::new();
    for c in clusters {
        match c.id.and_then(|g| at.get(&g).copied()) {
            Some(i) => {
                out[i].members.extend(c.members);
                out[i].members.sort_unstable();
                out[i].conflict |= c.conflict;
            }
            None => {
                if let Some(g) = c.id {
                    at.insert(g, out.len());
                }
                out.push(c);
            }
        }
    }
    out
}

fn hours(a: NaiveDateTime, b: NaiveDateTime) -> f64 {
    (b - a).num_seconds() as f64 / 3600.0
}

/// Recompute the whole partition over `shots` (sorted by time) against the previous run.
pub fn partition(shots: &[Shot], priors: &[PriorGroup], s: &TimelineSettings) -> Partition {
    let prior: HashMap<Uuid, &PriorGroup> = priors.iter().map(|p| (p.id, p)).collect();
    let prior_of = |i: usize, kind: Kind| {
        shots[i]
            .prior
            .filter(|g| prior.get(g).is_some_and(|p| p.kind == kind))
    };
    let mut zones = zones(shots, s, |i| prior_of(i, Kind::Zone), &prior);
    let mut zone_of: Vec<Option<usize>> = vec![None; shots.len()];
    for (z, c) in zones.iter().enumerate() {
        c.members.iter().for_each(|&m| zone_of[m] = Some(z));
    }
    // A GPS-less picture joins the zone its time-adjacent geotagged neighbours agree on.
    let geotagged: Vec<usize> = (0..shots.len())
        .filter(|&i| shots[i].gps.is_some())
        .collect();
    for w in geotagged.windows(2) {
        let (a, b) = (w[0], w[1]);
        let Some(z) = zone_of[a].filter(|z| zone_of[b] == Some(*z)) else {
            continue;
        };
        for i in a + 1..b {
            if hours(shots[a].at, shots[i].at) <= s.max_gap_hours
                && hours(shots[i].at, shots[b].at) <= s.max_gap_hours
            {
                zone_of[i] = Some(z);
                zones[z].members.push(i);
            }
        }
    }
    zones.iter_mut().for_each(|z| z.members.sort_unstable());
    let mut in_zone: Vec<bool> = zone_of.iter().map(Option::is_some).collect();

    // Runs of out-of-zone pictures, broken by a zone picture or a long gap.
    let mut runs: Vec<Vec<usize>> = Vec::new();
    if s.events_in_zones {
        let bursts = split_gaps(
            (0..shots.len()).filter(|&i| in_zone[i]),
            shots,
            BURST_GAP_HOURS,
        );
        for b in bursts
            .into_iter()
            .filter(|b| b.len() >= s.min_pictures as usize)
        {
            b.iter().for_each(|&m| in_zone[m] = false);
            runs.push(b);
        }
        let burst: HashSet<usize> = runs.iter().flatten().copied().collect();
        zones
            .iter_mut()
            .for_each(|z| z.members.retain(|m| !burst.contains(m)));
        zones.retain(|z| !z.members.is_empty());
        let mut main = Vec::new();
        let mut cur = Vec::new();
        for i in 0..shots.len() {
            if in_zone[i] || burst.contains(&i) {
                main.push(std::mem::take(&mut cur));
            } else {
                cur.push(i);
            }
        }
        main.push(cur);
        for r in main {
            runs.extend(split_gaps(r.into_iter(), shots, s.max_gap_hours));
        }
    } else {
        let mut cur = Vec::new();
        for i in 0..shots.len() {
            if in_zone[i] {
                runs.extend(split_gaps(
                    std::mem::take(&mut cur).into_iter(),
                    shots,
                    s.max_gap_hours,
                ));
            } else {
                cur.push(i);
            }
        }
        runs.extend(split_gaps(cur.into_iter(), shots, s.max_gap_hours));
    }
    runs.sort_by_key(|r| r.first().copied());

    let distance_in_time = |i: usize, g: &Uuid| {
        let p = prior[g];
        let t = shots[i].at;
        match (p.starts_at, p.ends_at) {
            (Some(a), _) if t < a => hours(t, a),
            (_, Some(b)) if t > b => hours(b, t),
            (Some(_), Some(_)) => 0.0,
            _ => f64::INFINITY,
        }
    };
    let mut events = Vec::new();
    for run in runs.into_iter().filter(|r| !r.is_empty()) {
        let continues = run.iter().any(|&i| prior_of(i, Kind::Event).is_some());
        if !continues && run.len() < s.min_pictures as usize {
            continue;
        }
        events.extend(stick(run, |i| prior_of(i, Kind::Event), distance_in_time));
    }
    let events = merge_ids(events);
    let series = series(shots, &events, s, &prior);
    Partition {
        zones,
        events,
        series,
    }
}

/// Split an ordered run where consecutive pictures are more than `gap` hours apart.
fn split_gaps(run: impl Iterator<Item = usize>, shots: &[Shot], gap: f64) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for i in run {
        match out.last_mut() {
            Some(cur) if hours(shots[*cur.last().expect("non-empty")].at, shots[i].at) <= gap => {
                cur.push(i)
            }
            _ => out.push(vec![i]),
        }
    }
    out
}

fn near_any(p: LatLng, points: &[LatLng], radius_m: f64) -> bool {
    points.iter().any(|q| distance_m(p, *q) <= radius_m)
}

/// Zones: weighted DBSCAN over ~100 m cells of the geotagged pictures. A cluster is a zone when it
/// spreads over enough days and months, continues a zone, or is forced; never at a refused place.
fn zones(
    shots: &[Shot],
    s: &TimelineSettings,
    prior_of: impl Fn(usize) -> Option<Uuid>,
    prior: &HashMap<Uuid, &PriorGroup>,
) -> Vec<Cluster> {
    let mut cell_of: HashMap<(i64, i64), usize> = HashMap::new();
    let mut cells: Vec<Vec<usize>> = Vec::new();
    for (i, shot) in shots.iter().enumerate() {
        let Some((lat, lng)) = shot.gps else { continue };
        let key = (
            (lat / CELL_DEG).round() as i64,
            (lng / CELL_DEG).round() as i64,
        );
        let c = *cell_of.entry(key).or_insert_with(|| {
            cells.push(Vec::new());
            cells.len() - 1
        });
        cells[c].push(i);
    }
    let centres: Vec<LatLng> = cells
        .iter()
        .map(|c| {
            let n = c.len() as f64;
            let (la, lo) = c.iter().fold((0.0, 0.0), |(a, b), &i| {
                let p = shots[i].gps.expect("geotagged");
                (a + p.0, b + p.1)
            });
            (la / n, lo / n)
        })
        .collect();
    let index = Index::new(&centres);
    let neighbours: Vec<Vec<usize>> = centres
        .iter()
        .map(|c| index.within(*c, s.zone_radius_m))
        .collect();
    let core: Vec<bool> = neighbours
        .iter()
        .zip(&centres)
        .map(|(n, c)| {
            let days: HashSet<NaiveDate> = n
                .iter()
                .flat_map(|&c| cells[c].iter().map(|&i| shots[i].at.date()))
                .collect();
            days.len() >= ZONE_CORE || near_any(*c, &s.zones, s.zone_radius_m)
        })
        .collect();
    let mut label: Vec<Option<usize>> = vec![None; cells.len()];
    let mut clusters: Vec<Vec<usize>> = Vec::new();
    for start in 0..cells.len() {
        if !core[start] || label[start].is_some() {
            continue;
        }
        let id = clusters.len();
        let mut members = Vec::new();
        let mut stack = vec![start];
        label[start] = Some(id);
        while let Some(c) = stack.pop() {
            members.push(c);
            if !core[c] {
                continue;
            }
            for &n in &neighbours[c] {
                if label[n].is_none() {
                    label[n] = Some(id);
                    stack.push(n);
                }
            }
        }
        clusters.push(members);
    }
    let mut out = Vec::new();
    for cluster in clusters {
        let mut members: Vec<usize> = cluster.iter().flat_map(|&c| cells[c].clone()).collect();
        members.sort_unstable();
        let points: Vec<LatLng> = members.iter().filter_map(|&i| shots[i].gps).collect();
        let centre = medoid(&points).expect("a cluster has points");
        if near_any(centre, &s.not_zones, s.zone_radius_m) {
            continue;
        }
        let days: HashSet<NaiveDate> = members.iter().map(|&i| shots[i].at.date()).collect();
        let months: HashSet<(i32, u32)> = days.iter().map(|d| (d.year(), d.month())).collect();
        let forced = cluster
            .iter()
            .any(|&c| near_any(centres[c], &s.zones, s.zone_radius_m));
        let continues = members.iter().any(|&i| prior_of(i).is_some());
        let spread =
            days.len() >= s.zone_min_days as usize && months.len() >= s.zone_min_months as usize;
        if !(spread || forced || continues) {
            continue;
        }
        let distance = |i: usize, g: &Uuid| match (shots[i].gps, prior[g].place) {
            (Some(a), Some(b)) => distance_m(a, b),
            _ => f64::INFINITY,
        };
        out.extend(stick(members, &prior_of, distance));
    }
    merge_ids(out)
}

/// Series: events whose main places lie within `series_radius_m` of one another (≥ 2 events),
/// except detached events and refused places.
fn series(
    shots: &[Shot],
    events: &[Cluster],
    s: &TimelineSettings,
    prior: &HashMap<Uuid, &PriorGroup>,
) -> Vec<SeriesCluster> {
    let places: Vec<Option<LatLng>> = events
        .iter()
        .map(|e| {
            let detached = e.id.is_some_and(|g| prior[&g].detached);
            let points: Vec<LatLng> = e.members.iter().filter_map(|&i| shots[i].gps).collect();
            medoid(&points).filter(|p| !detached && !near_any(*p, &s.no_series, s.series_radius_m))
        })
        .collect();
    let eligible: Vec<usize> = (0..events.len()).filter(|&e| places[e].is_some()).collect();
    let points: Vec<LatLng> = eligible
        .iter()
        .map(|&e| places[e].expect("eligible"))
        .collect();
    let index = Index::new(&points);
    let mut root: Vec<usize> = (0..eligible.len()).collect();
    fn find(root: &mut [usize], mut x: usize) -> usize {
        while root[x] != x {
            root[x] = root[root[x]];
            x = root[x];
        }
        x
    }
    for (a, p) in points.iter().enumerate() {
        for b in index.within(*p, s.series_radius_m) {
            let (ra, rb) = (find(&mut root, a), find(&mut root, b));
            root[ra.max(rb)] = ra.min(rb);
        }
    }
    let mut components: HashMap<usize, Vec<usize>> = HashMap::new();
    for a in 0..eligible.len() {
        let r = find(&mut root, a);
        components.entry(r).or_default().push(eligible[a]);
    }
    let parent_of = |e: usize| {
        events[e]
            .id
            .and_then(|g| prior[&g].parent)
            .filter(|p| prior.get(p).is_some_and(|p| p.kind == Kind::Series))
    };
    let mut comps: Vec<Vec<usize>> = components.into_values().filter(|c| c.len() >= 2).collect();
    comps.sort();
    let comps = comps
        .into_iter()
        .flat_map(|events_of| {
            let distance = |e: usize, g: &Uuid| match (places[e], prior[g].place) {
                (Some(a), Some(b)) => distance_m(a, b),
                _ => f64::INFINITY,
            };
            stick(events_of, parent_of, distance)
        })
        .collect::<Vec<_>>();
    merge_ids(comps)
        .into_iter()
        .filter(|c| c.members.len() >= 2)
        .map(|c| SeriesCluster {
            id: c.id,
            events: c.members,
            conflict: c.conflict,
        })
        .collect()
}

// ── The solve (§9.3) ────────────────────────────────────────────────────────────────

/// The asserted group if any (the newest tag wins), else the cached partition member unless
/// rejected; an event also places the picture in its series.
pub fn solve(groups: &Groups, d: &Decisions, prior: &[Member]) -> Vec<Member> {
    let kind = |g: Uuid| {
        groups
            .get(g)
            .and_then(|n| n.timeline.as_ref())
            .map(|t| t.kind)
    };
    let with_series = |g: Uuid, how: How| {
        let mut out = vec![Member::new(g, how, None)];
        if let Some(s) = groups.get(g).and_then(|n| n.parent_id) {
            if how == How::Manual || !d.rejected.contains(&s) {
                out.push(Member::new(s, how, None));
            }
        }
        out
    };
    let auto = prior
        .iter()
        .map(|m| m.group_id)
        .find(|g| matches!(kind(*g), Some(Kind::Zone | Kind::Event)) && !d.rejected.contains(g));
    match d.last.filter(|g| kind(*g).is_some()) {
        Some(s) if kind(s) == Some(Kind::Series) => {
            let mut out = vec![Member::new(s, How::Manual, None)];
            if let Some(e) = auto.filter(|e| groups.get(*e).and_then(|n| n.parent_id) == Some(s)) {
                out.insert(0, Member::new(e, How::Auto, None));
            }
            out
        }
        Some(g) => with_series(g, How::Manual),
        None => auto.map(|g| with_series(g, How::Auto)).unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::geo::fixtures::synthetic;
    use chrono::Duration;

    const HOME: LatLng = (45.75, 4.85);
    const ROME: LatLng = (41.89, 12.48);
    const NAPLES: LatLng = (40.85, 14.27);
    const VANNES: LatLng = (47.66, -2.76);

    fn at(day: i64, hour: i64) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            + Duration::days(day)
            + Duration::hours(hour)
    }

    fn jitter(p: LatLng, i: usize) -> LatLng {
        (p.0 + (i % 7) as f64 * 1e-4, p.1 + (i % 5) as f64 * 1e-4)
    }

    /// Home every 5th day for a year, Rome (days 41–44), Naples (101–103), Vannes twice.
    fn library() -> Vec<Shot> {
        let mut shots = Vec::new();
        let mut add = |day: i64, n: usize, p: LatLng| {
            for i in 0..n {
                shots.push(Shot {
                    id: Uuid::new_v4(),
                    at: at(day + (i / 4) as i64, 8 + (i % 4) as i64 * 3),
                    gps: Some(jitter(p, i)),
                    prior: None,
                });
            }
        };
        (0..73).for_each(|d| add(d * 5, 2, HOME));
        add(41, 16, ROME);
        add(101, 12, NAPLES);
        add(151, 12, VANNES);
        add(251, 12, VANNES);
        shots.sort_by_key(|s| s.at);
        shots
    }

    fn places(p: &Partition, shots: &[Shot]) -> Vec<LatLng> {
        p.events
            .iter()
            .map(|e| {
                let pts: Vec<LatLng> = e.members.iter().filter_map(|&i| shots[i].gps).collect();
                medoid(&pts).unwrap()
            })
            .collect()
    }

    #[test]
    fn zones_events_and_series() {
        let shots = library();
        let p = partition(&shots, &[], &TimelineSettings::default());
        assert_eq!(p.zones.len(), 1, "home");
        assert_eq!(p.zones[0].members.len(), 146);
        assert_eq!(p.events.len(), 4, "Rome, Naples, Vannes ×2");
        let near = |a: LatLng, b: LatLng| distance_m(a, b) < 2_000.0;
        let ev = places(&p, &shots);
        assert!(near(ev[0], ROME) && near(ev[1], NAPLES));
        assert_eq!(p.series.len(), 1);
        assert_eq!(p.series[0].events, [2, 3], "Vannes recurs");
        assert!(p.events.iter().all(|e| e.id.is_none() && !e.conflict));
    }

    #[test]
    fn short_bursts_and_refused_or_forced_zones() {
        let shots = library();
        let s = TimelineSettings {
            min_pictures: 13,
            ..Default::default()
        };
        assert_eq!(
            partition(&shots, &[], &s).events.len(),
            1,
            "only Rome has 13+"
        );
        let s = TimelineSettings {
            not_zones: vec![HOME],
            ..Default::default()
        };
        let p = partition(&shots, &[], &s);
        assert!(p.zones.is_empty());
        assert_eq!(p.events.len(), 4, "sparse home pictures form no event");
        let s = TimelineSettings {
            zones: vec![ROME],
            ..Default::default()
        };
        let p = partition(&shots, &[], &s);
        assert_eq!(
            (p.zones.len(), p.events.len()),
            (2, 3),
            "Rome forced as a zone"
        );
        let s = TimelineSettings {
            no_series: vec![VANNES],
            ..Default::default()
        };
        assert!(partition(&shots, &[], &s).series.is_empty(), "split series");
    }

    /// A new picture filling the gap between two events keeps both, flagged.
    #[test]
    fn stability_under_a_filled_gap() {
        let mut shots = library();
        let s = TimelineSettings::default();
        let first = partition(&shots, &[], &s);
        let (rome, naples) = (Uuid::new_v4(), Uuid::new_v4());
        let mut priors = Vec::new();
        for (e, id) in first.events[..2].iter().zip([rome, naples]) {
            e.members.iter().for_each(|&i| shots[i].prior = Some(id));
            priors.push(PriorGroup {
                id,
                kind: Kind::Event,
                place: None,
                starts_at: Some(shots[e.members[0]].at),
                ends_at: Some(shots[*e.members.last().unwrap()].at),
                detached: false,
                parent: None,
            });
        }
        // Daily pictures in between, away from home: one run from Rome to Naples.
        for d in 45..101 {
            shots.push(Shot {
                id: Uuid::new_v4(),
                at: at(d, 12),
                gps: Some((43.0 + d as f64 * 0.05, 13.0)),
                prior: None,
            });
        }
        shots.retain(|s| {
            let home = s.gps.is_some_and(|g| distance_m(g, HOME) < 5_000.0);
            !(home && (41..=103).contains(&(s.at - at(0, 0)).num_days()))
        });
        shots.sort_by_key(|s| s.at);
        let p = partition(&shots, &priors, &s);
        let kept: Vec<_> = p.events.iter().filter(|e| e.id.is_some()).collect();
        assert_eq!(kept.len(), 2);
        assert!(kept.iter().all(|e| e.conflict));
        let ids: HashSet<Option<Uuid>> = kept.iter().map(|e| e.id).collect();
        assert_eq!(ids, HashSet::from([Some(rome), Some(naples)]));
        let gap = kept.iter().map(|e| e.members.len()).sum::<usize>();
        assert_eq!(gap, 16 + 12 + 56, "the gap is shared out, no new event");
    }

    /// A lowered gap splits a trip into day runs: they still continue one group, as one cluster.
    #[test]
    fn runs_of_one_group_stay_one_cluster() {
        let mut shots = library();
        let first = partition(&shots, &[], &TimelineSettings::default());
        let rome = Uuid::new_v4();
        let e = &first.events[0];
        e.members.iter().for_each(|&i| shots[i].prior = Some(rome));
        let prior = PriorGroup {
            id: rome,
            kind: Kind::Event,
            place: None,
            starts_at: Some(shots[e.members[0]].at),
            ends_at: Some(shots[*e.members.last().unwrap()].at),
            detached: false,
            parent: None,
        };
        let s = TimelineSettings {
            max_gap_hours: 2.0,
            ..Default::default()
        };
        let p = partition(&shots, &[prior], &s);
        let romes: Vec<_> = p.events.iter().filter(|c| c.id == Some(rome)).collect();
        assert_eq!(romes.len(), 1);
        assert_eq!((romes[0].members.len(), romes[0].conflict), (16, false));
    }

    #[test]
    fn gps_less_pictures_join_the_zone_around_them() {
        let mut shots = library();
        let blind = Uuid::new_v4();
        shots.push(Shot {
            id: blind,
            at: at(5, 9),
            gps: None,
            prior: None,
        });
        shots.sort_by_key(|s| s.at);
        let p = partition(&shots, &[], &TimelineSettings::default());
        let i = shots.iter().position(|s| s.id == blind).unwrap();
        assert!(p.zones[0].members.contains(&i));
    }

    #[test]
    fn places_widen_and_names_render() {
        let g = synthetic();
        let geo = |p: LatLng| g.place(p);
        let one: Vec<_> = (0..10)
            .map(|i| (at(130, i), Some(jitter(ROME, i as usize))))
            .collect();
        let d = TimelineData::describe(Kind::Event, &one, &geo);
        assert_eq!(d.place.as_ref().unwrap().label, "Rome");
        assert_eq!(d.days, 1);
        let s = TimelineSettings::default();
        assert_eq!(s.name(&d), "Rome_2024_05");
        let two: Vec<_> = (0..10)
            .map(|i| (at(130, i), Some(if i % 2 == 0 { ROME } else { NAPLES })))
            .collect();
        let d = TimelineData::describe(Kind::Event, &two, &geo);
        assert_eq!(
            d.place.as_ref().unwrap().label,
            "Italy",
            "two cities, two regions"
        );
        let mixed: Vec<_> = (0..10)
            .map(|i| (at(130, i), Some(if i < 7 { ROME } else { HOME })))
            .collect();
        let d = TimelineData::describe(Kind::Event, &mixed, &geo);
        assert_eq!(
            d.place.as_ref().unwrap().place.country,
            "Italy",
            "the dominant country"
        );
        let none = TimelineData::describe(Kind::Event, &[(at(1, 0), None)], &geo);
        assert_eq!(s.name(&none), "Event_2024_01");
    }

    #[test]
    fn settings_validate() {
        assert!(TimelineSettings::parse(&serde_json::json!({})).is_ok());
        assert!(TimelineSettings::parse(&serde_json::json!({"zone_radius_m": 0})).is_err());
        assert!(
            TimelineSettings::parse(&serde_json::json!({"names": {"event": "{nope}"}})).is_err()
        );
        assert!(TimelineSettings::parse(&serde_json::json!({"names": {"zone": "a.b/c"}})).is_ok());
        assert!(TimelineSettings::parse(&serde_json::json!({"bogus": 1})).is_err());
        let s = TimelineSettings::parse(&serde_json::json!({"not_zones": [[45.7, 4.8]]})).unwrap();
        assert_eq!(s.not_zones, [(45.7, 4.8)]);
    }
}
