//! Grouping models, trees and concepts (feature 40 phase 3): tree validation, projection through
//! the pipeline, the model refresh, corrections (C1–C3, refusals), renames and merges. Stub text
//! and image vectors: a picture embedded as `text_vector(p)` scores ≈ 1 on the prompt `p`.

mod common;

use archypix_back::domain::grouping::GroupingKind;
use archypix_back::domain::grouping::concepts::ConceptData;
use archypix_back::domain::tag::TagPath;
use archypix_back::domain::tagging::{NewService, ServiceConfig, ServiceType, TaggingService};
use archypix_back::infra::redis::Cache;
use archypix_back::repository::grouping::GroupingRepository;
use archypix_back::repository::picture::ResolvedSelection;
use archypix_back::repository::tag::TagRepository;
use archypix_back::repository::tagging::TaggingServiceRepository;
use archypix_back::routines::RoutineHandle;
use archypix_back::services::grouping::board::{self, NewGroup, NewModel};
use archypix_back::services::grouping::refresh::refresh_model;
use archypix_back::services::grouping::{self, BatchModels, RunModels};
use archypix_back::services::ml::text::TextEncoder;
use archypix_back::services::tags::{self, TagBatchOutcome};
use archypix_common::error::AppError;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

struct Kinds {
    user: Uuid,
    model: Uuid,
    tree: Uuid,
    screenshot: Uuid,
    document: Uuid,
    receipt: Uuid,
}

fn text() -> Arc<TextEncoder> {
    Arc::new(TextEncoder::stub())
}

async fn concept(
    db: &PgPool,
    user: Uuid,
    model: Uuid,
    slug: &str,
    parent: Option<Uuid>,
    exclusive: bool,
) -> Uuid {
    board::create_group(
        db,
        user,
        model,
        NewGroup {
            slug: slug.into(),
            parent_id: parent,
            data: ConceptData {
                prompts: vec![slug.to_lowercase()],
                threshold: Some(0.5),
                exclusive,
                probe: None,
            },
        },
    )
    .await
    .unwrap()
    .id
}

/// Create a `grouping` tree through the same validation as the API.
async fn tree(
    db: &PgPool,
    user: Uuid,
    model: Uuid,
    root: &str,
    extra: Value,
    gates: NewService,
) -> Result<Uuid, AppError> {
    let mut raw = json!({"model_id": model, "root": root});
    raw.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let ServiceConfig::Grouping(cfg) =
        ServiceConfig::parse(ServiceType::Grouping, &raw).map_err(AppError::BadRequest)?
    else {
        unreachable!()
    };
    let cfg = grouping::validate_tree(db, user, None, cfg).await?;
    let svc = TaggingServiceRepository::create(
        db,
        user,
        ServiceType::Grouping,
        &gates,
        &serde_json::to_value(cfg).unwrap(),
    )
    .await?;
    Ok(svc.id)
}

async fn new_model(db: &PgPool, user: Uuid, requires: &[&str]) -> Uuid {
    board::create_model(
        db,
        user,
        NewModel {
            kind: GroupingKind::Concepts,
            name: "Kinds".into(),
            requires: requires.iter().map(|s| s.to_string()).collect(),
            excludes: vec![],
            settings: None,
        },
    )
    .await
    .unwrap()
    .id
}

/// Kinds: Screenshot, Document (exclusive) → Receipt, Letter; a primary tree at `Kinds`.
async fn setup(db: &PgPool, extra: Value) -> Kinds {
    let user = common::seed_user_bare(db).await;
    let model = new_model(db, user, &[]).await;
    let screenshot = concept(db, user, model, "Screenshot", None, false).await;
    let document = concept(db, user, model, "Document", None, true).await;
    let receipt = concept(db, user, model, "Receipt", Some(document), false).await;
    concept(db, user, model, "Letter", Some(document), false).await;
    let tree = tree(db, user, model, "Kinds", extra, NewService::default())
        .await
        .unwrap();
    Kinds {
        user,
        model,
        tree,
        screenshot,
        document,
        receipt,
    }
}

/// `(path, source)` rows of a picture, sorted.
async fn rows(db: &PgPool, picture: Uuid) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT tag_path::text, source::text FROM tags WHERE picture_id = $1 ORDER BY 1, 2",
    )
    .bind(picture)
    .fetch_all(db)
    .await
    .unwrap()
}

fn r(path: &str, source: &str) -> (String, String) {
    (path.into(), source.into())
}

async fn manual(db: &PgPool, user: Uuid, picture: Uuid, tag: &str) {
    TagRepository::batch_assign(db, user, &[picture], &[tag.to_string()])
        .await
        .unwrap();
}

async fn remove(
    db: &PgPool,
    user: Uuid,
    pictures: &[Uuid],
    tag: &str,
    dry_run: bool,
) -> TagBatchOutcome {
    let cache = common::InMemoryCache::new();
    tags::batch_edit_tags(
        db,
        &cache as &dyn Cache,
        &RoutineHandle::disconnected(),
        user,
        &ResolvedSelection::explicit(pictures.to_vec()),
        &[],
        &[tag.to_string()],
        dry_run,
    )
    .await
    .unwrap()
}

async fn refresh(db: &PgPool, model: Uuid) -> usize {
    refresh_model(db, &text(), model, None)
        .await
        .unwrap()
        .unwrap()
        .flipped
}

async fn rejected(db: &PgPool, model: Uuid, picture: Uuid) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT group_id FROM rejections WHERE model_id = $1 AND picture_id = $2")
        .bind(model)
        .bind(picture)
        .fetch_all(db)
        .await
        .unwrap()
}

/// Whether a pipeline batch over `pictures` would wake the model (the handshake).
async fn handshake_wakes(db: &PgPool, user: Uuid, pictures: &[Uuid]) -> bool {
    let services = TaggingServiceRepository::list_enabled_by_owner(db, user)
        .await
        .unwrap();
    let run = RunModels::load(db, &text(), user, &services, &configs(&services))
        .await
        .unwrap();
    let mut batch = BatchModels::load(db, &run, pictures).await.unwrap();
    let tags = TagRepository::list_for_pictures(db, pictures)
        .await
        .unwrap();
    for (svc, cfg) in services
        .iter()
        .filter_map(|s| Some((s, s.grouping_config().ok()?)))
    {
        let _ = svc;
        for &p in pictures {
            let manual: Vec<TagPath> = tags
                .iter()
                .filter(|t| {
                    t.picture_id == p && t.source == archypix_back::domain::tag::TagSource::Manual
                })
                .map(|t| TagPath::from_ltree(t.tag_path.as_str()))
                .collect();
            batch.project(&cfg, p, false, &manual, &manual);
        }
    }
    !batch.into_wakes().is_empty()
}

fn configs(services: &[TaggingService]) -> HashMap<Uuid, ServiceConfig> {
    services
        .iter()
        .filter_map(|s| Some((s.id, ServiceConfig::parse(s.service_type, &s.config).ok()?)))
        .collect()
}

async fn tree_cfg(
    db: &PgPool,
    user: Uuid,
    id: Uuid,
) -> archypix_back::domain::grouping::GroupingConfig {
    TaggingServiceRepository::get_by_owner_and_id(db, user, id)
        .await
        .unwrap()
        .unwrap()
        .grouping_config()
        .unwrap()
}

/// A tag rename as `POST /tags/rename` + the cascade run it.
async fn rename(db: &PgPool, user: Uuid, old: &str, new: &str) -> Result<(), AppError> {
    let (old, new) = (TagPath::from_ltree(old), TagPath::from_ltree(new));
    grouping::corrections::validate_rename(db, user, &old, &new).await?;
    let cache = common::InMemoryCache::new();
    tags::cascade_rename(db, &cache as &dyn Cache, user, &old, &new).await?;
    Ok(())
}

// ── Validation ─────────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn tree_validation_primary_overlap_and_scope(db: PgPool) {
    let k = setup(&db, json!({})).await;
    assert!(
        tree_cfg(&db, k.user, k.tree).await.is_primary(),
        "a model's first tree is primary"
    );

    let bad = |e: Result<Uuid, AppError>| matches!(e, Err(AppError::BadRequest(_)));
    let second = tree(
        &db,
        k.user,
        k.model,
        "Docs",
        json!({"primary": true}),
        NewService::default(),
    )
    .await;
    assert!(bad(second), "one primary per model");
    let view = tree(
        &db,
        k.user,
        k.model,
        "Docs",
        json!({}),
        NewService::default(),
    )
    .await
    .unwrap();
    assert!(
        !tree_cfg(&db, k.user, view).await.is_primary(),
        "later trees are read-only views"
    );

    for root in ["Kinds.Sub", "Docs", "Docs.X"] {
        let other = new_model(&db, k.user, &[]).await;
        assert!(
            bad(tree(&db, k.user, other, root, json!({}), NewService::default()).await),
            "{root} overlaps a grouping root"
        );
    }
    let scoped = new_model(&db, k.user, &["Mine.Stuff"]).await;
    assert!(bad(tree(
        &db,
        k.user,
        scoped,
        "Mine",
        json!({}),
        NewService::default()
    )
    .await));
    let alien = Uuid::new_v4();
    assert!(bad(tree(
        &db,
        k.user,
        k.model,
        "Elsewhere",
        json!({"select": {"include": [alien]}}),
        NewService::default()
    )
    .await));
    assert!(bad(tree(
        &db,
        k.user,
        k.model,
        "Other",
        json!({"by_category": true}),
        NewService::default()
    )
    .await));
}

// ── Concepts: C1–C3 ────────────────────────────────────────────────────────────

/// C1: a match is S, a manual tag is a positive (M+S), and in an exclusive parent manual wins.
#[sqlx::test(migrator = "MIGRATOR")]
async fn c1_manual_tags_are_positives(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let auto =
        common::seed_analysed_picture(&db, k.user, "a", common::text_vector("screenshot")).await;
    let man = common::seed_analysed_picture(&db, k.user, "b", common::text_vector("noise")).await;
    manual(&db, k.user, man, "Kinds.Screenshot").await;
    let excl = common::seed_analysed_picture(&db, k.user, "c", common::text_vector("letter")).await;
    manual(&db, k.user, excl, "Kinds.Document.Receipt").await;
    common::run_pipeline(&db, k.user).await;

    assert_eq!(rows(&db, auto).await, [r("Kinds.Screenshot", "grouping")]);
    assert_eq!(
        rows(&db, man).await,
        [
            r("Kinds.Screenshot", "grouping"),
            r("Kinds.Screenshot", "manual")
        ]
    );
    assert_eq!(
        rows(&db, excl).await,
        [
            r("Kinds.Document.Receipt", "grouping"),
            r("Kinds.Document.Receipt", "manual")
        ],
        "Letter scores but the manual Receipt wins the exclusive Document"
    );

    refresh(&db, k.model).await;
    let counts: Vec<(String, i32)> = GroupingRepository::list_groups(&db, k.model)
        .await
        .unwrap()
        .into_iter()
        .map(|g| (g.slug, g.member_count))
        .collect();
    assert!(counts.contains(&("Screenshot".into(), 2)) && counts.contains(&("Receipt".into(), 1)));
    let _ = (k.document, k.receipt, k.tree);
}

/// C2 + the handshake: a new label seeds its concept, and the loop settles after one more run.
#[sqlx::test(migrator = "MIGRATOR")]
async fn c2_new_label_seeds_a_concept_and_converges(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p = common::seed_analysed_picture(&db, k.user, "a", common::text_vector("noise")).await;
    manual(&db, k.user, p, "Kinds.Van").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, p).await, [r("Kinds.Van", "manual")]);
    assert!(
        handshake_wakes(&db, k.user, &[p]).await,
        "an unseeded label wakes the model"
    );

    assert_eq!(refresh(&db, k.model).await, 1);
    assert!(
        GroupingRepository::list_groups(&db, k.model)
            .await
            .unwrap()
            .iter()
            .any(|g| g.slug == "Van")
    );
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, p).await,
        [r("Kinds.Van", "grouping"), r("Kinds.Van", "manual")]
    );

    assert!(
        !handshake_wakes(&db, k.user, &[p]).await,
        "solution and cache agree"
    );
    assert_eq!(refresh(&db, k.model).await, 0, "stable");
}

/// C3: removing a grouping tag records a negative; only that picture flips.
#[sqlx::test(migrator = "MIGRATOR")]
async fn c3_removal_is_a_rejection(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p =
        common::seed_analysed_picture(&db, k.user, "a", common::text_vector("screenshot")).await;
    let q =
        common::seed_analysed_picture(&db, k.user, "b", common::text_vector("screenshot")).await;
    common::run_pipeline(&db, k.user).await;
    refresh(&db, k.model).await;

    let TagBatchOutcome::DryRun(dry) = remove(&db, k.user, &[p], "Kinds.Screenshot", true).await
    else {
        panic!()
    };
    assert_eq!(dry.removed, Some(1), "a primary grouping tag is removable");
    remove(&db, k.user, &[p], "Kinds.Screenshot", false).await;
    assert!(rows(&db, p).await.is_empty(), "the S row goes at once");
    assert_eq!(rejected(&db, k.model, p).await, [k.screenshot]);
    common::run_pipeline(&db, k.user).await;
    assert!(rows(&db, p).await.is_empty());
    assert_eq!(rows(&db, q).await, [r("Kinds.Screenshot", "grouping")]);
    assert_eq!(
        refresh(&db, k.model).await,
        1,
        "only the rejected picture flips"
    );

    // A later manual tag beats the rejection, which the routine then collects.
    manual(&db, k.user, p, "Kinds.Screenshot").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, p).await,
        [
            r("Kinds.Screenshot", "grouping"),
            r("Kinds.Screenshot", "manual")
        ]
    );
    refresh(&db, k.model).await;
    assert!(rejected(&db, k.model, p).await.is_empty());
}

/// P13 / P15 on a concepts tree: the `unmatched` bucket and read-only trees are not removable.
#[sqlx::test(migrator = "MIGRATOR")]
async fn unmatched_and_read_only_tags_are_locked(db: PgPool) {
    let k = setup(&db, json!({"unmatched": "Other"})).await;
    tree(
        &db,
        k.user,
        k.model,
        "Docs",
        json!({"select": {"subtree": k.document}}),
        NewService::default(),
    )
    .await
    .unwrap();
    let none = common::seed_analysed_picture(&db, k.user, "a", common::text_vector("noise")).await;
    let doc = common::seed_analysed_picture(&db, k.user, "b", common::text_vector("noise")).await;
    manual(&db, k.user, doc, "Kinds.Document.Receipt").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, none).await, [r("Kinds.Other", "grouping")]);
    assert!(
        rows(&db, doc)
            .await
            .contains(&r("Docs.Receipt", "grouping"))
    );

    for (pic, tag) in [(none, "Kinds.Other"), (doc, "Docs.Receipt")] {
        let TagBatchOutcome::DryRun(dry) = remove(&db, k.user, &[pic], tag, true).await else {
            panic!()
        };
        assert_eq!(dry.removed, Some(0), "{tag} is locked");
        remove(&db, k.user, &[pic], tag, false).await;
        common::run_pipeline(&db, k.user).await;
        assert!(
            rows(&db, pic).await.contains(&r(tag, "grouping")),
            "{tag} stays"
        );
        assert!(rejected(&db, k.model, pic).await.is_empty());
    }
}

// ── Gates and subtags ───────────────────────────────────────────────────────────

/// Scope gates bound what the model sees; tree gates only what that tree shows.
#[sqlx::test(migrator = "MIGRATOR")]
async fn scope_gates_and_tree_gates(db: PgPool) {
    let user = common::seed_user_bare(&db).await;
    let model = new_model(&db, user, &["Photos"]).await;
    concept(&db, user, model, "Screenshot", None, false).await;
    let gates = NewService {
        excludes: vec!["Private".into()],
        ..Default::default()
    };
    tree(&db, user, model, "Kinds", json!({}), gates)
        .await
        .unwrap();
    let out =
        common::seed_analysed_picture(&db, user, "a", common::text_vector("screenshot")).await;
    let hidden =
        common::seed_analysed_picture(&db, user, "b", common::text_vector("screenshot")).await;
    manual(&db, user, hidden, "Photos.Private").await;
    manual(&db, user, hidden, "Private").await;
    let shown =
        common::seed_analysed_picture(&db, user, "c", common::text_vector("screenshot")).await;
    manual(&db, user, shown, "Photos").await;
    common::run_pipeline(&db, user).await;

    assert!(rows(&db, out).await.is_empty(), "out of scope");
    assert!(
        !rows(&db, hidden)
            .await
            .iter()
            .any(|(p, _)| p.starts_with("Kinds")),
        "tree gate"
    );
    assert!(
        rows(&db, shown)
            .await
            .contains(&r("Kinds.Screenshot", "grouping"))
    );

    refresh_model(&db, &text(), model, None).await.unwrap();
    let members = GroupingRepository::member_pictures(&db, model, &[])
        .await
        .unwrap();
    assert!(members.contains(&hidden) && members.contains(&shown) && !members.contains(&out));
}

/// Invariant 5: other services' subtags and manual subtags under a group are not concepts.
#[sqlx::test(migrator = "MIGRATOR")]
async fn subtags_under_a_group_are_free(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let seg = json!({"version": 1, "root_tag": "Kinds.Screenshot", "bands": [
        {"from": null, "to": null, "template": "{year}"}]});
    TaggingServiceRepository::create(
        &db,
        k.user,
        ServiceType::Segmentation,
        &NewService::default(),
        &seg,
    )
    .await
    .unwrap();
    let p = common::seed_analysed_picture(&db, k.user, "a", common::text_vector("noise")).await;
    sqlx::query("UPDATE pictures SET captured_at = '2024-05-01' WHERE id = $1")
        .bind(p)
        .execute(&db)
        .await
        .unwrap();
    manual(&db, k.user, p, "Kinds.Screenshot.Mine").await;
    common::run_pipeline(&db, k.user).await;
    refresh(&db, k.model).await;
    common::run_pipeline(&db, k.user).await;

    let slugs: Vec<String> = GroupingRepository::list_groups(&db, k.model)
        .await
        .unwrap()
        .into_iter()
        .map(|g| g.slug)
        .collect();
    assert!(!slugs.iter().any(|s| s == "Mine" || s == "2024"));
    let tags = rows(&db, p).await;
    assert!(
        tags.contains(&r("Kinds.Screenshot", "grouping")),
        "the subtag asserts its group"
    );
    assert!(tags.contains(&r("Kinds.Screenshot.Mine", "manual")));
    assert!(tags.contains(&r("Kinds.Screenshot.2024", "segment")));

    // Removing the subtag only drops it.
    remove(&db, k.user, &[p], "Kinds.Screenshot.Mine", false).await;
    assert!(rejected(&db, k.model, p).await.is_empty());
}

// ── Renames and merges ─────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn rename_merge_and_refusals(db: PgPool) {
    let k = setup(&db, json!({"unmatched": "Other"})).await;
    tree(
        &db,
        k.user,
        k.model,
        "Docs",
        json!({}),
        NewService::default(),
    )
    .await
    .unwrap();
    let p = common::seed_analysed_picture(&db, k.user, "a", common::text_vector("noise")).await;
    manual(&db, k.user, p, "Kinds.Screenshot").await;
    let rename = |old, new| rename(&db, k.user, old, new);
    let conflict = |e: Result<(), AppError>| matches!(e, Err(AppError::Conflict(_)));
    assert!(
        conflict(rename("Kinds.Other", "Kinds.Misc").await),
        "the bucket"
    );
    assert!(
        conflict(rename("Docs.Screenshot", "Docs.Shot").await),
        "read-only tree"
    );
    assert!(
        conflict(rename("Kinds.Screenshot", "Elsewhere.Screenshot").await),
        "leaves the root"
    );
    assert!(
        conflict(rename("Kinds.Screenshot", "Kinds.Nothing.Screenshot").await),
        "no such parent"
    );

    // Free label: a slug rename, manual rows follow.
    rename("Kinds.Screenshot", "Kinds.Capture").await.unwrap();
    let groups = GroupingRepository::list_groups(&db, k.model).await.unwrap();
    assert_eq!(
        groups.iter().find(|g| g.id == k.screenshot).unwrap().slug,
        "Capture"
    );
    assert!(rows(&db, p).await.contains(&r("Kinds.Capture", "manual")));

    // An existing sibling: a merge; decisions move, the source is a tombstone.
    GroupingRepository::insert_rejections(&db, k.model, &[(p, k.screenshot)])
        .await
        .unwrap();
    rename("Kinds.Capture", "Kinds.Document").await.unwrap();
    let live: Vec<Uuid> = GroupingRepository::list_groups(&db, k.model)
        .await
        .unwrap()
        .iter()
        .map(|g| g.id)
        .collect();
    assert!(!live.contains(&k.screenshot) && live.contains(&k.document));
    assert_eq!(rejected(&db, k.model, p).await, [k.document]);
    let merged: ConceptData = serde_json::from_value(
        GroupingRepository::list_groups(&db, k.model)
            .await
            .unwrap()
            .into_iter()
            .find(|g| g.id == k.document)
            .unwrap()
            .data,
    )
    .unwrap();
    assert!(
        merged.prompts.contains(&"screenshot".to_string()),
        "prompts are united"
    );
    let _ = k.receipt;
}

/// The root renames with the config, and a board delete drops the group's manual tags.
#[sqlx::test(migrator = "MIGRATOR")]
async fn root_rename_and_board_delete(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p = common::seed_analysed_picture(&db, k.user, "a", common::text_vector("noise")).await;
    manual(&db, k.user, p, "Kinds.Document.Receipt").await;
    rename(&db, k.user, "Kinds", "Types").await.unwrap();
    let svc = TaggingServiceRepository::get_by_owner_and_id(&db, k.user, k.tree)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(svc.grouping_config().unwrap().root, "Types");

    board::delete_group(&db, k.user, k.model, k.document)
        .await
        .unwrap();
    assert!(
        rows(&db, p).await.is_empty(),
        "manual tags under the group go"
    );
    let left: Vec<String> = GroupingRepository::list_groups(&db, k.model)
        .await
        .unwrap()
        .into_iter()
        .map(|g| g.slug)
        .collect();
    assert_eq!(left, ["Screenshot"], "the subtree goes with it");
}

/// §3 invariant 7: an analysis landing re-dirties the rows of users with a grouping tree.
#[sqlx::test(migrator = "MIGRATOR")]
async fn analyses_invalidate_users_with_a_tree(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p = common::seed_thumbnailed_picture(&db, k.user, "a").await;
    common::run_pipeline(&db, k.user).await;
    let dirty = |db: PgPool| async move {
        sqlx::query_scalar::<_, bool>(
            "SELECT last_pipeline_run_at IS NULL FROM pictures WHERE id = $1",
        )
        .bind(p)
        .fetch_one(&db)
        .await
        .unwrap()
    };
    assert!(!dirty(db.clone()).await);
    common::record_embedding(&db, p, "a", common::text_vector("screenshot")).await;
    assert!(dirty(db.clone()).await);
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, p).await, [r("Kinds.Screenshot", "grouping")]);
}

// ── Endpoints ──────────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn endpoints_models_groups_and_pictures(db: PgPool) {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use tower::ServiceExt;
    let settings = archypix_back::infra::settings::test_settings_with(&[]);
    let app = archypix_back::api::routes(settings.clone())
        .with_state(common::test_app_state(db.clone(), &settings));
    let user = common::seed_user(&db, "alice", "pass").await;
    let token = common::federation::user_jwt(&settings, "alice", user);
    let call = |method: &str, uri: String, body: Option<Value>| {
        let req = Request::builder()
            .method(method)
            .uri(format!("/api/authenticated{uri}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
            .unwrap();
        let app = app.clone();
        async move {
            let resp = app.oneshot(req).await.unwrap();
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
            )
        }
    };

    let (s, _) = call(
        "POST",
        "/grouping-models".into(),
        Some(json!({"kind": "people"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, model) = call(
        "POST",
        "/grouping-models".into(),
        Some(json!({"kind": "concepts", "name": "Kinds"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let id = model["id"].as_str().unwrap().to_string();
    let (s, group) = call(
        "POST",
        format!("/grouping-models/{id}/groups"),
        Some(json!({"slug": "Screenshot", "prompts": ["screenshot"], "threshold": 0.5})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{group}");
    assert_eq!(group["data"]["prompts"], json!(["screenshot"]));
    let (s, _) = call(
        "POST",
        format!("/grouping-models/{id}/groups"),
        Some(json!({"slug": "Screenshot"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);

    let (s, svc) = call(
        "POST",
        "/tagging-services".into(),
        Some(json!({"service_type": "grouping", "config": {"model_id": id, "root": "Kinds"}})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{svc}");
    assert_eq!(svc["config"]["primary"], true);
    let (s, _) = call(
        "POST",
        "/tagging-services".into(),
        Some(
            json!({"service_type": "grouping", "prune_shadowed_manual_tags": true,
                    "config": {"model_id": id, "root": "Other"}}),
        ),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);

    let p = common::seed_analysed_picture(&db, user, "a", common::text_vector("screenshot")).await;
    common::run_pipeline(&db, user).await;
    refresh_model(&db, &text(), id.parse().unwrap(), None)
        .await
        .unwrap();
    let (s, groups) = call("GET", format!("/grouping-models/{id}/groups"), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(groups[0]["path"], "Kinds.Screenshot");
    assert_eq!(groups[0]["member_count"], 1);
    let gid = groups[0]["id"].as_str().unwrap();
    let (s, page) = call(
        "GET",
        format!("/grouping-models/{id}/pictures?group={gid}&page_size=10"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{page}");
    assert_eq!(page["items"][0]["id"], p.to_string());
    let (_, page) = call(
        "GET",
        format!("/grouping-models/{id}/pictures?state=unmatched"),
        None,
    )
    .await;
    assert_eq!(page["items"].as_array().map(Vec::len), Some(0));

    let (s, _) = call(
        "POST",
        "/tags/rename".into(),
        Some(json!({"old_tag": "Kinds.Screenshot", "new_tag": "Elsewhere"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, tags) = call(
        "GET",
        format!("/tags?picture_id={p}&with_sources=true"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(tags["tags"][0]["sources"][0]["removable"], true);
}

// ── Review follow-ups ───────────────────────────────────────────────────────────

/// A picture-level wake re-solves only those pictures.
#[sqlx::test(migrator = "MIGRATOR")]
async fn picture_wakes_resolve_only_their_pictures(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p =
        common::seed_analysed_picture(&db, k.user, "a", common::text_vector("screenshot")).await;
    let q =
        common::seed_analysed_picture(&db, k.user, "b", common::text_vector("screenshot")).await;
    let r = refresh_model(&db, &text(), k.model, Some(&[p]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.flipped, 1);
    let cached = GroupingRepository::derived(&db, k.model, None)
        .await
        .unwrap();
    assert!(cached.contains_key(&p) && !cached.contains_key(&q));
    assert_eq!(
        refresh(&db, k.model).await,
        1,
        "the full scan picks up the other"
    );
}

/// An encoder failure scores only the failed prompts as nothing, and the routine writes nothing.
#[sqlx::test(migrator = "MIGRATOR")]
async fn encoder_failure_keeps_cached_prompts_and_blocks_the_routine(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p =
        common::seed_analysed_picture(&db, k.user, "a", common::text_vector("screenshot")).await;
    refresh(&db, k.model).await; // caches every prompt so far
    let broken = Arc::new(TextEncoder::new(Box::new(|| {
        Err(archypix_ml::MlError::Model("offline".into()))
    })));
    let trees = grouping::trees(&db, k.user).await.unwrap();
    let model = GroupingRepository::get_model(&db, k.model)
        .await
        .unwrap()
        .unwrap();
    let loaded = grouping::load_model(&db, &broken, model.clone(), &trees)
        .await
        .unwrap();
    assert_eq!(loaded.unembedded, 0, "cache hits need no encoder");
    concept(&db, k.user, k.model, "Brand_new", None, false).await;
    let loaded = grouping::load_model(&db, &broken, model, &trees)
        .await
        .unwrap();
    assert_eq!(loaded.unembedded, 1);
    assert!(
        loaded
            .concepts()
            .unwrap()
            .score(k.screenshot, &common::text_vector("screenshot"))
            .unwrap()
            > 0.9
    );
    assert!(refresh_model(&db, &broken, k.model, None).await.is_err());
    assert!(
        GroupingRepository::derived(&db, k.model, None)
            .await
            .unwrap()
            .contains_key(&p)
    );
}

/// Renaming above a root re-checks root overlap; scope gates follow a rename.
#[sqlx::test(migrator = "MIGRATOR")]
async fn root_renames_keep_roots_apart_and_scopes_follow(db: PgPool) {
    let k = setup(&db, json!({"unmatched": "Other"})).await;
    let other = new_model(&db, k.user, &["Photos.Mine"]).await;
    concept(&db, k.user, other, "Car", None, false).await;
    tree(&db, k.user, other, "Docs", json!({}), NewService::default())
        .await
        .unwrap();
    let conflict = |e: Result<(), AppError>| matches!(e, Err(AppError::Conflict(_)));
    assert!(conflict(rename(&db, k.user, "Kinds", "Docs.Kinds").await));
    assert!(
        conflict(rename(&db, k.user, "Docs", "Photos.Mine.Docs").await),
        "onto its scope"
    );
    rename(&db, k.user, "Photos", "Pics").await.unwrap();
    let m = GroupingRepository::get_model(&db, other)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(m.requires, ["Pics.Mine"]);

    let bucket = board::create_group(
        &db,
        k.user,
        k.model,
        NewGroup {
            slug: "Other".into(),
            parent_id: None,
            data: ConceptData::default(),
        },
    )
    .await;
    assert!(matches!(bucket, Err(AppError::BadRequest(_))));
}

// ── Phase 4: probes, concept_score, covers ─────────────────────────────────────────

/// `normalise((1 - t)·a + t·b)`.
fn mix(a: &[f32], b: &[f32], t: f32) -> Vec<f32> {
    let v: Vec<f32> = a
        .iter()
        .zip(b)
        .map(|(a, b)| (1.0 - t) * a + t * b)
        .collect();
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.into_iter().map(|x| x / n).collect()
}

async fn dirty(db: &PgPool, picture: Uuid) -> bool {
    sqlx::query_scalar("SELECT last_pipeline_run_at IS NULL FROM pictures WHERE id = $1")
        .bind(picture)
        .fetch_one(db)
        .await
        .unwrap()
}

async fn set_captured(db: &PgPool, picture: Uuid, at: &str) {
    sqlx::query("UPDATE pictures SET captured_at = $2::text::timestamp WHERE id = $1")
        .bind(picture)
        .bind(at)
        .execute(db)
        .await
        .unwrap();
}

/// A probe takes over at 3 positives and flips a borderline picture zero-shot missed; a
/// picture-level wake widens to every picture, yet only flipped pictures are invalidated.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_probe_flips_a_borderline_picture_after_three_positives(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let v = common::text_vector("a van, seen from the side");
    let mut positives = Vec::new();
    for i in 0..3 {
        let e = mix(&v, &common::text_vector(&format!("pos{i}")), 0.2);
        positives.push(common::seed_analysed_picture(&db, k.user, &format!("p{i}"), e).await);
    }
    let border = mix(&v, &common::text_vector("border"), 0.3);
    let border = common::seed_analysed_picture(&db, k.user, "border", border).await;
    let mut background = Vec::new();
    for i in 0..20 {
        let e = common::text_vector(&format!("bg{i}"));
        background.push(common::seed_analysed_picture(&db, k.user, &format!("bg{i}"), e).await);
    }
    for &p in &positives[..2] {
        manual(&db, k.user, p, "Kinds.Screenshot").await;
    }
    common::run_pipeline(&db, k.user).await;
    refresh(&db, k.model).await;
    common::run_pipeline(&db, k.user).await;
    assert!(rows(&db, border).await.is_empty(), "zero-shot misses it");

    manual(&db, k.user, positives[2], "Kinds.Screenshot").await;
    common::run_pipeline(&db, k.user).await;
    let learnt = refresh_model(&db, &text(), k.model, Some(&positives[2..]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(learnt.learned, 1);
    assert_eq!(
        learnt.flipped, 2,
        "the new positive and the borderline picture"
    );
    assert!(dirty(&db, border).await && dirty(&db, positives[2]).await);
    for &p in background.iter().chain(&positives[..2]) {
        assert!(
            !dirty(&db, p).await,
            "only flipped pictures are invalidated"
        );
    }
    let screenshot = GroupingRepository::list_groups(&db, k.model)
        .await
        .unwrap()
        .into_iter()
        .find(|g| g.id == k.screenshot)
        .unwrap();
    let data = ConceptData::from_group(&screenshot);
    assert_eq!(data.probe.as_ref().map(|p| p.positives), Some(3));
    assert!(screenshot.data.get("probe").is_some());

    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, border).await, [r("Kinds.Screenshot", "grouping")]);
    assert!(!handshake_wakes(&db, k.user, &[border]).await);
    let again = refresh_model(&db, &text(), k.model, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((again.learned, again.flipped), (0, 0), "stable");

    // Board reads show the example counts, never the weights.
    let views = board::list_groups(&db, k.user, k.model).await.unwrap();
    let view = views.iter().find(|g| g.group.id == k.screenshot).unwrap();
    assert!(view.group.data.get("probe").is_none());
    assert_eq!(view.group.data["learned"]["positives"], 3);

    // Back under 3 positives: back to zero-shot.
    remove(&db, k.user, &[positives[0]], "Kinds.Screenshot", false).await;
    let back = refresh_model(&db, &text(), k.model, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back.learned, 1);
    common::run_pipeline(&db, k.user).await;
    assert!(rows(&db, border).await.is_empty());
}

/// A decision the pipeline does not project (out of the tree's gates) still wakes the model,
/// which learns from it (§19 phase 3 carry-over).
#[sqlx::test(migrator = "MIGRATOR")]
async fn decisions_out_of_tree_gates_wake_the_model(db: PgPool) {
    let user = common::seed_user_bare(&db).await;
    let model = new_model(&db, user, &[]).await;
    concept(&db, user, model, "Screenshot", None, false).await;
    let gates = NewService {
        requires: vec!["Shown".into()],
        ..Default::default()
    };
    tree(&db, user, model, "Kinds", json!({}), gates)
        .await
        .unwrap();
    let p = common::seed_analysed_picture(&db, user, "a", common::text_vector("noise")).await;
    let idle = common::seed_analysed_picture(&db, user, "b", common::text_vector("noise")).await;
    manual(&db, user, p, "Kinds.Screenshot").await;

    let services = TaggingServiceRepository::list_enabled_by_owner(&db, user)
        .await
        .unwrap();
    let run = RunModels::load(&db, &text(), user, &services, &configs(&services))
        .await
        .unwrap();
    let mut batch = BatchModels::load(&db, &run, &[p, idle]).await.unwrap();
    let decision = [TagPath::from_ltree("Kinds.Screenshot")];
    batch.settle(p, false, &decision, &decision);
    batch.settle(idle, false, &[], &[]);
    assert_eq!(batch.into_wakes().get(&model), Some(&vec![p]));

    refresh_model(&db, &text(), model, Some(&[p]))
        .await
        .unwrap();
    assert!(
        GroupingRepository::derived(&db, model, None)
            .await
            .unwrap()
            .contains_key(&p),
        "the routine learns from it"
    );
}

/// `concept_score` in a rule: above / below its threshold; no analysis reads as missing.
#[sqlx::test(migrator = "MIGRATOR")]
async fn concept_score_rules_match_on_their_threshold(db: PgPool) {
    let user = common::seed_user_bare(&db).await;
    let raw = json!({"rules": [{
        "predicate": {"concept_score": {"prompt": "beach", "min": 0.5}},
        "assign_tag": "Auto.Beach"
    }]});
    let cfg = ServiceConfig::parse(ServiceType::Rule, &raw).unwrap();
    TaggingServiceRepository::create(
        &db,
        user,
        ServiceType::Rule,
        &NewService::default(),
        &cfg.to_value(),
    )
    .await
    .unwrap();
    let beach = common::seed_analysed_picture(&db, user, "a", common::text_vector("beach")).await;
    let forest = common::seed_analysed_picture(&db, user, "b", common::text_vector("forest")).await;
    let unanalysed = common::seed_picture(&db, user).await;
    common::run_pipeline(&db, user).await;
    assert_eq!(rows(&db, beach).await, [r("Auto.Beach", "rule")]);
    assert!(rows(&db, forest).await.is_empty());
    assert!(rows(&db, unanalysed).await.is_empty());
}

/// Tag payload covers: explicit → the group's derived cover → the most recent direct capture.
#[sqlx::test(migrator = "MIGRATOR")]
async fn cover_resolution_order(db: PgPool) {
    use archypix_back::services::tag_metadata::{self, CoverSource};
    let k = setup(&db, json!({})).await;
    let s = common::text_vector("screenshot");
    let best = common::seed_analysed_picture(&db, k.user, "a", s.clone()).await;
    let weaker = mix(&s, &common::text_vector("noise"), 0.86);
    let weaker = common::seed_analysed_picture(&db, k.user, "b", weaker).await;
    set_captured(&db, best, "2024-01-01 00:00:00").await;
    set_captured(&db, weaker, "2025-01-01 00:00:00").await;
    let old = common::seed_picture_with_tag(&db, k.user, "Plain.A").await;
    let new = common::seed_picture_with_tag(&db, k.user, "Plain.A").await;
    set_captured(&db, old, "2020-01-01 00:00:00").await;
    set_captured(&db, new, "2021-01-01 00:00:00").await;
    common::run_pipeline(&db, k.user).await;
    refresh(&db, k.model).await;
    common::run_pipeline(&db, k.user).await;
    assert!(
        rows(&db, weaker)
            .await
            .contains(&r("Kinds.Screenshot", "grouping"))
    );

    let cache = common::InMemoryCache::new();
    let cover = |items: &[tag_metadata::TagListItem], path: &str| {
        items
            .iter()
            .find(|i| i.path == path)
            .and_then(|i| i.cover.clone())
            .map(|c| (c.picture_id, c.source, c.focus))
    };
    let tree = tag_metadata::list_tree(&db, &cache, k.user, false)
        .await
        .unwrap();
    assert_eq!(
        cover(&tree, "Kinds.Screenshot"),
        Some((best, CoverSource::Group, None)),
        "the best-scored member, not the latest"
    );
    assert_eq!(
        cover(&tree, "Plain.A"),
        Some((new, CoverSource::Recent, None))
    );
    assert_eq!(
        cover(&tree, "Plain"),
        None,
        "the client walks down to a child"
    );

    let focus = vec![0.1, 0.1, 0.5, 0.5];
    tag_metadata::upsert(
        &db,
        &cache,
        k.user,
        vec![
            serde_json::from_value(json!({
                "tag_path": "Kinds.Screenshot", "cover_picture_id": weaker, "cover_focus": focus
            }))
            .unwrap(),
        ],
    )
    .await
    .unwrap();
    let tree = tag_metadata::list_tree(&db, &cache, k.user, false)
        .await
        .unwrap();
    assert_eq!(
        cover(&tree, "Kinds.Screenshot"),
        Some((weaker, CoverSource::Explicit, Some(focus)))
    );
}

/// A rule prompt the encoder cannot embed: saving refuses (503); in the pipeline that service alone
/// fails closed, keeping its tags, while the others run.
#[sqlx::test(migrator = "MIGRATOR")]
async fn unembeddable_rule_prompts_fail_closed_per_service(db: PgPool) {
    use archypix_back::routines::models::ModelRoutines;
    use archypix_back::routines::pipeline::{PipelineRun, evaluation};
    let user = common::seed_user_bare(&db).await;
    let rule = |prompt: &str, tag: &str| {
        let mut pred = json!({"concept_score": {"prompt": prompt, "min": 0.5}});
        if prompt.is_empty() {
            pred = json!({"and": []});
        }
        ServiceConfig::parse(
            ServiceType::Rule,
            &json!({"rules": [{"predicate": pred, "assign_tag": tag}]}),
        )
        .unwrap()
    };
    let broken = Arc::new(TextEncoder::new(Box::new(|| {
        Err(archypix_ml::MlError::Model("offline".into()))
    })));
    let dunes = rule("dunes", "Auto.Dunes");
    assert!(matches!(
        broken.embed_all(&db, dunes.prompts()).await,
        Err(AppError::ServiceUnavailable(_))
    ));

    let beach = rule("beach", "Auto.Beach");
    let svc = TaggingServiceRepository::create(
        &db,
        user,
        ServiceType::Rule,
        &NewService::default(),
        &beach.to_value(),
    )
    .await
    .unwrap();
    TaggingServiceRepository::create(
        &db,
        user,
        ServiceType::Rule,
        &NewService::default(),
        &rule("", "Auto.All").to_value(),
    )
    .await
    .unwrap();
    let p = common::seed_analysed_picture(&db, user, "a", common::text_vector("beach")).await;
    common::run_pipeline(&db, user).await;
    assert_eq!(
        rows(&db, p).await,
        [r("Auto.All", "rule"), r("Auto.Beach", "rule")]
    );

    // The prompt changes behind the API (no warm cache) while the encoder is down.
    TaggingServiceRepository::set_config(&db, user, svc.id, ServiceType::Rule, &dunes.to_value())
        .await
        .unwrap();
    let q = common::seed_analysed_picture(&db, user, "b", common::text_vector("dunes")).await;
    let settings = archypix_back::infra::settings::test_settings_with(&[]);
    let (federation, cache) = common::make_federation(&settings);
    let models = ModelRoutines::default();
    let waker = RoutineHandle::<Uuid>::disconnected();
    let run = PipelineRun {
        db: &db,
        federation: &federation,
        cache: cache.as_ref(),
        settings: &settings,
        waker: &waker,
        text: &broken,
        models: &models,
    };
    evaluation::run_for_user(&run, user).await.unwrap();
    assert_eq!(
        rows(&db, p).await,
        [r("Auto.All", "rule"), r("Auto.Beach", "rule")],
        "kept as they were"
    );
    assert_eq!(
        rows(&db, q).await,
        [r("Auto.All", "rule")],
        "the other rule ran"
    );
    let blocked = TaggingServiceRepository::get_by_owner_and_id(&db, user, svc.id)
        .await
        .unwrap()
        .unwrap();
    assert!(blocked.last_error_msg.is_some());

    // The encoder is back: the rule re-derives and its error clears.
    sqlx::query("UPDATE pictures SET last_pipeline_run_at = NULL")
        .execute(&db)
        .await
        .unwrap();
    common::run_pipeline(&db, user).await;
    assert_eq!(rows(&db, p).await, [r("Auto.All", "rule")]);
    assert_eq!(
        rows(&db, q).await,
        [r("Auto.All", "rule"), r("Auto.Dunes", "rule")]
    );
    let healed = TaggingServiceRepository::get_by_owner_and_id(&db, user, svc.id)
        .await
        .unwrap()
        .unwrap();
    assert!(healed.last_error_msg.is_none());
}
