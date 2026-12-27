//! End-to-end tagging-pipeline tests: live re-derivation, always-on removal, and the
//! service-lifecycle tag handling (promotion on delete, removal on disable).

mod common;

use archypix_back::domain::tag::TagSource;
use archypix_back::domain::tagging::{NewService, ServiceConfig, ServicePatch, ServiceType};
use archypix_back::routines::RoutineHandle;
use archypix_back::routines::pipeline;
use archypix_back::infra::settings::test_settings_with;
use archypix_back::repository::tag::TagRepository;
use archypix_back::repository::tag_metadata::TagMetadataRepository;
use archypix_back::repository::tagging::TaggingServiceRepository;
use archypix_back::services;
use sqlx::PgPool;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Run the pipeline once for `user` with throwaway deps + test settings.
async fn run_pipeline(db: &PgPool, user: Uuid) {
    let (fed, cache) = common::make_federation(&test_settings_with(&[]));
    let waker = RoutineHandle::<Uuid>::disconnected();
    pipeline::run_once_for_user(
        db,
        &fed,
        cache.as_ref(),
        &test_settings_with(&[]),
        &waker,
        user,
    )
    .await
    .unwrap();
}

/// Insert a picture captured in 2024 so a `captured_at` year=2024 rule matches it.
async fn seed_picture_2024(db: &PgPool, user_id: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query!(
        "INSERT INTO pictures (id, local_user_id, captured_at, exif_sync_status) \
         VALUES ($1, $2, '2024-06-01 12:00:00', 'synced')",
        id,
        user_id,
    )
    .execute(db)
    .await
    .unwrap();
    id
}

/// Create an empty Rule service.
async fn create_rule_service(db: &PgPool, owner: Uuid) -> Uuid {
    let config = serde_json::json!({ "rules": [] });
    TaggingServiceRepository::create(
        db,
        owner,
        ServiceType::Rule,
        &NewService::default(),
        &config,
    )
    .await
    .unwrap()
    .id
}

/// Replace a rule service's whole config with `rules` (mirrors the `PUT /{id}/config` path).
async fn set_rules(db: &PgPool, owner: Uuid, svc: Uuid, rules: Vec<serde_json::Value>) {
    let config = serde_json::json!({ "rules": rules });
    assert!(
        TaggingServiceRepository::set_config(db, owner, svc, ServiceType::Rule, &config)
            .await
            .unwrap()
    );
}

/// Append a rule (predicate + assign_tag) to a rule service and return its generated id.
async fn add_rule(
    db: &PgPool,
    owner: Uuid,
    svc: Uuid,
    predicate: serde_json::Value,
    tag: &str,
) -> Uuid {
    let id = Uuid::new_v4();
    let mut rules: Vec<serde_json::Value> = rule_objects(db, owner, svc).await;
    rules.push(serde_json::json!({ "id": id, "predicate": predicate, "assign_tag": tag }));
    set_rules(db, owner, svc, rules).await;
    id
}

/// The raw rule objects of a rule service, in stored order.
async fn rule_objects(db: &PgPool, owner: Uuid, svc: Uuid) -> Vec<serde_json::Value> {
    TaggingServiceRepository::get_by_owner_and_id(db, owner, svc)
        .await
        .unwrap()
        .unwrap()
        .config["rules"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Rule ids of a rule service, in stored order.
async fn rule_ids(db: &PgPool, owner: Uuid, svc: Uuid) -> Vec<Uuid> {
    TaggingServiceRepository::get_by_owner_and_id(db, owner, svc)
        .await
        .unwrap()
        .unwrap()
        .rule_config()
        .unwrap()
        .rules
        .into_iter()
        .map(|r| r.id)
        .collect()
}

/// Create a Rule service with a single "captured in 2024" rule assigning `tag`.
async fn seed_rule_service(db: &PgPool, owner: Uuid, tag: &str) -> Uuid {
    let svc = create_rule_service(db, owner).await;
    add_rule(
        db,
        owner,
        svc,
        serde_json::json!({"field": "captured_at", "year": 2024}),
        tag,
    )
    .await;
    svc
}

fn has_tag(tags: &[archypix_back::domain::tag::Tag], path: &str) -> bool {
    tags.iter().any(|t| t.tag_path == path)
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn pipeline_assigns_matching_rule_tag(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    seed_rule_service(&db, user, "Photos.Y2024").await;

    run_pipeline(&db, user).await;

    let tags = TagRepository::list_for_picture(&db, user, pic)
        .await
        .unwrap();
    let tag = tags
        .iter()
        .find(|t| t.tag_path == "Photos.Y2024")
        .expect("rule tag assigned");
    assert_eq!(tag.source, TagSource::Rule);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn pipeline_removes_tag_when_rule_no_longer_produces_it(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    let svc = seed_rule_service(&db, user, "Photos.Y2024").await;

    run_pipeline(&db, user).await;
    assert!(has_tag(
        &TagRepository::list_for_picture(&db, user, pic)
            .await
            .unwrap(),
        "Photos.Y2024"
    ));

    // Drop the rule (empty the config) and re-invalidate — the service now produces nothing.
    set_rules(&db, user, svc, vec![]).await;
    TaggingServiceRepository::touch_invalidated(&db, svc)
        .await
        .unwrap();

    run_pipeline(&db, user).await;

    assert!(
        !has_tag(
            &TagRepository::list_for_picture(&db, user, pic)
                .await
                .unwrap(),
            "Photos.Y2024"
        ),
        "stale pipeline tag removed"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn pipeline_leaves_manual_tags_untouched(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    let svc = seed_rule_service(&db, user, "Photos.Y2024").await;
    TagRepository::batch_assign(&db, user, &[pic], &["My.Manual".to_string()])
        .await
        .unwrap();

    run_pipeline(&db, user).await;

    // Disable the service → its tags go, manual survives.
    let disable = ServicePatch {
        enabled: Some(false),
        ..Default::default()
    };
    TaggingServiceRepository::update(&db, user, svc, &disable)
        .await
        .unwrap();
    TagRepository::remove_service_tags(&db, svc).await.unwrap();

    let tags = TagRepository::list_for_picture(&db, user, pic)
        .await
        .unwrap();
    assert!(
        !has_tag(&tags, "Photos.Y2024"),
        "disabled service tag removed"
    );
    assert!(has_tag(&tags, "My.Manual"), "manual tag kept");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn deleting_service_promotes_its_tags_to_manual(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    let svc = seed_rule_service(&db, user, "Photos.Y2024").await;

    run_pipeline(&db, user).await;

    let deleted = services::tagging::delete_service(&db, &common::InMemoryCache::new(), user, svc, true)
        .await
        .unwrap();
    assert!(deleted);

    let tags = TagRepository::list_for_picture(&db, user, pic)
        .await
        .unwrap();
    let tag = tags
        .iter()
        .find(|t| t.tag_path == "Photos.Y2024")
        .expect("promoted tag still present");
    assert_eq!(tag.source, TagSource::Manual);
    assert!(tag.source_id.is_none());
}

/// A structured AND predicate over EXIF/file fields (feature 13) is evaluated end-to-end through
/// the pipeline, reading camera fields from `exif_data` and the derived exposure time.
#[sqlx::test(migrator = "MIGRATOR")]
async fn pipeline_evaluates_composed_exif_predicate(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;

    // A Fujifilm photo at ISO 400, 1/2 s exposure, captured in summer 2024.
    let pic = Uuid::new_v4();
    sqlx::query!(
        r#"INSERT INTO pictures (id, local_user_id, captured_at, mime_type, exif_data, exif_sync_status)
           VALUES ($1, $2, '2024-07-15 10:00:00', 'image/jpeg',
                   '{"camera_brand": "FUJIFILM", "iso_speed": 400,
                     "exposure_time_num": 1, "exposure_time_den": 2}'::jsonb, 'synced')"#,
        pic,
        user,
    )
    .execute(&db)
    .await
    .unwrap();

    let svc = create_rule_service(&db, user).await;
    // (Fujifilm, case-insensitive) AND ISO in [100, 800] AND summer AND exposure ≥ 0.5 s.
    let predicate = serde_json::json!({
        "and": [
            {"field": "camera_brand", "eq": "fujifilm", "ignore_case": true},
            {"field": "iso_speed", "min": 100, "max": 800},
            {"field": "captured_at", "season": "summer"},
            {"field": "exposure_time", "min": 0.5}
        ]
    });
    add_rule(&db, user, svc, predicate, "Camera.Fuji").await;

    run_pipeline(&db, user).await;

    let tags = TagRepository::list_for_picture(&db, user, pic)
        .await
        .unwrap();
    let tag = tags
        .iter()
        .find(|t| t.tag_path == "Camera.Fuji")
        .expect("composed predicate matched");
    assert_eq!(tag.source, TagSource::Rule);
}

/// The `creator` field (feature 26 integration) resolves to the displayed creator and is matchable
/// end-to-end: a picture with a set creator gets tagged; the owner-default of a NULL-creator picture
/// (which resolves to `@owner:domain`, not the plain string) does not match a plain-text rule.
#[sqlx::test(migrator = "MIGRATOR")]
async fn pipeline_matches_creator_field(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;

    let credited = Uuid::new_v4();
    sqlx::query!(
        r#"INSERT INTO pictures (id, local_user_id, creator, exif_sync_status)
           VALUES ($1, $2, 'Grandpa''s camera', 'synced')"#,
        credited,
        user,
    )
    .execute(&db)
    .await
    .unwrap();
    // A NULL-creator owned picture resolves to the owner identity `@alice:…`, not "Grandpa".
    let owner_default = common::seed_picture(&db, user).await;

    let svc = create_rule_service(&db, user).await;
    add_rule(
        &db,
        user,
        svc,
        serde_json::json!({"field": "creator", "contains": "grandpa", "ignore_case": true}),
        "Family.Grandpa",
    )
    .await;
    // The `owner` field resolves to `@alice:…` for both (owned) pictures — a string match on it.
    add_rule(
        &db,
        user,
        svc,
        serde_json::json!({"field": "owner", "contains": "alice"}),
        "Owned.Alice",
    )
    .await;

    run_pipeline(&db, user).await;

    let tags = TagRepository::list_for_picture(&db, user, credited)
        .await
        .unwrap();
    assert!(
        tags.iter().any(|t| t.tag_path == "Family.Grandpa"),
        "creator rule matched the credited picture"
    );
    assert!(
        tags.iter().any(|t| t.tag_path == "Owned.Alice"),
        "owner rule matched (owned by alice)"
    );
    let other = TagRepository::list_for_picture(&db, user, owner_default)
        .await
        .unwrap();
    assert!(
        !other.iter().any(|t| t.tag_path == "Family.Grandpa"),
        "owner-default creator does not match a plain-text creator rule"
    );
    assert!(
        other.iter().any(|t| t.tag_path == "Owned.Alice"),
        "owner rule matched the owner-default picture too (both owned by alice)"
    );
}

/// Editing a rule's predicate re-derives its tags on the next pipeline run.
#[sqlx::test(migrator = "MIGRATOR")]
async fn editing_rule_predicate_updates_tags(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    let svc = seed_rule_service(&db, user, "Photos.Y2024").await;

    run_pipeline(&db, user).await;
    assert!(has_tag(
        &TagRepository::list_for_picture(&db, user, pic)
            .await
            .unwrap(),
        "Photos.Y2024"
    ));

    // Edit the rule so it now matches a different year — the old tag goes, no new one appears.
    let rule_id = rule_ids(&db, user, svc).await[0];
    set_rules(
        &db,
        user,
        svc,
        vec![serde_json::json!({
            "id": rule_id,
            "predicate": {"field": "captured_at", "year": 1999},
            "assign_tag": "Photos.Y1999",
        })],
    )
    .await;
    TaggingServiceRepository::touch_invalidated(&db, svc)
        .await
        .unwrap();

    run_pipeline(&db, user).await;
    let tags = TagRepository::list_for_picture(&db, user, pic)
        .await
        .unwrap();
    assert!(!has_tag(&tags, "Photos.Y2024"), "old tag removed");
    assert!(
        !has_tag(&tags, "Photos.Y1999"),
        "1999 rule does not match a 2024 picture"
    );
}

/// A rule service's config is stored verbatim in array order (order = the submitted order).
#[sqlx::test(migrator = "MIGRATOR")]
async fn rule_config_preserves_array_order(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let svc = create_rule_service(&db, user).await;
    let p = |y: i32| serde_json::json!({"field": "captured_at", "year": y});
    let r1 = add_rule(&db, user, svc, p(2021), "T.A").await;
    let r2 = add_rule(&db, user, svc, p(2022), "T.B").await;
    assert_eq!(
        rule_ids(&db, user, svc).await,
        vec![r1, r2],
        "seeded in creation order"
    );

    // Replacing the config with a reordered array is the only reorder path now.
    let reordered: Vec<_> = rule_objects(&db, user, svc)
        .await
        .into_iter()
        .rev()
        .collect();
    set_rules(&db, user, svc, reordered).await;

    assert_eq!(
        rule_ids(&db, user, svc).await,
        vec![r2, r1],
        "config array order is preserved verbatim"
    );
}

/// A calendar-segmentation service assigns the single resolved band tag (feature 20).
#[sqlx::test(migrator = "MIGRATOR")]
async fn segmentation_assigns_single_band_tag(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await; // captured 2024-06-01

    let config = serde_json::json!({
        "version": 1,
        "root_tag": "Photos.Travel",
        "bands": [
            { "from": "2024-01-01", "to": "2025-01-01", "template": "{year}/{month}",
              "parts": { "month": { "format": { "numeric": false } } } }
        ]
    });
    TaggingServiceRepository::create(
        &db,
        user,
        ServiceType::Segmentation,
        &NewService::default(),
        &config,
    )
    .await
    .unwrap();

    run_pipeline(&db, user).await;

    let tags = TagRepository::list_for_picture(&db, user, pic)
        .await
        .unwrap();
    // Only the deepest label is stored (the ancestor is virtual) with source = segment.
    let seg: Vec<_> = tags
        .iter()
        .filter(|t| t.source == TagSource::Segment)
        .collect();
    assert_eq!(seg.len(), 1, "exactly one segment tag");
    assert_eq!(seg[0].tag_path, "Photos.Travel.2024.June");
}

/// A calendar over everything, its config as given.
async fn seed_calendar(db: &PgPool, user: Uuid, template: &str, bind: bool) -> Uuid {
    let config = calendar(template, bind);
    let fields = NewService::default();
    TaggingServiceRepository::create(db, user, ServiceType::Segmentation, &fields, &config)
        .await
        .unwrap()
        .id
}

fn calendar(template: &str, bind: bool) -> serde_json::Value {
    let raw = serde_json::json!({
        "version": 1, "root_tag": "Years", "bind_dir_name": bind,
        "bands": [{ "from": null, "to": null, "template": template }]
    });
    ServiceConfig::parse(ServiceType::Segmentation, &raw)
        .unwrap()
        .to_value()
}

/// What `PUT /{id}/config` does, then a run.
async fn replace_calendar(db: &PgPool, user: Uuid, svc: Uuid, template: &str, bind: bool) {
    let config = calendar(template, bind);
    TaggingServiceRepository::set_config(db, user, svc, ServiceType::Segmentation, &config)
        .await
        .unwrap();
    TaggingServiceRepository::touch_invalidated(db, svc).await.unwrap();
    run_pipeline(db, user).await;
}

/// A tag's `(display_name, webdav_dir_name)`.
async fn tag_names(db: &PgPool, user: Uuid, path: &str) -> (Option<String>, Option<String>) {
    let rows = TagMetadataRepository::find_many(db, user, &[path.to_string()]).await;
    let row = rows.unwrap().pop();
    row.map_or((None, None), |m| (m.display_name, m.webdav_dir_name))
}

fn both(display: &str, dir: Option<&str>) -> (Option<String>, Option<String>) {
    (Some(display.to_string()), dir.map(str::to_string))
}

/// Feature 34 §5.1: a calendar names its tags, and the names follow its config.
#[sqlx::test(migrator = "MIGRATOR")]
async fn calendar_names_follow_the_config(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    let svc = seed_calendar(&db, user, "🌲 {year}/{month} – trips", false).await;
    run_pipeline(&db, user).await;
    let (year, month) = ("Years.2024", "Years.2024.6_trips");
    assert_eq!(rows(&db, user, pic).await, [(month.to_string(), TagSource::Segment)]);
    assert_eq!(tag_names(&db, user, year).await, both("🌲 2024", None));
    assert_eq!(tag_names(&db, user, month).await, both("6 – trips", None));

    // Nothing changed: nothing is written.
    let stamps = || async {
        sqlx::query_scalar::<_, chrono::NaiveDateTime>(
            "SELECT updated_at FROM tag_metadata WHERE user_id = $1 ORDER BY tag_path",
        )
        .bind(user)
        .fetch_all(&db)
        .await
        .unwrap()
    };
    let before = stamps().await;
    seed_picture_2024(&db, user).await;
    run_pipeline(&db, user).await;
    assert_eq!(stamps().await, before);

    replace_calendar(&db, user, svc, "🌳 {year}/{month} – trips", true).await;
    assert_eq!(tag_names(&db, user, year).await, both("🌳 2024", Some("🌳 2024")));
    assert_eq!(tag_names(&db, user, month).await, both("6 – trips", Some("6 – trips")));

    replace_calendar(&db, user, svc, "{year}/{month} – trips", false).await;
    assert_eq!(tag_names(&db, user, year).await, (None, None), "the label says it");
    assert_eq!(tag_names(&db, user, month).await, both("6 – trips", None), "unbound");
}

/// Feature 34 §5.1: names the user set stay through runs and config changes.
#[sqlx::test(migrator = "MIGRATOR")]
async fn calendar_names_leave_the_users_names(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    seed_picture_2024(&db, user).await;
    let (_, cache) = common::make_federation(&test_settings_with(&[]));
    let edit = |json: serde_json::Value| {
        let patch = vec![serde_json::from_value(json).unwrap()];
        services::tag_metadata::upsert(&db, cache.as_ref(), user, patch)
    };
    let path = "Years.2024";
    edit(serde_json::json!({ "tag_path": path, "webdav_dir_name": "Mine" }))
        .await
        .unwrap();
    let svc = seed_calendar(&db, user, "🌲 {year}", true).await;
    run_pipeline(&db, user).await;
    assert_eq!(tag_names(&db, user, path).await, both("🌲 2024", Some("Mine")));

    edit(serde_json::json!({ "tag_path": path, "display_name": "Best year", "color": "#ff0000" }))
        .await
        .unwrap();
    replace_calendar(&db, user, svc, "🌳 {year}", true).await;
    assert_eq!(tag_names(&db, user, path).await, both("Best year", Some("Mine")));
    replace_calendar(&db, user, svc, "{year}", false).await;
    assert_eq!(tag_names(&db, user, path).await, both("Best year", Some("Mine")));
}

/// Migration 0045: stored templates move from `.` to `/` and keep producing the same tags.
#[sqlx::test(migrator = "MIGRATOR")]
async fn calendar_templates_migrate_to_slashes(db: PgPool) {
    MIGRATOR.undo(&db, 44).await.unwrap();
    let user = common::seed_user(&db, "alice", "pass").await;
    let old = serde_json::json!({
        "version": 1, "root_tag": "Photos.Years",
        "bands": [
            { "from": "2030-01-01", "to": null, "template": "Trip/{year}.{month}" },
            { "from": null, "to": null, "template": "{year}.{month}",
              "parts": { "year": { "stride": 5, "format": { "bound": "range", "range_sep": "/" } },
                         "month": { "format": { "pad": 2 } } } }
        ]
    });
    let plain = serde_json::json!({
        "version": 1, "root_tag": "Y",
        "bands": [{ "from": null, "to": null, "template": "{year}.{month}" }]
    });
    let rule = serde_json::json!({ "rules": [], "bands": [{ "template": "a.b" }] });
    let mut ids = Vec::new();
    for (kind, config) in [
        ("segmentation", &old),
        ("segmentation", &plain),
        ("rule", &rule),
    ] {
        ids.push(
            sqlx::query_scalar::<_, Uuid>(
                "INSERT INTO tagging_services (owner_id, name, service_type, config, position, last_invalidated_at)
                 VALUES ($1, '', $2::service_type, $3, 0, '2020-01-01') RETURNING id",
            )
            .bind(user)
            .bind(kind)
            .bind(config)
            .fetch_one(&db)
            .await
            .unwrap(),
        );
    }
    MIGRATOR.run(&db).await.unwrap();

    let stored = TaggingServiceRepository::list_by_owner(&db, user).await.unwrap();
    let get = |i: usize| stored.iter().find(|s| s.id == ids[i]).unwrap();
    let mut expected = old.clone();
    expected["bands"][0]["template"] = "Trip-{year}/{month}".into();
    expected["bands"][1]["template"] = "{year}/{month}".into();
    expected["bands"][1]["parts"]["year"]["format"]["range_sep"] = "-".into();
    assert_eq!(get(0).config, expected);
    let config = get(0).segmentation_config().unwrap();
    config.validate().unwrap();
    let tag = |date: &str| config.resolve(Some(date.parse().unwrap())).unwrap().tag;
    assert_eq!(tag("2031-02-01T00:00:00").as_ltree(), "Photos.Years.Trip_2031.2");
    assert_eq!(tag("2024-02-01T00:00:00").as_ltree(), "Photos.Years.2020_2025.02");

    assert_eq!(get(1).config["bands"][0]["template"], "{year}/{month}");
    assert_eq!(get(2).config, rule, "other services are left alone");
    let touched = |i: usize| get(i).last_invalidated_at.date() > "2020-01-01".parse().unwrap();
    assert!(touched(0) && !touched(1), "only a calendar with names to give runs again");
}

// ─── feature 39: shadowed manual tag pruning ──────────────────────────────────────

/// A rule service with `fields`, whose single "captured in 2024" rule assigns `tag`.
async fn seed_gated_rule(db: &PgPool, owner: Uuid, fields: NewService, tag: &str) -> Uuid {
    let config = serde_json::json!({ "rules": [{
        "predicate": {"field": "captured_at", "year": 2024}, "assign_tag": tag
    }]});
    let config = archypix_back::domain::tagging::ServiceConfig::parse(ServiceType::Rule, &config)
        .unwrap()
        .to_value();
    TaggingServiceRepository::create(db, owner, ServiceType::Rule, &fields, &config)
        .await
        .unwrap()
        .id
}

/// `(path, source)` of every tag row on `pic`, sorted.
async fn rows(db: &PgPool, user: Uuid, pic: Uuid) -> Vec<(String, TagSource)> {
    let mut out: Vec<(String, TagSource)> = TagRepository::list_for_picture(db, user, pic)
        .await
        .unwrap()
        .into_iter()
        .map(|t| (t.tag_path, t.source))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn pruning(requires: &[&str]) -> NewService {
    NewService {
        requires: requires.iter().map(|s| s.to_string()).collect(),
        prune_shadowed_manual_tags: true,
        ..Default::default()
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn prune_reduces_a_shadow_to_its_gate_anchor(db: PgPool) {
    // §4.4 worked example: gated on Era, the service produces Era.2026 over a manual Era.2026
    // (as WebDAV write-back leaves it). The anchor + prune must land in one statement (edge 7).
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    TagRepository::batch_assign(&db, user, &[pic], &["Era.2026".to_string()])
        .await
        .unwrap();
    seed_gated_rule(&db, user, pruning(&["Era"]), "Era.2026").await;

    run_pipeline(&db, user).await;
    let expected = vec![
        ("Era".to_string(), TagSource::Manual),
        ("Era.2026".to_string(), TagSource::Rule),
    ];
    assert_eq!(rows(&db, user, pic).await, expected);

    // Stable: the next run's gate decisions are unchanged (§4.6).
    archypix_back::repository::pipeline::PipelineRepository::invalidate(&db, &[pic])
        .await
        .unwrap();
    run_pipeline(&db, user).await;
    assert_eq!(rows(&db, user, pic).await, expected);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn prune_without_anchor_drops_the_manual_row(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    TagRepository::batch_assign(
        &db,
        user,
        &[pic],
        &["Travel".to_string(), "Keep".to_string()],
    )
    .await
    .unwrap();
    seed_gated_rule(&db, user, pruning(&[]), "Travel").await;

    run_pipeline(&db, user).await;
    assert_eq!(
        rows(&db, user, pic).await,
        vec![
            ("Keep".to_string(), TagSource::Manual),
            ("Travel".to_string(), TagSource::Rule),
        ]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn prune_is_opt_in_and_backfills_on_toggle(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    TagRepository::batch_assign(&db, user, &[pic], &["Travel".to_string()])
        .await
        .unwrap();
    let svc = seed_gated_rule(&db, user, NewService::default(), "Travel").await;

    run_pipeline(&db, user).await;
    assert!(
        rows(&db, user, pic)
            .await
            .contains(&("Travel".to_string(), TagSource::Manual)),
        "DEFAULT false leaves the shadow alone"
    );

    // Toggling the option invalidates the service, which dirties the picture (§4.6).
    let (_, cache) = common::make_federation(&test_settings_with(&[]));
    let patch = ServicePatch {
        prune_shadowed_manual_tags: Some(true),
        ..Default::default()
    };
    services::tagging::update_service(&db, cache.as_ref(), user, svc, &patch, false)
        .await
        .unwrap()
        .unwrap();
    run_pipeline(&db, user).await;
    assert_eq!(
        rows(&db, user, pic).await,
        vec![("Travel".to_string(), TagSource::Rule)]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn keep_list_floors_the_prune(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    TagRepository::batch_assign(&db, user, &[pic], &["Era.2026.Vietnam".to_string()])
        .await
        .unwrap();
    let fields = NewService {
        keep_manual_tags: vec!["Era.2026".to_string()],
        ..pruning(&["Era"])
    };
    seed_gated_rule(&db, user, fields, "Era.2026.Vietnam").await;

    run_pipeline(&db, user).await;
    assert_eq!(
        rows(&db, user, pic).await,
        vec![
            ("Era.2026".to_string(), TagSource::Manual),
            ("Era.2026.Vietnam".to_string(), TagSource::Rule),
        ]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn disabling_with_promote_keeps_a_pruned_tag(db: PgPool) {
    // §4.7: with the shadow gone, disabling drops the tag unless it is promoted.
    let user = common::seed_user(&db, "alice", "pass").await;
    let pic = seed_picture_2024(&db, user).await;
    TagRepository::batch_assign(&db, user, &[pic], &["Travel".to_string()])
        .await
        .unwrap();
    let svc = seed_gated_rule(&db, user, pruning(&[]), "Travel").await;
    run_pipeline(&db, user).await;

    let (_, cache) = common::make_federation(&test_settings_with(&[]));
    let disable = ServicePatch {
        enabled: Some(false),
        ..Default::default()
    };
    services::tagging::update_service(&db, cache.as_ref(), user, svc, &disable, true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        rows(&db, user, pic).await,
        vec![("Travel".to_string(), TagSource::Manual)]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn an_invalidation_during_a_run_is_not_lost(db: PgPool) {
    use archypix_back::repository::pipeline::PipelineRepository;
    let user = common::seed_user(&db, "alice", "pass").await;
    let (a, b) = (seed_picture_2024(&db, user).await, seed_picture_2024(&db, user).await);
    let loaded = PipelineRepository::find_dirty_for_user(&db, user).await.unwrap();
    let seen = |id: Uuid| loaded.iter().find(|p| p.id == id).unwrap().pipeline_dirty_at;
    // A rename cascade re-dirties `b` while the run evaluates the pictures it loaded.
    PipelineRepository::invalidate(&db, &[b]).await.unwrap();
    let run_at = PipelineRepository::now(&db).await.unwrap();
    PipelineRepository::mark_run(&db, &[a, b], &[seen(a), seen(b)], run_at).await.unwrap();
    let dirty: Vec<Uuid> = PipelineRepository::find_dirty_for_user(&db, user).await.unwrap().iter().map(|p| p.id).collect();
    assert_eq!(dirty, vec![b]);
}
