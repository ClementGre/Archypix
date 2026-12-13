//! Timeline models (feature 40 phase 11): zones, events and series on a synthetic library (a home
//! cluster, two trips and a recurring place) over the synthetic gazetteer; layouts, T1–T3,
//! stability, `abroad_only` and the `place_*` rule fields.

mod common;

use archypix_back::domain::geo::fixtures::synthetic;
use archypix_back::domain::grouping::GroupingKind;
use archypix_back::domain::grouping::timeline::TimelineData;
use archypix_back::domain::tag::TagPath;
use archypix_back::domain::tagging::{NewService, ServiceConfig, ServiceType};
use archypix_back::repository::grouping::{GroupPatch, GroupingRepository};
use archypix_back::repository::tagging::TaggingServiceRepository;
use archypix_back::services::grouping::board::{self, ModelEdit, NewModel};
use archypix_back::services::grouping::corrections::validate_rename;
use archypix_back::services::grouping::refresh::refresh_model;
use archypix_back::services::ml::{geo, text::TextEncoder};
use archypix_common::error::AppError;
use chrono::{Duration, NaiveDate, NaiveDateTime};
use common::{add_manual_tag as manual, remove_tag, tag_rows};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

const HOME: (f64, f64) = (45.75, 4.85);
const ROME: (f64, f64) = (41.89, 12.48);
const NAPLES: (f64, f64) = (40.85, 14.27);
const VANNES: (f64, f64) = (47.66, -2.76);

fn at(day: i64, hour: i64) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2024, 1, 1)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap()
        + Duration::days(day)
        + Duration::hours(hour)
}

struct Library {
    user: Uuid,
    model: Uuid,
    /// Pictures by place label (`home`, `rome`, `naples`, `vannes_05`, `vannes_09`).
    pics: HashMap<&'static str, Vec<Uuid>>,
}

async fn shots(db: &PgPool, user: Uuid, day: i64, n: usize, p: (f64, f64)) -> Vec<Uuid> {
    let mut out = Vec::new();
    for i in 0..n {
        let gps = (p.0 + (i % 7) as f64 * 1e-4, p.1 + (i % 5) as f64 * 1e-4);
        let t = at(day + (i / 4) as i64, 8 + (i % 4) as i64 * 3);
        out.push(common::seed_dated_picture(db, user, t, Some(gps)).await);
    }
    out
}

async fn tree(
    db: &PgPool,
    user: Uuid,
    model: Uuid,
    root: &str,
    extra: Value,
) -> Result<Uuid, AppError> {
    common::seed_grouping_tree(db, user, model, root, extra).await
}

/// Home every 5th day of 2024, Rome (Feb 11–14), Naples (Apr 11–13), Vannes (May 31, Sep 8);
/// trees `Trips` (primary, by year then series), `Zones`, `Abroad`, `Recurring` (one tag per
/// series).
async fn setup(db: &PgPool) -> Library {
    geo::install(synthetic());
    let user = common::seed_user_bare(db).await;
    let model = board::create_model(
        db,
        user,
        NewModel {
            kind: GroupingKind::Timeline,
            name: "Trips".into(),
            requires: vec![],
            excludes: vec![],
            settings: None,
        },
    )
    .await
    .unwrap()
    .id;
    tree(
        db,
        user,
        model,
        "Trips",
        json!({"layout": ["year", "series"]}),
    )
    .await
    .unwrap();
    tree(
        db,
        user,
        model,
        "Zones",
        json!({"select": {"kinds": ["zones"]}}),
    )
    .await
    .unwrap();
    tree(
        db,
        user,
        model,
        "Abroad",
        json!({"select": {"abroad_only": true}}),
    )
    .await
    .unwrap();
    tree(db, user, model, "Recurring", json!({"leaf": "series"}))
        .await
        .unwrap();
    let mut pics = HashMap::new();
    let mut home = Vec::new();
    for d in 0..73 {
        home.extend(shots(db, user, d * 5, 2, HOME).await);
    }
    pics.insert("home", home);
    pics.insert("rome", shots(db, user, 41, 16, ROME).await);
    pics.insert("naples", shots(db, user, 101, 12, NAPLES).await);
    pics.insert("vannes_05", shots(db, user, 151, 12, VANNES).await);
    pics.insert("vannes_09", shots(db, user, 251, 12, VANNES).await);
    let lib = Library { user, model, pics };
    settle(db, &lib).await;
    lib
}

fn text() -> Arc<TextEncoder> {
    Arc::new(TextEncoder::stub())
}

/// Pipeline, model refresh, pipeline: a change fully applied.
async fn settle(db: &PgPool, lib: &Library) {
    common::run_pipeline(db, lib.user).await;
    refresh_model(db, &text(), lib.model, None)
        .await
        .unwrap()
        .unwrap();
    common::run_pipeline(db, lib.user).await;
}

async fn grouping_tags(db: &PgPool, picture: Uuid) -> Vec<String> {
    tag_rows(db, picture)
        .await
        .into_iter()
        .filter(|(_, s)| s == "grouping")
        .map(|(p, _)| p)
        .collect()
}

async fn groups(db: &PgPool, model: Uuid) -> HashMap<String, (Uuid, TimelineData, Option<Uuid>)> {
    GroupingRepository::list_groups(db, model)
        .await
        .unwrap()
        .into_iter()
        .map(|g| {
            (
                g.slug,
                (
                    g.id,
                    TimelineData::read(&g.data).unwrap(),
                    g.cover_picture_id,
                ),
            )
        })
        .collect()
}

async fn members(db: &PgPool, model: Uuid, group: Uuid) -> BTreeSet<Uuid> {
    GroupingRepository::member_pictures(db, model, &[group])
        .await
        .unwrap()
        .into_iter()
        .collect()
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn zones_events_series_layouts_and_covers(db: PgPool) {
    let lib = setup(&db).await;
    let g = groups(&db, lib.model).await;
    let slugs: BTreeSet<&str> = g.keys().map(String::as_str).collect();
    assert_eq!(
        slugs,
        BTreeSet::from([
            "Lyon",
            "Naples_2024_04",
            "Rome_2024_02",
            "Vannes",
            "Vannes_2024_05",
            "Vannes_2024_09"
        ])
    );
    let rome = &lib.pics["rome"][3];
    assert_eq!(
        grouping_tags(&db, *rome).await,
        [
            "Abroad.Rome_2024_02",
            "Recurring.Rome_2024_02",
            "Trips.2024.Rome_2024_02"
        ],
        "`leaf: series` keeps events outside a series"
    );
    assert_eq!(
        grouping_tags(&db, lib.pics["home"][10]).await,
        ["Recurring.Lyon", "Trips.Lyon", "Zones.Lyon"]
    );
    assert_eq!(
        grouping_tags(&db, lib.pics["vannes_05"][0]).await,
        ["Recurring.Vannes", "Trips.2024.Vannes.Vannes_2024_05"],
        "a domestic series: not abroad"
    );
    let (series, _, series_cover) = g["Vannes"];
    let (rome_id, rome_data, rome_cover) = &g["Rome_2024_02"];
    assert_eq!(
        members(&db, lib.model, *rome_id).await,
        lib.pics["rome"].iter().copied().collect()
    );
    assert_eq!(rome_data.place.as_ref().unwrap().place.country, "Italy");
    assert_eq!(rome_data.days, 4);
    assert!(
        rome_cover.is_some_and(|c| lib.pics["rome"].contains(&c)),
        "a member at the middle"
    );
    assert_eq!(
        series_cover, g["Vannes_2024_09"].2,
        "the latest event's cover"
    );
    assert!(g["Lyon"].2.is_some_and(|c| lib.pics["home"].contains(&c)));
    assert_eq!(
        members(&db, lib.model, series).await.len(),
        24,
        "a series counts the pictures of its events"
    );
    // A second refresh changes nothing.
    let r = refresh_model(&db, &text(), lib.model, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((r.flipped, r.learned), (0, 0));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn t1_t2_new_labels_and_fixed_pictures(db: PgPool) {
    let lib = setup(&db).await;
    // T1: a picture auto in Rome, tagged into Naples, is fixed there at once.
    let p = lib.pics["rome"][0];
    manual(&db, lib.user, p, "Trips.2024.Naples_2024_04").await;
    common::run_pipeline(&db, lib.user).await;
    assert_eq!(
        grouping_tags(&db, p).await,
        [
            "Abroad.Naples_2024_04",
            "Recurring.Naples_2024_04",
            "Trips.2024.Naples_2024_04"
        ]
    );
    settle(&db, &lib).await;
    let g = groups(&db, lib.model).await;
    assert!(
        members(&db, lib.model, g["Naples_2024_04"].0)
            .await
            .contains(&p)
    );
    assert!(
        !members(&db, lib.model, g["Rome_2024_02"].0)
            .await
            .contains(&p)
    );

    // A fixed picture stays out of the clustering: no conflict, and a refresh changes nothing.
    assert!(g.values().all(|(_, d, _)| !d.conflict));
    let r = refresh_model(&db, &text(), lib.model, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((r.flipped, r.learned), (0, 0));

    // T2: a new label is an event of exactly its tagged pictures.
    let (a, b) = (lib.pics["home"][20], lib.pics["home"][21]);
    for x in [a, b] {
        manual(&db, lib.user, x, "Trips.Day_at_lake").await;
    }
    settle(&db, &lib).await;
    let g = groups(&db, lib.model).await;
    let (lake, data, _) = &g["Day_at_lake"];
    assert!(data.manual);
    assert_eq!(members(&db, lib.model, *lake).await, BTreeSet::from([a, b]));
    assert_eq!(
        grouping_tags(&db, a).await,
        ["Recurring.Day_at_lake", "Trips.2024.Day_at_lake"],
        "out of the zone"
    );
    // No ghost auto event beside it, across refreshes.
    for _ in 0..2 {
        settle(&db, &lib).await;
        let g2 = groups(&db, lib.model).await;
        assert_eq!(
            g2.keys().collect::<BTreeSet<_>>(),
            g.keys().collect::<BTreeSet<_>>()
        );
        assert!(g2.values().all(|(_, d, _)| !d.conflict));
    }
    // Once its last tag goes, the manual event goes too.
    for x in [a, b] {
        remove_tag(&db, lib.user, &[x], "Trips.Day_at_lake", false).await;
    }
    settle(&db, &lib).await;
    assert!(!groups(&db, lib.model).await.contains_key("Day_at_lake"));
    assert_eq!(
        grouping_tags(&db, a).await,
        ["Recurring.Lyon", "Trips.Lyon", "Zones.Lyon"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn t3_series_removal(db: PgPool) {
    let lib = setup(&db).await;
    // `picture` (default): the picture leaves the series and its event.
    let a = lib.pics["vannes_05"][0];
    remove_tag(&db, lib.user, &[a], "Trips.2024.Vannes", false).await;
    settle(&db, &lib).await;
    assert!(
        grouping_tags(&db, a)
            .await
            .iter()
            .all(|t| !t.starts_with("Trips"))
    );
    assert!(grouping_tags(&db, a).await.is_empty(), "rejected from both");
    let b = lib.pics["vannes_05"][1];
    assert_eq!(
        grouping_tags(&db, b).await,
        ["Recurring.Vannes", "Trips.2024.Vannes.Vannes_2024_05"]
    );

    // `event`: the picture's event leaves the series, which dissolves (one event left).
    let edit = ModelEdit {
        settings: Some(json!({"series_removal": "event"})),
        ..Default::default()
    };
    board::update_model(&db, lib.user, lib.model, edit)
        .await
        .unwrap();
    let c = lib.pics["vannes_09"][0];
    remove_tag(&db, lib.user, &[c], "Trips.2024.Vannes", false).await;
    settle(&db, &lib).await;
    let g = groups(&db, lib.model).await;
    assert!(g["Vannes_2024_09"].1.detached);
    assert!(!g.contains_key("Vannes"), "the series dissolved");
    assert_eq!(
        grouping_tags(&db, c).await,
        ["Recurring.Vannes_2024_09", "Trips.2024.Vannes_2024_09"]
    );
    assert_eq!(
        grouping_tags(&db, b).await,
        ["Recurring.Vannes_2024_05", "Trips.2024.Vannes_2024_05"]
    );

    // Board `reattach` undoes it: the series forms again; only a detached event takes it.
    let reattach = || board::GroupEdit {
        correction: Some(serde_json::from_value(json!("reattach")).unwrap()),
        ..Default::default()
    };
    let (sept, may) = (g["Vannes_2024_09"].0, g["Vannes_2024_05"].0);
    assert!(
        board::update_group(&db, lib.user, lib.model, may, reattach())
            .await
            .is_err()
    );
    board::update_group(&db, lib.user, lib.model, sept, reattach())
        .await
        .unwrap();
    settle(&db, &lib).await;
    let g = groups(&db, lib.model).await;
    assert!(!g["Vannes_2024_09"].1.detached);
    assert_eq!(
        grouping_tags(&db, b).await,
        ["Recurring.Vannes", "Trips.2024.Vannes.Vannes_2024_05"]
    );
    assert_eq!(
        grouping_tags(&db, c).await,
        ["Recurring.Vannes", "Trips.2024.Vannes.Vannes_2024_09"]
    );
}

/// Groups stick to the previous run: a renamed event keeps its name and takes a new picture.
#[sqlx::test(migrator = "MIGRATOR")]
async fn stability_and_corrections(db: PgPool) {
    let lib = setup(&db).await;
    let g = groups(&db, lib.model).await;
    let rome = g["Rome_2024_02"].0;
    let patch = GroupPatch {
        slug: Some("Roma"),
        ..Default::default()
    };
    GroupingRepository::update_group(&db, lib.model, rome, &patch)
        .await
        .unwrap();
    let late = common::seed_dated_picture(&db, lib.user, at(44, 21), Some(ROME)).await;
    settle(&db, &lib).await;
    common::run_pipeline(&db, lib.user).await;
    let g = groups(&db, lib.model).await;
    assert_eq!(g["Roma"].0, rome);
    assert!(members(&db, lib.model, rome).await.contains(&late));
    assert_eq!(
        grouping_tags(&db, late).await,
        ["Abroad.Roma", "Recurring.Roma", "Trips.2024.Roma"]
    );

    // Board corrections: Lyon is not a zone; Rome's place is one.
    let correct = |c: &str| board::GroupEdit {
        correction: Some(serde_json::from_value(json!(c)).unwrap()),
        ..Default::default()
    };
    board::update_group(&db, lib.user, lib.model, g["Lyon"].0, correct("not_zone"))
        .await
        .unwrap();
    board::update_group(&db, lib.user, lib.model, rome, correct("zone"))
        .await
        .unwrap();
    assert!(
        board::update_group(&db, lib.user, lib.model, rome, correct("split_series"))
            .await
            .is_err()
    );
    settle(&db, &lib).await;
    let g = groups(&db, lib.model).await;
    assert!(!g.contains_key("Lyon") && !g.contains_key("Roma"));
    assert_eq!(
        g["Rome"].1.kind,
        archypix_back::domain::grouping::timeline::Kind::Zone
    );
    // Rome is now the largest zone: nothing is abroad.
    assert_eq!(
        grouping_tags(&db, late).await,
        ["Recurring.Rome", "Trips.Rome", "Zones.Rome"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn tree_options_and_derived_levels(db: PgPool) {
    let lib = setup(&db).await;
    let bad = tree(
        &db,
        lib.user,
        lib.model,
        "People_x",
        json!({"by_category": true}),
    )
    .await;
    assert!(matches!(bad, Err(AppError::BadRequest(_))));
    let (concepts, _) =
        common::seed_concepts_tree(&db, lib.user, "Kinds", &["Screenshot"], None).await;
    let bad = tree(
        &db,
        lib.user,
        concepts,
        "Kinds2",
        json!({"layout": ["year"]}),
    )
    .await;
    assert!(matches!(bad, Err(AppError::BadRequest(_))));
    // G3: a derived level is renamed through its display name only.
    let rename = |o: &str, n: &str| {
        let (o, n) = (TagPath::from_ltree(o), TagPath::from_ltree(n));
        let db = db.clone();
        async move { validate_rename(&db, lib.user, &o, &n).await }
    };
    assert!(matches!(
        rename("Trips.2024", "Trips.Y2024").await,
        Err(AppError::Conflict(_))
    ));
    assert!(
        rename("Trips.2024.Rome_2024_02", "Trips.2024.Roma")
            .await
            .is_ok()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn place_fields_in_rules(db: PgPool) {
    let lib = setup(&db).await;
    let raw = json!({"rules": [{
        "predicate": {"and": [
            {"field": "place_country", "eq": "France"},
            {"field": "place_city", "eq": "Lyon"}
        ]},
        "assign_tag": "Lyon_home"
    }]});
    let cfg = ServiceConfig::parse(ServiceType::Rule, &raw).unwrap();
    assert!(cfg.reads_places());
    TaggingServiceRepository::create(
        &db,
        lib.user,
        ServiceType::Rule,
        &NewService::default(),
        &cfg.to_value(),
    )
    .await
    .unwrap();
    for p in [lib.pics["home"][0], lib.pics["rome"][0]] {
        sqlx::query("UPDATE pictures SET last_pipeline_run_at = NULL WHERE id = $1")
            .bind(p)
            .execute(&db)
            .await
            .unwrap();
    }
    common::run_pipeline(&db, lib.user).await;
    let has =
        |rows: Vec<(String, String)>| rows.iter().any(|(t, s)| t == "Lyon_home" && s == "rule");
    assert!(has(tag_rows(&db, lib.pics["home"][0]).await));
    assert!(!has(tag_rows(&db, lib.pics["rome"][0]).await));
}

/// A view tree's group path shows the primary path's display name (40 §10.4); covers skip sensitive
/// pictures, at read time before the routine catches up (feature 38).
#[sqlx::test(migrator = "MIGRATOR")]
async fn view_trees_take_the_primary_name_and_covers_skip_sensitive(db: PgPool) {
    use archypix_back::services::tag_metadata::{self, CoverSource};
    let lib = setup(&db).await;
    let cache = common::InMemoryCache::new();
    let patch = |v: Value| serde_json::from_value(v).unwrap();
    tag_metadata::upsert(
        &db,
        &cache,
        lib.user,
        vec![patch(json!({"tag_path": "Trips.2024.Rome_2024_02", "display_name": "Rome 2024"}))],
    )
    .await
    .unwrap();
    let tree = || async {
        tag_metadata::list_tree(&db, &common::InMemoryCache::new(), lib.user, false)
            .await
            .unwrap()
    };
    let items = tree().await;
    let at = |path: &str| items.iter().find(|i| i.path == path).unwrap().clone();
    assert_eq!(at("Abroad.Rome_2024_02").group_name.as_deref(), Some("Rome 2024"));
    assert_eq!(at("Trips.2024.Rome_2024_02").group_name, None, "its own name, in `meta`");

    let cover = at("Abroad.Rome_2024_02").cover.unwrap();
    assert_eq!(cover.source, CoverSource::Group);
    manual(&db, lib.user, cover.picture_id, "Private").await;
    tag_metadata::upsert(&db, &cache, lib.user, vec![patch(json!({"tag_path": "Private", "sensitive": true}))])
        .await
        .unwrap();
    let items = tree().await;
    let served = items.iter().find(|i| i.path == "Abroad.Rome_2024_02").unwrap().cover.clone().unwrap();
    assert!(!served.sensitive && served.picture_id != cover.picture_id, "falls back to a safe one");

    refresh_model(&db, &text(), lib.model, None).await.unwrap().unwrap();
    let new = groups(&db, lib.model).await["Rome_2024_02"].2.unwrap();
    assert_ne!(new, cover.picture_id, "the routine picks a non-sensitive member");
}
