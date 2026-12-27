//! The people model (feature 40 phase 6): the §10.6 P / F / G / D cases through the pipeline, the
//! model refresh and the face API, plus discovery, pin remapping, people rule leaves, covers and
//! the `faces_enabled` switch. Stub face vectors: person X's prototype is axis `X`, a face
//! `near(X, cos, n)` sits at cosine `cos` from it (the rest on a private axis `n`).

mod common;

use common::{add_manual_tag as manual, tag_row as r, tag_rows as rows};

use archypix_back::domain::grouping::GroupingKind;
use archypix_back::domain::grouping::people::{PersonData, Pin, Prototype};
use archypix_back::domain::tagging::{NewService, ServiceConfig, ServiceType};
use archypix_back::domain::user_settings::UserSettingsPatch;
use archypix_back::infra::redis::Cache;
use archypix_back::repository::grouping::GroupingRepository;
use archypix_back::repository::ml::MlRepository;
use archypix_back::repository::pipeline::PipelineRepository;
use archypix_back::repository::tagging::TaggingServiceRepository;
use archypix_back::services::grouping::faces::{self, FaceEdit, PersonChoice};
use archypix_back::services::grouping::refresh::refresh_model;
use archypix_back::services::grouping::{self, board};
use archypix_back::services::ml::text::TextEncoder;
use archypix_back::services::{tags, user_settings};
use archypix_common::error::AppError;
use archypix_ml::thresholds::{SIM_AUTO, SIM_PLAUSIBLE};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

const STRONG: f32 = 0.95;
/// Plausible for an asserted person, below automatic placement.
const MID: f32 = (SIM_PLAUSIBLE + SIM_AUTO) / 2.0;
const ALICE: usize = 0;
const BOB: usize = 2;
const CAROL: usize = 4;

fn text() -> Arc<TextEncoder> {
    Arc::new(TextEncoder::stub())
}

fn near(axis: usize, cos: f32, noise: usize) -> Vec<f32> {
    common::face_vector(&[(axis, cos), (noise, (1.0 - cos * cos).max(0.0).sqrt())])
}

struct People {
    user: Uuid,
    model: Uuid,
}

/// A people model with its primary tree at `People` (`extra` options).
async fn setup(db: &PgPool, extra: Value) -> People {
    let user = common::seed_user_bare(db).await;
    let model = board::people_model(db, user).await.unwrap().id;
    tree(db, user, model, "People", extra).await.unwrap();
    People { user, model }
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

/// A person, with one prototype on `axis` when known.
async fn person(db: &PgPool, k: &People, slug: &str, axis: Option<usize>) -> Uuid {
    person_data(db, k, slug, axis, false).await
}

async fn person_data(
    db: &PgPool,
    k: &People,
    slug: &str,
    axis: Option<usize>,
    unnamed: bool,
) -> Uuid {
    let data = PersonData {
        unnamed,
        prototypes: axis
            .map(|a| Prototype {
                face: Uuid::new_v4(),
                vector: near(a, 1.0, 511),
            })
            .into_iter()
            .collect(),
        ..Default::default()
    };
    GroupingRepository::create_group(
        db,
        k.model,
        slug,
        None,
        &serde_json::to_value(data).unwrap(),
    )
    .await
    .unwrap()
    .id
}

/// A picture with these faces, and their ids in order.
async fn pic(db: &PgPool, k: &People, hash: &str, faces: &[Vec<f32>]) -> (Uuid, Vec<Uuid>) {
    let p = common::seed_face_picture(db, k.user, hash, faces).await;
    let ids = MlRepository::faces(db, &[p], archypix_ml::MODEL_SET)
        .await
        .unwrap()
        .remove(&p)
        .unwrap_or_default()
        .into_iter()
        .map(|f| f.id)
        .collect();
    (p, ids)
}

async fn remove(db: &PgPool, user: Uuid, picture: Uuid, tag: &str) {
    common::remove_tag(db, user, &[picture], tag, false).await;
}

async fn refresh(db: &PgPool, model: Uuid) {
    refresh_model(db, &text(), model, None)
        .await
        .unwrap()
        .unwrap();
}

/// Pipeline, model refresh, pipeline: a decision fully applied.
async fn settle(db: &PgPool, k: &People) {
    common::run_pipeline(db, k.user).await;
    refresh(db, k.model).await;
    common::run_pipeline(db, k.user).await;
}

async fn edit(db: &PgPool, k: &People, p: Uuid, face: Uuid, person: Option<PersonChoice>) {
    faces::edit_face(db, &text(), k.user, p, face, FaceEdit { person })
        .await
        .unwrap();
}

async fn group(db: &PgPool, model: Uuid, slug: &str) -> Option<Uuid> {
    GroupingRepository::list_groups(db, model)
        .await
        .unwrap()
        .into_iter()
        .find(|g| g.slug == slug)
        .map(|g| g.id)
}

async fn rejected(db: &PgPool, model: Uuid, picture: Uuid) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT group_id FROM rejections WHERE model_id = $1 AND picture_id = $2")
        .bind(model)
        .bind(picture)
        .fetch_all(db)
        .await
        .unwrap()
}

// ── Model and trees ───────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn people_model_and_tree_options(db: PgPool) {
    let k = setup(&db, json!({})).await;
    assert_eq!(
        board::people_model(&db, k.user).await.unwrap().id,
        k.model,
        "one per user"
    );
    let new = board::NewModel {
        kind: GroupingKind::People,
        name: "x".into(),
        requires: vec![],
        excludes: vec![],
        settings: None,
    };
    assert!(matches!(
        board::create_model(&db, k.user, new).await,
        Err(AppError::BadRequest(_))
    ));
    let cfg = TaggingServiceRepository::list_by_owner(&db, k.user)
        .await
        .unwrap()[0]
        .grouping_config()
        .unwrap();
    assert_eq!(
        cfg.unmatched.as_deref(),
        Some("Unknown"),
        "a people primary's default bucket"
    );
    let bad = |e: Result<Uuid, AppError>| matches!(e, Err(AppError::BadRequest(_)));
    assert!(bad(tree(
        &db,
        k.user,
        k.model,
        "Fam",
        json!({"select": {"categories": ["Family"]}})
    )
    .await));
    assert!(bad(tree(
        &db,
        k.user,
        k.model,
        "Sub",
        json!({"select": {"subtree": Uuid::new_v4()}})
    )
    .await));
    let edit = board::ModelEdit {
        settings: Some(json!({"categories": ["Family"], "nope": 1})),
        ..Default::default()
    };
    assert!(
        board::update_model(&db, k.user, k.model, edit)
            .await
            .is_err()
    );
    let edit = board::ModelEdit {
        settings: Some(json!({"categories": ["Family"]})),
        ..Default::default()
    };
    board::update_model(&db, k.user, k.model, edit)
        .await
        .unwrap();
    tree(
        &db,
        k.user,
        k.model,
        "Fam",
        json!({"select": {"categories": ["Family"]}, "faces_per_picture": {"min": 1, "max": 1}}),
    )
    .await
    .unwrap();

    let (concepts, _) =
        common::seed_concepts_tree(&db, k.user, "Kinds", &["Screenshot"], None).await;
    assert!(bad(tree(
        &db,
        k.user,
        concepts,
        "Kinds2",
        json!({"by_category": true})
    )
    .await));
}

// ── P: adding and removing tags ──────────────────────────────────────────────────

/// P1: a known person plausible on the pool face takes it; the automatic one stays.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p1_known_person_on_a_pool_face(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    let (p, _) = pic(
        &db,
        &k,
        "a",
        &[near(ALICE, STRONG, 100), near(BOB, MID, 101)],
    )
    .await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, p).await, [r("People.Alice", "grouping")]);
    manual(&db, k.user, p, "People.Bob").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, p).await,
        [
            r("People.Alice", "grouping"),
            r("People.Bob", "grouping"),
            r("People.Bob", "manual")
        ]
    );
}

/// P2: on a one-face picture a manually tagged person takes the face: known and plausible, or new
/// (forced).
#[sqlx::test(migrator = "MIGRATOR")]
async fn p2_capacity_forces_the_manual_person(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    let rest = (1.0 - 0.81 - MID * MID).sqrt();
    let (known, _) = pic(
        &db,
        &k,
        "a",
        &[common::face_vector(&[
            (ALICE, 0.9),
            (BOB, MID),
            (100, rest),
        ])],
    )
    .await;
    let (new, _) = pic(&db, &k, "b", &[near(ALICE, STRONG, 101)]).await;
    common::run_pipeline(&db, k.user).await;
    manual(&db, k.user, known, "People.Bob").await;
    manual(&db, k.user, new, "People.Dan").await;
    settle(&db, &k).await;
    assert_eq!(
        rows(&db, known).await,
        [r("People.Bob", "grouping"), r("People.Bob", "manual")]
    );
    assert_eq!(
        rows(&db, new).await,
        [r("People.Dan", "grouping"), r("People.Dan", "manual")]
    );
}

/// P3: a pinned face is not free; the new manual person is face unknown.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p3_pinned_face_is_not_free(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    let (p, f) = pic(&db, &k, "a", &[near(BOB, MID, 100)]).await;
    GroupingRepository::set_pin(&db, k.model, f[0], Pin::Person(alice))
        .await
        .unwrap();
    manual(&db, k.user, p, "People.Bob").await;
    common::run_pipeline(&db, k.user).await;
    // Face-unknown members are tags too (§9.2): Bob is M+S, on no face.
    assert_eq!(
        rows(&db, p).await,
        [
            r("People.Alice", "grouping"),
            r("People.Bob", "grouping"),
            r("People.Bob", "manual")
        ]
    );
    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert_eq!(view.face_unknown.len(), 1);
}

/// P4: two manual people on one face both keep their tags; the better match is placed.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p4_two_manual_people_one_face(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    let (p, _) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    manual(&db, k.user, p, "People.Alice").await;
    manual(&db, k.user, p, "People.Bob").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, p).await,
        [
            r("People.Alice", "grouping"),
            r("People.Alice", "manual"),
            r("People.Bob", "grouping"),
            r("People.Bob", "manual")
        ]
    );
    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert_eq!(
        view.faces[0].person.as_ref().unwrap().slug,
        "Alice",
        "the better match"
    );
}

/// P5 / P6: a known person displaces the weakest automatic pick; a new one is face unknown.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p5_p6_known_displaces_new_waits(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    person(&db, &k, "Carol", Some(CAROL)).await;
    let (a, b) = (SIM_AUTO + 0.15, MID);
    let faces = |n: usize| {
        vec![
            common::face_vector(&[(ALICE, a), (BOB, b), (n, (1.0 - a * a - b * b).sqrt())]),
            common::face_vector(&[
                (CAROL, a + 0.15),
                (BOB, b),
                (n + 1, (1.0 - (a + 0.15).powi(2) - b * b).sqrt()),
            ]),
        ]
    };
    let (p5, _) = pic(&db, &k, "a", &faces(100)).await;
    let (p6, _) = pic(&db, &k, "b", &faces(110)).await;
    common::run_pipeline(&db, k.user).await;
    let both = [r("People.Alice", "grouping"), r("People.Carol", "grouping")];
    assert_eq!(rows(&db, p5).await, both);
    manual(&db, k.user, p5, "People.Bob").await;
    manual(&db, k.user, p6, "People.Dan").await;
    settle(&db, &k).await;
    assert_eq!(
        rows(&db, p5).await,
        [
            r("People.Bob", "grouping"),
            r("People.Bob", "manual"),
            r("People.Carol", "grouping")
        ]
    );
    assert_eq!(
        rows(&db, p6).await,
        [
            r("People.Alice", "grouping"),
            r("People.Carol", "grouping"),
            r("People.Dan", "grouping"),
            r("People.Dan", "manual")
        ]
    );
    let view = faces::picture_faces(&db, &text(), k.user, p6)
        .await
        .unwrap();
    assert_eq!(view.face_unknown[0].slug, "Dan");
}

/// P7 / P8: `Unknown` until a manual person; forced on one pool face, face unknown on two.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p7_p8_unknown_bucket(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Bob", None).await;
    let (one, _) = pic(&db, &k, "a", &[near(50, 1.0, 100)]).await;
    let (two, _) = pic(&db, &k, "b", &[near(51, 1.0, 101), near(52, 1.0, 102)]).await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, one).await, [r("People.Unknown", "grouping")]);
    assert_eq!(rows(&db, two).await, [r("People.Unknown", "grouping")]);
    manual(&db, k.user, one, "People.Bob").await;
    manual(&db, k.user, two, "People.Dan").await;
    settle(&db, &k).await;
    assert_eq!(
        rows(&db, one).await,
        [r("People.Bob", "grouping"), r("People.Bob", "manual")]
    );
    assert_eq!(
        rows(&db, two).await,
        [r("People.Dan", "grouping"), r("People.Dan", "manual")],
        "Unknown gone, Dan face unknown"
    );
    let view = faces::picture_faces(&db, &text(), k.user, one)
        .await
        .unwrap();
    assert_eq!(
        view.faces[0].person.as_ref().unwrap().slug,
        "Bob",
        "placed: forced"
    );
}

/// P9 / P10: confirming anchors the face; a subtag asserts its person and is kept.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p9_p10_confirm_and_subtag(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let (p, f) = pic(
        &db,
        &k,
        "a",
        &[near(ALICE, 0.6_f32.max(SIM_AUTO + 0.01), 100)],
    )
    .await;
    let (q, _) = pic(&db, &k, "b", &[near(ALICE, STRONG, 101)]).await;
    settle(&db, &k).await;
    manual(&db, k.user, p, "People.Alice").await;
    manual(&db, k.user, q, "People.Alice.Childhood").await;
    settle(&db, &k).await;
    assert_eq!(
        rows(&db, p).await,
        [r("People.Alice", "grouping"), r("People.Alice", "manual")]
    );
    assert_eq!(
        rows(&db, q).await,
        [
            r("People.Alice", "grouping"),
            r("People.Alice.Childhood", "manual")
        ]
    );
    let anchored: bool = sqlx::query_scalar(
        "SELECT anchored FROM derived_members WHERE model_id = $1 AND picture_id = $2 AND group_id = $3",
    )
    .bind(k.model)
    .bind(p)
    .bind(alice)
    .fetch_one(&db)
    .await
    .unwrap();
    assert!(anchored, "a clearly-best manual placement anchors f1");
    let protos: Vec<Uuid> =
        PersonData::from_group(&GroupingRepository::list_groups(&db, k.model).await.unwrap()[0])
            .prototypes
            .iter()
            .map(|x| x.face)
            .collect();
    assert!(protos.contains(&f[0]), "prototypes are anchored faces");
}

/// P11 / P12: removing a person is a rejection; the orphaned face is reassigned, or held.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p11_p12_removal_reassigns_or_holds(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    let second = (SIM_AUTO + 0.1).min(0.75);
    let face = |n| {
        common::face_vector(&[
            (ALICE, 0.8),
            (BOB, second),
            (n, (1.0f32 - 0.64 - second * second).max(0.0).sqrt()),
        ])
    };
    let (auto, _) = pic(&db, &k, "a", &[face(100)]).await;
    let (confirmed, _) = pic(&db, &k, "b", &[face(101)]).await;
    manual(&db, k.user, confirmed, "People.Alice").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, auto).await, [r("People.Alice", "grouping")]);
    remove(&db, k.user, auto, "People.Alice").await;
    remove(&db, k.user, confirmed, "People.Alice").await;
    for p in [auto, confirmed] {
        assert_eq!(rejected(&db, k.model, p).await, [alice]);
    }
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, auto).await,
        [r("People.Bob", "grouping")],
        "P11 reassign"
    );
    assert_eq!(
        rows(&db, confirmed).await,
        [r("People.Bob", "grouping")],
        "P12"
    );

    let k = setup(&db, json!({})).await;
    let edit = board::ModelEdit {
        settings: Some(json!({"after_removal": "hold"})),
        ..Default::default()
    };
    board::update_model(&db, k.user, k.model, edit)
        .await
        .unwrap();
    person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    let (p, _) = pic(&db, &k, "c", &[face(102)]).await;
    settle(&db, &k).await;
    remove(&db, k.user, p, "People.Alice").await;
    settle(&db, &k).await;
    assert_eq!(
        rows(&db, p).await,
        [r("People.Unknown", "grouping")],
        "P11 hold"
    );
}

/// P14: a locked rule row asserting the person stays when its grouping row is removed.
#[sqlx::test(migrator = "MIGRATOR")]
async fn p14_locked_row_stays(db: PgPool) {
    // The rule runs first, so the tree sees its row under the root (no `Unknown`).
    let user = common::seed_user_bare(&db).await;
    let raw = json!({"rules": [{"predicate": {"field": "is_owned", "eq": true}, "assign_tag": "People.Alice"}]});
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
    let model = board::people_model(&db, user).await.unwrap().id;
    tree(&db, user, model, "People", json!({})).await.unwrap();
    let k = People { user, model };
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let (p, _) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, p).await,
        [r("People.Alice", "grouping"), r("People.Alice", "rule")]
    );
    remove(&db, k.user, p, "People.Alice").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rejected(&db, k.model, p).await, [alice]);
    assert_eq!(rows(&db, p).await, [r("People.Alice", "rule")]);
}

// ── F: the face API ─────────────────────────────────────────────────────────────

/// F1: relabelling a face; the previous manual person is re-placed on the face left when it is the
/// only free one (capacity, even over Carol), else face unknown.
#[sqlx::test(migrator = "MIGRATOR")]
async fn f1_relabel_a_face(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    let bob = person(&db, &k, "Bob", Some(BOB)).await;
    let carol = person(&db, &k, "Carol", Some(CAROL)).await;
    let two = [near(ALICE, STRONG, 100), near(CAROL, STRONG, 101)];
    let (p, f) = pic(&db, &k, "a", &two).await;
    let three = [
        near(ALICE, STRONG, 102),
        near(CAROL, STRONG, 103),
        near(90, 1.0, 104),
    ];
    let (q, g) = pic(&db, &k, "b", &three).await;
    for x in [p, q] {
        manual(&db, k.user, x, "People.Alice").await;
    }
    common::run_pipeline(&db, k.user).await;
    edit(&db, &k, p, f[0], Some(PersonChoice::Id(bob))).await;
    edit(&db, &k, q, g[0], Some(PersonChoice::Id(bob))).await;
    common::run_pipeline(&db, k.user).await;
    let alice_bob = [
        r("People.Alice", "grouping"),
        r("People.Alice", "manual"),
        r("People.Bob", "grouping"),
        r("People.Bob", "manual"),
    ];
    assert_eq!(rows(&db, p).await, alice_bob, "Carol gone");
    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert_eq!(view.faces[0].person.as_ref().unwrap().person_id, bob);
    assert_eq!(
        view.faces[1].person.as_ref().unwrap().slug,
        "Alice",
        "forced"
    );
    let mut with_carol = alice_bob.to_vec();
    with_carol.push(r("People.Carol", "grouping"));
    assert_eq!(rows(&db, q).await, with_carol);
    let view = faces::picture_faces(&db, &text(), k.user, q).await.unwrap();
    assert_eq!(view.faces[1].person.as_ref().unwrap().person_id, carol);
    assert_eq!(view.face_unknown.len(), 1, "Alice, two free faces");
}

/// F2: on a one-face picture the previous manual person's tag goes, as a rejection.
#[sqlx::test(migrator = "MIGRATOR")]
async fn f2_one_face_relabel_rejects(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let (p, f) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    manual(&db, k.user, p, "People.Alice").await;
    common::run_pipeline(&db, k.user).await;
    edit(
        &db,
        &k,
        p,
        f[0],
        Some(PersonChoice::New { new: "Bob".into() }),
    )
    .await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, p).await,
        [r("People.Bob", "grouping"), r("People.Bob", "manual")]
    );
    assert_eq!(rejected(&db, k.model, p).await, [alice]);
}

/// F3: *not a person* removes the face from capacity and `Unknown`; unpin restores it.
#[sqlx::test(migrator = "MIGRATOR")]
async fn f3_not_a_person(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    let (p, f) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    let (poster, g) = pic(&db, &k, "b", &[near(60, 1.0, 101)]).await;
    manual(&db, k.user, p, "People.Alice").await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, poster).await, [r("People.Unknown", "grouping")]);
    edit(
        &db,
        &k,
        p,
        f[0],
        Some(PersonChoice::Keyword("not_a_person".into())),
    )
    .await;
    edit(
        &db,
        &k,
        poster,
        g[0],
        Some(PersonChoice::Keyword("not_a_person".into())),
    )
    .await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, p).await,
        [r("People.Alice", "grouping"), r("People.Alice", "manual")],
        "face unknown"
    );
    assert!(rows(&db, poster).await.is_empty(), "no face, no Unknown");
    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert!(view.faces[0].not_a_person && view.faces[0].person.is_none());
    edit(&db, &k, poster, g[0], None).await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, poster).await, [r("People.Unknown", "grouping")]);
}

/// Suggestions (§10.5): the nearest other people of every detected face, placed or not, without
/// the hidden, the rejected and those too far.
#[sqlx::test(migrator = "MIGRATOR")]
async fn faces_carry_suggestions(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let bob = person_data(&db, &k, "Person_1", Some(BOB), true).await;
    let carol = person(&db, &k, "Carol", Some(CAROL)).await;
    let mixed = common::face_vector(&[(ALICE, 0.6), (BOB, 0.35), (CAROL, 0.3), (100, 0.65)]);
    let (p, f) = pic(&db, &k, "a", &[mixed, near(60, 1.0, 101)]).await;
    let suggested = |v: &faces::PictureFaces, i: usize| -> Vec<(Uuid, bool)> {
        let s = &v.faces[i].suggestions;
        s.iter().map(|s| (s.person_id, s.likely)).collect()
    };

    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert_eq!(view.faces[0].person.as_ref().unwrap().person_id, alice);
    assert_eq!(suggested(&view, 0), [(bob, true), (carol, true)], "not Alice");
    assert!(suggested(&view, 1).is_empty(), "a stranger");
    let sent = serde_json::to_value(&view).unwrap();
    assert_eq!(sent["faces"][1]["suggestions"], json!([]));
    assert_eq!(sent["faces"][0]["suggestions"][0]["person_id"], json!(bob));

    // A correction returns the same payload: Alice is now the alternative.
    let edit_to = |choice| FaceEdit { person: choice };
    let (_, view) = faces::edit_face(
        &db,
        &text(),
        k.user,
        p,
        f[0],
        edit_to(Some(PersonChoice::Id(bob))),
    )
    .await
    .unwrap();
    assert_eq!(suggested(&view, 0), [(alice, true), (carol, true)]);

    sqlx::query("UPDATE model_groups SET hidden = true WHERE id = $1")
        .bind(carol)
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("INSERT INTO rejections (model_id, picture_id, group_id) VALUES ($1, $2, $3)")
        .bind(k.model)
        .bind(p)
        .bind(alice)
        .execute(&db)
        .await
        .unwrap();
    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert!(suggested(&view, 0).is_empty(), "hidden and rejected");

    let flag = Some(PersonChoice::Keyword("not_a_person".into()));
    let (_, view) = faces::edit_face(&db, &text(), k.user, p, f[0], edit_to(flag))
        .await
        .unwrap();
    assert!(view.faces[0].not_a_person && suggested(&view, 0).is_empty());
}

async fn display_name(db: &PgPool, user: Uuid, path: &str) -> Option<String> {
    use archypix_back::repository::tag_metadata::TagMetadataRepository;
    TagMetadataRepository::find_many(db, user, &[path.to_string()])
        .await
        .unwrap()
        .pop()
        .and_then(|m| m.display_name)
}

/// A typed name gets a slugified, de-duplicated label and stays the display name; a board rename
/// by name moves it with the tag rename.
#[sqlx::test(migrator = "MIGRATOR")]
async fn names_get_a_label_and_a_display_name(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let (p, f) = pic(&db, &k, "a", &[near(60, 1.0, 100), near(70, 1.0, 101)]).await;
    let new = |n: &str| Some(PersonChoice::New { new: n.into() });
    edit(&db, &k, p, f[0], new("Élodie Dupont")).await;
    edit(&db, &k, p, f[1], new("Élodie Dupont")).await;
    let first = group(&db, k.model, "Elodie_Dupont").await.unwrap();
    assert!(
        group(&db, k.model, "Elodie_Dupont_2").await.is_some(),
        "two people, one name"
    );
    for path in ["People.Elodie_Dupont", "People.Elodie_Dupont_2"] {
        assert_eq!(
            display_name(&db, k.user, path).await.as_deref(),
            Some("Élodie Dupont")
        );
    }

    let edit = board::GroupEdit {
        name: Some("Zoé".into()),
        ..Default::default()
    };
    let out = board::update_group(&db, k.user, k.model, first, edit)
        .await
        .unwrap();
    let rn = out.rename.expect("a tag rename under the primary");
    assert_eq!(rn.new_tag, "People.Zoe");
    rename(&db, k.user, &rn.old_tag, &rn.new_tag).await.unwrap();
    assert_eq!(
        display_name(&db, k.user, "People.Zoe").await.as_deref(),
        Some("Zoé")
    );
    assert_eq!(group(&db, k.model, "Zoe").await, Some(first));
}

/// A primary tree shows every group: its filtering options are cleared on save.
#[sqlx::test(migrator = "MIGRATOR")]
async fn primary_tree_takes_no_filters(db: PgPool) {
    let k = setup(
        &db,
        json!({"unnamed": false, "min_group_size": 3, "faces_per_picture": {"max": 2}}),
    )
    .await;
    let cfg = TaggingServiceRepository::list_by_owner(&db, k.user)
        .await
        .unwrap()[0]
        .grouping_config()
        .unwrap();
    assert!(cfg.is_primary());
    assert!(cfg.unnamed && cfg.min_group_size == 1 && cfg.faces_per_picture.is_none());
}

/// A drawn face places its person on the picture without a detected face, never feeds the model,
/// and goes with its person.
#[sqlx::test(migrator = "MIGRATOR")]
async fn drawn_faces_place_their_person(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let (p, _) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    let face = faces::NewFace {
        bbox: [0.1, 0.1, 0.2, 0.2],
        person: PersonChoice::New { new: "Bob".into() },
    };
    let (_, view) = faces::draw_face(&db, &text(), k.user, p, face)
        .await
        .unwrap();
    let bob = group(&db, k.model, "Bob").await.unwrap();
    let drawn = view.faces.iter().find(|x| x.drawn).expect("the drawn face");
    assert_eq!(drawn.person.as_ref().unwrap().person_id, bob);
    assert!(view.face_unknown.is_empty(), "Bob is on his drawn face");
    settle(&db, &k).await;
    let mut want = vec![
        r("People.Alice", "grouping"),
        r("People.Bob", "grouping"),
        r("People.Bob", "manual"),
    ];
    want.sort();
    assert_eq!(rows(&db, p).await, want, "Alice keeps her face");
    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert_eq!(view.faces[0].person.as_ref().unwrap().person_id, alice);
    let anchored = GroupingRepository::anchored_faces(&db, k.model, &[bob])
        .await
        .unwrap();
    assert!(
        anchored.get(&bob).is_none_or(|v| v.is_empty()),
        "no prototype material"
    );

    // Removing it leaves the manual tag: by capacity (P2) Bob now takes the one detected face.
    let id = view.faces.iter().find(|x| x.drawn).unwrap().id;
    edit(&db, &k, p, id, None).await;
    let view = faces::picture_faces(&db, &text(), k.user, p).await.unwrap();
    assert!(view.faces.iter().all(|x| !x.drawn));
    assert_eq!(view.faces[0].person.as_ref().unwrap().person_id, bob);

    // Merged into a person pinned on the picture, a drawn face goes rather than doubling them.
    let (q, g) = pic(&db, &k, "b", &[near(ALICE, STRONG, 101)]).await;
    edit(&db, &k, q, g[0], Some(PersonChoice::Id(alice))).await;
    let face = faces::NewFace {
        bbox: [0.5, 0.5, 0.2, 0.2],
        person: PersonChoice::New {
            new: "Carol".into(),
        },
    };
    faces::draw_face(&db, &text(), k.user, q, face)
        .await
        .unwrap();
    let carol = group(&db, k.model, "Carol").await.unwrap();
    let out = board::merge_group(&db, k.user, k.model, carol, alice)
        .await
        .unwrap();
    let rn = out.rename.unwrap();
    rename(&db, k.user, &rn.old_tag, &rn.new_tag).await.unwrap();
    let view = faces::picture_faces(&db, &text(), k.user, q).await.unwrap();
    assert!(view.faces.iter().all(|x| !x.drawn));
}

/// A rename moves the path, as a category change does: not both in one edit.
#[sqlx::test(migrator = "MIGRATOR")]
async fn rename_and_category_are_separate_edits(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p = person(&db, &k, "Alice", None).await;
    let edit = board::GroupEdit {
        name: Some("Zoé".into()),
        category: Some(None),
        ..Default::default()
    };
    let res = board::update_group(&db, k.user, k.model, p, edit).await;
    assert!(matches!(res, Err(AppError::BadRequest(_))));
    let edit = board::GroupEdit {
        name: Some(" ".into()),
        ..Default::default()
    };
    let res = board::update_group(&db, k.user, k.model, p, edit).await;
    assert!(matches!(res, Err(AppError::BadRequest(_))), "an empty name");
}

/// *Not a person* for every face nobody is on or pinned to, in one go.
#[sqlx::test(migrator = "MIGRATOR")]
async fn rest_of_the_faces_are_not_people(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let crowd = [near(60, 1.0, 100), near(70, 1.0, 101), near(80, 1.0, 102)];
    let (p, f) = pic(&db, &k, "a", &crowd).await;
    edit(&db, &k, p, f[0], Some(PersonChoice::Id(alice))).await;
    let (_, view) = faces::flag_unknown(&db, &text(), k.user, p).await.unwrap();
    let flagged: Vec<bool> = view.faces.iter().map(|x| x.not_a_person).collect();
    assert_eq!(flagged, [false, true, true]);
}

// ── G: rename and merge ─────────────────────────────────────────────────────────

async fn rename(db: &PgPool, user: Uuid, old: &str, new: &str) -> Result<(), AppError> {
    use archypix_back::domain::tag::TagPath;
    let (old, new) = (TagPath::from_ltree(old), TagPath::from_ltree(new));
    grouping::corrections::validate_rename(db, user, &old, &new).await?;
    let cache = common::InMemoryCache::new();
    tags::cascade_rename(db, &cache as &dyn Cache, user, &old, &new).await?;
    Ok(())
}

/// G1 / G2: renaming `Person_12` to a free label renames it (now named); to a taken one merges.
#[sqlx::test(migrator = "MIGRATOR")]
async fn g1_g2_rename_and_merge(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let p12 = person_data(&db, &k, "Person_12", Some(ALICE), true).await;
    let p13 = person_data(&db, &k, "Person_13", Some(BOB), true).await;
    let (p, f) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    let (q, g) = pic(&db, &k, "b", &[near(BOB, STRONG, 101)]).await;
    settle(&db, &k).await;
    assert_eq!(rows(&db, p).await, [r("People.Person_12", "grouping")]);
    rename(&db, k.user, "People.Person_12", "People.Alice")
        .await
        .unwrap();
    let rows_ = GroupingRepository::list_groups(&db, k.model).await.unwrap();
    let alice = rows_.iter().find(|x| x.id == p12).unwrap();
    assert_eq!(alice.slug, "Alice");
    assert!(!PersonData::from_group(alice).unnamed, "named now");
    GroupingRepository::set_pin(&db, k.model, g[0], Pin::Person(p13))
        .await
        .unwrap();
    rename(&db, k.user, "People.Person_13", "People.Alice")
        .await
        .unwrap();
    assert!(
        group(&db, k.model, "Person_13").await.is_none(),
        "merged away"
    );
    let pins = GroupingRepository::pins(&db, k.model).await.unwrap();
    assert_eq!(
        pins.get(&g[0]),
        Some(&Pin::Person(p12)),
        "pins move to the target"
    );
    PipelineRepository::invalidate(&db, &[p, q]).await.unwrap();
    settle(&db, &k).await;
    assert_eq!(rows(&db, q).await, [r("People.Alice", "grouping")]);
    let _ = f;
}

/// Categories nest under `by_category`; the level is not renamable, moving a person across levels
/// changes its category.
#[sqlx::test(migrator = "MIGRATOR")]
async fn categories_and_derived_levels(db: PgPool) {
    let user = common::seed_user_bare(&db).await;
    let model = board::people_model(&db, user).await.unwrap().id;
    let edit = board::ModelEdit {
        settings: Some(json!({"categories": ["Family"]})),
        ..Default::default()
    };
    board::update_model(&db, user, model, edit).await.unwrap();
    tree(&db, user, model, "People", json!({"by_category": true}))
        .await
        .unwrap();
    let k = People { user, model };
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    board::update_group(
        &db,
        user,
        model,
        alice,
        board::GroupEdit {
            category: Some(Some("Family".into())),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (p, _) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    let (q, _) = pic(&db, &k, "b", &[near(70, 1.0, 101)]).await;
    manual(&db, user, q, "People.Family.Dan").await;
    settle(&db, &k).await;
    assert_eq!(rows(&db, p).await, [r("People.Family.Alice", "grouping")]);
    assert_eq!(
        rows(&db, q).await,
        [
            r("People.Family.Dan", "grouping"),
            r("People.Family.Dan", "manual")
        ],
        "a seed takes its level's category"
    );
    assert!(
        matches!(
            rename(&db, user, "People.Family", "People.Kin").await,
            Err(AppError::Conflict(_))
        ),
        "G3: a derived level"
    );
    rename(&db, user, "People.Family.Alice", "People.Others.Alice")
        .await
        .unwrap();
    PipelineRepository::invalidate(&db, &[p]).await.unwrap();
    common::run_pipeline(&db, user).await;
    assert_eq!(rows(&db, p).await, [r("People.Others.Alice", "grouping")]);
}

// ── D: bootstrap, auto-merge, discovery ──────────────────────────────────────────

/// D1: Bob tagged on three group photos, face unknown: bootstrap finds his face.
#[sqlx::test(migrator = "MIGRATOR")]
async fn d1_bootstrap_from_group_photos(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let mut pics = Vec::new();
    for i in 0..3 {
        let faces = [
            near(BOB, 0.97, 100 + i),
            near(200 + 2 * i, 1.0, 300),
            near(201 + 2 * i, 1.0, 301),
        ];
        let (p, _) = pic(&db, &k, &format!("g{i}"), &faces).await;
        manual(&db, k.user, p, "People.Bob").await;
        pics.push(p);
    }
    settle(&db, &k).await;
    for p in &pics {
        assert!(
            rows(&db, *p).await.contains(&r("People.Bob", "grouping")),
            "M+S"
        );
    }
}

/// D2: an unnamed person within `SIM_MERGE` of a named one is merged into it.
#[sqlx::test(migrator = "MIGRATOR")]
async fn d2_auto_merge(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let p7 = person_data(&db, &k, "Person_7", Some(ALICE), true).await;
    refresh(&db, k.model).await;
    let merged: Option<Uuid> =
        sqlx::query_scalar("SELECT merged_into FROM model_groups WHERE id = $1")
            .bind(p7)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(merged, Some(alice));
}

/// D2 direction: an unnamed person the user tagged is never merged away, only suggested.
#[sqlx::test(migrator = "MIGRATOR")]
async fn d2_tagged_unnamed_is_only_suggested(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let p8 = person_data(&db, &k, "Person_8", Some(ALICE), true).await;
    let (p, _) = pic(&db, &k, "t8", &[]).await;
    manual(&db, k.user, p, "People.Person_8").await;
    settle(&db, &k).await;
    let merged: Option<Uuid> =
        sqlx::query_scalar("SELECT merged_into FROM model_groups WHERE id = $1")
            .bind(p8)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(merged, None);
    let s = board::suggestions(&db, k.user, k.model).await.unwrap();
    let mut pair = [alice, p8];
    pair.sort();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].key, format!("merge:{}:{}", pair[0], pair[1]));
}

/// Close named people and conflicting hints are suggestions (§7.1, §14); a dismissal survives
/// the routine, and a suggestion on a merged-away person is gone.
#[sqlx::test(migrator = "MIGRATOR")]
async fn suggestions_and_dismissals(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let alicia = person(&db, &k, "Alicia", Some(ALICE)).await;
    person(&db, &k, "Bob", Some(BOB)).await;
    let p2 = person_data(&db, &k, "Person_2", Some(40), true).await;
    for (j, name) in ["Eve", "Eva"].iter().enumerate() {
        let (p, faces) = pic(&db, &k, &format!("s{j}"), &[near(40, 0.97, 200 + j)]).await;
        sqlx::query("INSERT INTO ml_face_hints (picture_id, face_id, name) VALUES ($1, $2, $3)")
            .bind(p)
            .bind(faces[0])
            .bind(name)
            .execute(&db)
            .await
            .unwrap();
    }
    settle(&db, &k).await;
    let (user, model) = (k.user, k.model);
    let list = move |db: PgPool| async move {
        let s = board::suggestions(&db, user, model).await.unwrap();
        s.into_iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect::<Vec<Value>>()
    };
    let s = list(db.clone()).await;
    assert_eq!(s.len(), 2, "{s:?}");
    let merge = s.iter().find(|v| v["kind"] == "merge").unwrap();
    let mut pair = [alice.to_string(), alicia.to_string()];
    pair.sort();
    assert_eq!(
        [&merge["a"], &merge["b"]],
        [&json!(pair[0]), &json!(pair[1])]
    );
    let conflict = s.iter().find(|v| v["kind"] == "hint_conflict").unwrap();
    assert_eq!(conflict["group"], json!(p2));
    assert_eq!(conflict["hints"].as_array().unwrap().len(), 2);

    let key = conflict["key"].as_str().unwrap().to_string();
    board::dismiss_suggestion(&db, k.user, k.model, &key)
        .await
        .unwrap();
    assert!(matches!(
        board::dismiss_suggestion(&db, k.user, k.model, "merge:nope").await,
        Err(AppError::NotFound)
    ));
    refresh(&db, k.model).await;
    let s = list(db.clone()).await;
    assert_eq!(s.len(), 1, "the dismissal outlives a refresh");
    assert_eq!(s[0]["kind"], "merge");

    sqlx::query("UPDATE model_groups SET merged_into = $1 WHERE id = $2")
        .bind(alice)
        .bind(alicia)
        .execute(&db)
        .await
        .unwrap();
    assert!(list(db.clone()).await.is_empty(), "accepted merge");
}

/// Owner hints (§14) name an unnamed person only when ≥ 2 of its faces agree; a conflict, a lone
/// hint or a chosen name blocks it; a non-ASCII name is slugified and kept as the display name.
#[sqlx::test(migrator = "MIGRATOR")]
async fn hints_name_only_on_agreement(db: PgPool) {
    use archypix_back::repository::tag_metadata::TagMetadataRepository;
    let k = setup(&db, json!({})).await;
    type Hint = (Option<&'static str>, Option<&'static str>);
    let cases: [(&str, bool, &[Hint]); 5] = [
        (
            "Person_1",
            true,
            &[(Some("@dan:x.test"), None), (Some("@dan:x.test"), None)],
        ),
        (
            "Person_2",
            true,
            &[(None, Some("Eve")), (None, Some("Eva"))],
        ),
        ("Person_3", true, &[(None, Some("Zoe"))]),
        (
            "Person_4",
            true,
            &[(None, Some("Élodie")), (None, Some("Élodie"))],
        ),
        (
            "Bobby",
            false,
            &[(None, Some("Robert")), (None, Some("Robert"))],
        ),
    ];
    let mut ids = Vec::new();
    for (i, (slug, unnamed, hints)) in cases.iter().enumerate() {
        let axis = 30 + 10 * i;
        ids.push(person_data(&db, &k, slug, Some(axis), *unnamed).await);
        for (j, (identity, name)) in hints.iter().enumerate() {
            let face = near(axis, 0.97, 200 + 10 * i + j);
            let (p, faces) = pic(&db, &k, &format!("h{i}_{j}"), &[face]).await;
            sqlx::query(
                "INSERT INTO ml_face_hints (picture_id, face_id, identity, name)
                 VALUES ($1, $2, $3, $4)",
            )
            .bind(p)
            .bind(faces[0])
            .bind(identity)
            .bind(name)
            .execute(&db)
            .await
            .unwrap();
        }
    }
    settle(&db, &k).await;
    let groups = GroupingRepository::list_groups(&db, k.model).await.unwrap();
    let get = |id: Uuid| groups.iter().find(|g| g.id == id).unwrap();
    let dan = get(ids[0]);
    assert_eq!(dan.slug, "dan");
    assert_eq!(
        PersonData::from_group(dan).identity.as_deref(),
        Some("@dan:x.test")
    );
    for (i, slug) in [(1, "Person_2"), (2, "Person_3")] {
        assert_eq!(get(ids[i]).slug, slug);
        assert!(PersonData::from_group(get(ids[i])).unnamed, "{slug}");
    }
    let elodie = get(ids[3]);
    assert_eq!(elodie.slug, "Elodie", "the label is slugified");
    let data = PersonData::from_group(elodie);
    assert!(!data.unnamed);
    assert_eq!(data.identity, None, "a name hint never links an identity");
    let meta = TagMetadataRepository::find_many(&db, k.user, &["People.Elodie".to_string()])
        .await
        .unwrap();
    assert_eq!(meta[0].display_name.as_deref(), Some("Élodie"));
    assert_eq!(
        get(ids[4]).slug,
        "Bobby",
        "a chosen name is never overridden"
    );
}

/// Discovery: three similar pool faces become `Person_1`; covers focus on the main prototype.
#[sqlx::test(migrator = "MIGRATOR")]
async fn discovery_names_a_new_person(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let mut pics = Vec::new();
    for i in 0..3 {
        pics.push(
            pic(&db, &k, &format!("d{i}"), &[near(30, 0.97, 100 + i)])
                .await
                .0,
        );
    }
    common::run_pipeline(&db, k.user).await;
    assert_eq!(rows(&db, pics[0]).await, [r("People.Unknown", "grouping")]);
    settle(&db, &k).await;
    let p1 = GroupingRepository::list_groups(&db, k.model).await.unwrap();
    let p1 = p1
        .iter()
        .find(|g| g.slug == "Person_1")
        .expect("discovered");
    assert!(PersonData::from_group(p1).unnamed);
    assert!(pics.contains(&p1.cover_picture_id.unwrap()));
    assert_eq!(
        p1.cover_focus.as_ref().map(Vec::len),
        Some(4),
        "focused on the face"
    );
    for p in &pics {
        assert_eq!(rows(&db, *p).await, [r("People.Person_1", "grouping")]);
    }
}

// ── Re-analysis, rules, faces switch ──────────────────────────────────────────────

/// A re-analysis moves pins to the new face by IoU; the GC spares the old analysis until then.
#[sqlx::test(migrator = "MIGRATOR")]
async fn pins_follow_a_reanalysis(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let (p, f) = pic(&db, &k, "rm", &[near(BOB, STRONG, 100)]).await;
    GroupingRepository::set_pin(&db, k.model, f[0], Pin::Person(alice))
        .await
        .unwrap();
    GroupingRepository::set_flags(&db, k.user, &[f[0]], true)
        .await
        .unwrap();
    sqlx::query("UPDATE pictures SET orientation = 6 WHERE id = $1")
        .bind(p)
        .execute(&db)
        .await
        .unwrap();
    MlRepository::reset_stale(&db, 100).await.unwrap();
    let old = |db: PgPool| async move {
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM ml_analyses WHERE ml_key = 'rm:1'")
            .fetch_one(&db)
            .await
            .unwrap()
    };
    archypix_back::services::ml::collect_garbage(&db, 100, 30)
        .await
        .unwrap();
    assert_eq!(old(db.clone()).await, 1, "spared for the remap");
    common::record_analysis_for(
        &db,
        p,
        "rm:6",
        common::text_vector("face"),
        &[near(BOB, STRONG, 100)],
    )
    .await;
    let new = MlRepository::faces(&db, &[p], archypix_ml::MODEL_SET)
        .await
        .unwrap()[&p][0]
        .id;
    assert_ne!(new, f[0]);
    assert_eq!(
        GroupingRepository::pins(&db, k.model)
            .await
            .unwrap()
            .get(&new),
        Some(&Pin::Person(alice))
    );
    assert!(
        GroupingRepository::flags(&db, k.user)
            .await
            .unwrap()
            .contains(&new)
    );
    archypix_back::services::ml::collect_garbage(&db, 100, 30)
        .await
        .unwrap();
    assert_eq!(old(db.clone()).await, 0);
}

/// `person`, `people_count`, `face_count` and `unknown_face_count` rule leaves.
#[sqlx::test(migrator = "MIGRATOR")]
async fn people_rule_leaves(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let raw = json!({"rules": [
        {"predicate": {"person": alice.to_string()}, "assign_tag": "Auto.Alice"},
        {"predicate": {"people_count": {"min": 1}}, "assign_tag": "Auto.Someone"},
        {"predicate": {"field": "face_count", "min": 2}, "assign_tag": "Auto.Group"},
        {"predicate": {"field": "unknown_face_count", "min": 1}, "assign_tag": "Auto.Stranger"}
    ]});
    let cfg = ServiceConfig::parse(ServiceType::Rule, &raw).unwrap();
    assert!(cfg.reads_people());
    TaggingServiceRepository::create(
        &db,
        k.user,
        ServiceType::Rule,
        &NewService::default(),
        &cfg.to_value(),
    )
    .await
    .unwrap();
    let (p, _) = pic(
        &db,
        &k,
        "a",
        &[near(ALICE, STRONG, 100), near(80, 1.0, 101)],
    )
    .await;
    let (q, _) = pic(&db, &k, "b", &[]).await;
    common::run_pipeline(&db, k.user).await;
    let tags_of = |rows: Vec<(String, String)>| -> Vec<String> {
        rows.into_iter()
            .filter(|(_, s)| s == "rule")
            .map(|(t, _)| t)
            .collect()
    };
    assert_eq!(
        tags_of(rows(&db, p).await),
        ["Auto.Alice", "Auto.Group", "Auto.Someone", "Auto.Stranger"]
    );
    assert!(tags_of(rows(&db, q).await).is_empty());
}

/// `faces_enabled = false` deletes the people model and the flags; manual tags stay.
#[sqlx::test(migrator = "MIGRATOR")]
async fn faces_off_deletes_the_people_model(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    let (p, f) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    manual(&db, k.user, p, "People.Bob").await;
    GroupingRepository::set_flags(&db, k.user, &[f[0]], true)
        .await
        .unwrap();
    settle(&db, &k).await;
    let patch = UserSettingsPatch {
        faces_enabled: Some(false),
        ..Default::default()
    };
    user_settings::update(&db, k.user, &patch).await.unwrap();
    assert!(
        GroupingRepository::get_model(&db, k.model)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        GroupingRepository::flags(&db, k.user)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(rows(&db, p).await, [r("People.Bob", "manual")]);
    assert!(matches!(
        user_settings::require_faces(&db, k.user).await,
        Err(AppError::Conflict(_))
    ));
}

/// Read-only views: `faces_per_picture` and `select.categories` filter what a tree shows.
#[sqlx::test(migrator = "MIGRATOR")]
async fn view_trees_filter_faces_and_categories(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let edit = board::ModelEdit {
        settings: Some(json!({"categories": ["Family"]})),
        ..Default::default()
    };
    board::update_model(&db, k.user, k.model, edit)
        .await
        .unwrap();
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    person(&db, &k, "Carol", Some(CAROL)).await;
    let family = board::GroupEdit {
        category: Some(Some("Family".into())),
        ..Default::default()
    };
    board::update_group(&db, k.user, k.model, alice, family)
        .await
        .unwrap();
    tree(
        &db,
        k.user,
        k.model,
        "Alone",
        json!({"faces_per_picture": {"min": 1, "max": 1}}),
    )
    .await
    .unwrap();
    tree(
        &db,
        k.user,
        k.model,
        "Fam",
        json!({"select": {"categories": ["Family"]}}),
    )
    .await
    .unwrap();
    let (alone, _) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    let (pair, _) = pic(
        &db,
        &k,
        "b",
        &[near(ALICE, STRONG, 101), near(CAROL, STRONG, 102)],
    )
    .await;
    common::run_pipeline(&db, k.user).await;
    assert_eq!(
        rows(&db, alone).await,
        [
            r("Alone.Alice", "grouping"),
            r("Fam.Alice", "grouping"),
            r("People.Alice", "grouping")
        ]
    );
    assert_eq!(
        rows(&db, pair).await,
        [
            r("Fam.Alice", "grouping"),
            r("People.Alice", "grouping"),
            r("People.Carol", "grouping")
        ]
    );
}

/// Give a face a square box of `size` (feature 44 §2).
async fn resize(db: &PgPool, face: Uuid, size: f32) {
    sqlx::query("UPDATE ml_faces SET bbox = $2 WHERE id = $1")
        .bind(face)
        .bind(vec![0.1, 0.1, size, size])
        .execute(db)
        .await
        .unwrap();
}

/// The picture's tags under `root`, after two runs that agree.
async fn stable_tags(db: &PgPool, k: &People, picture: Uuid, root: &str) -> Vec<String> {
    settle(db, k).await;
    let first = rows(db, picture).await;
    PipelineRepository::invalidate(db, &[picture])
        .await
        .unwrap();
    settle(db, k).await;
    assert_eq!(rows(db, picture).await, first, "no flapping");
    first
        .into_iter()
        .filter(|(t, source)| t.starts_with(root) && source == "grouping")
        .map(|(t, _)| t)
        .collect()
}

/// `min_face_size` is an option of people views only, kept as the client wrote it (feature 44 §4).
#[sqlx::test(migrator = "MIGRATOR")]
async fn min_face_size_belongs_to_people_views(db: PgPool) {
    let user = common::seed_user_bare(&db).await;
    let model = board::people_model(&db, user).await.unwrap().id;
    let min = json!({"min_face_size": 0.07});
    let refused = |e: Result<Uuid, AppError>, why: &str| match e {
        Err(AppError::BadRequest(m)) => assert!(m.contains(why), "{m}"),
        other => panic!("expected a 400, got {other:?}"),
    };
    let main = "not available on the main view";
    refused(tree(&db, user, model, "People", min.clone()).await, main);
    tree(&db, user, model, "People", json!({})).await.unwrap();
    let view = tree(&db, user, model, "Big", min.clone()).await.unwrap();
    for bad in [0.0, 1.5] {
        let extra = json!({"min_face_size": bad});
        refused(tree(&db, user, model, "Bad", extra).await, "min_face_size");
    }

    let services = TaggingServiceRepository::list_by_owner(&db, user)
        .await
        .unwrap();
    let stored = services.iter().find(|s| s.id == view).unwrap();
    assert_eq!(stored.config["min_face_size"], 0.07);
    let primary = services.iter().find(|s| s.id != view).unwrap();
    assert!(primary.config.get("min_face_size").is_none());

    // The view turned primary must drop the option in the same save.
    TaggingServiceRepository::delete(&db, user, primary.id)
        .await
        .unwrap();
    let mut cfg = stored.grouping_config().unwrap();
    cfg.primary = Some(true);
    refused(
        grouping::validate_tree(&db, user, Some(view), cfg.clone())
            .await
            .map(|_| view),
        main,
    );
    cfg.min_face_size = None;
    grouping::validate_tree(&db, user, Some(view), cfg)
        .await
        .unwrap();

    let (concepts, _) = common::seed_concepts_tree(&db, user, "Kinds", &["Screenshot"], None).await;
    refused(
        tree(&db, user, concepts, "Kinds2", min.clone()).await,
        "people tree option",
    );
    let trips = board::NewModel {
        kind: GroupingKind::Timeline,
        name: "Trips".into(),
        requires: vec![],
        excludes: vec![],
        settings: None,
    };
    let trips = board::create_model(&db, user, trips).await.unwrap().id;
    refused(
        tree(&db, user, trips, "Trips", min).await,
        "people tree option",
    );
}

/// A view's minimum hides small people, tagged, pinned or drawn ones too; the primary and the
/// solver do not see it (feature 44 §3, §4).
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_view_ignores_small_faces_whoever_placed_them(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    let bob = person(&db, &k, "Bob", Some(BOB)).await;
    let big = tree(
        &db,
        k.user,
        k.model,
        "Big",
        json!({"min_face_size": 0.25, "unmatched": "Nobody"}),
    )
    .await
    .unwrap();
    tree(
        &db,
        k.user,
        k.model,
        "Alone",
        json!({"min_face_size": 0.25, "faces_per_picture": {"min": 1, "max": 1}}),
    )
    .await
    .unwrap();
    let couple = [near(ALICE, STRONG, 100), near(BOB, STRONG, 101)];
    let (p, f) = pic(&db, &k, "a", &couple).await;
    resize(&db, f[0], 0.25).await;
    resize(&db, f[1], 0.125).await;
    let small = f[1];
    let (tiny, f) = pic(&db, &k, "b", &[near(90, 1.0, 102)]).await;
    resize(&db, f[0], 0.125).await;
    let (stranger, f) = pic(&db, &k, "c", &[near(BOB, STRONG, 103), near(91, 1.0, 104)]).await;
    resize(&db, f[0], 0.125).await;
    resize(&db, f[1], 0.5).await;

    assert_eq!(
        stable_tags(&db, &k, p, "People").await,
        ["People.Alice", "People.Bob"]
    );
    assert_eq!(stable_tags(&db, &k, p, "Big").await, ["Big.Alice"]);
    assert_eq!(stable_tags(&db, &k, p, "Alone").await, ["Alone.Alice"]);
    assert_eq!(
        stable_tags(&db, &k, tiny, "People").await,
        ["People.Unknown"]
    );
    assert!(stable_tags(&db, &k, tiny, "Big").await.is_empty());
    assert_eq!(stable_tags(&db, &k, stranger, "Big").await, ["Big.Nobody"]);

    // Tagged under the main view, then pinned: who he is, not how big.
    manual(&db, k.user, p, "People.Bob").await;
    assert_eq!(stable_tags(&db, &k, p, "Big").await, ["Big.Alice"]);
    edit(&db, &k, p, small, Some(PersonChoice::Id(bob))).await;
    assert_eq!(stable_tags(&db, &k, p, "Big").await, ["Big.Alice"]);
    assert_eq!(stable_tags(&db, &k, p, "Alone").await, ["Alone.Alice"]);
    for (name, size, seen) in [("Dan", 0.2, false), ("Eve", 0.3, true)] {
        let face = faces::NewFace {
            bbox: [0.5, 0.5, size, size],
            person: PersonChoice::New { new: name.into() },
        };
        faces::draw_face(&db, &text(), k.user, tiny, face).await.unwrap();
        let tags = stable_tags(&db, &k, tiny, "Big").await;
        assert_eq!(tags.contains(&format!("Big.{name}")), seen, "{tags:?}");
    }
    remove(&db, k.user, p, "People.Bob").await;
    assert_eq!(stable_tags(&db, &k, p, "Big").await, ["Big.Alice"]);
    assert_eq!(rejected(&db, k.model, p).await, [bob]);

    // Changing the minimum re-tags, and leaves the solution alone.
    let derived = || async {
        let mut all: Vec<_> = GroupingRepository::derived(&db, k.model, None)
            .await
            .unwrap()
            .into_iter()
            .flat_map(|(p, m)| {
                m.into_iter()
                    .map(move |m| (p, m.group_id, m.how, m.face_id))
            })
            .collect();
        all.sort();
        all
    };
    let before = derived().await;
    let service = TaggingServiceRepository::get_by_owner_and_id(&db, k.user, big)
        .await
        .unwrap()
        .unwrap();
    let mut cfg = service.config.clone();
    cfg["min_face_size"] = json!(0.12);
    let cfg = ServiceConfig::parse(ServiceType::Grouping, &cfg).unwrap();
    TaggingServiceRepository::set_config(&db, k.user, big, ServiceType::Grouping, &cfg.to_value())
        .await
        .unwrap();
    TaggingServiceRepository::touch_invalidated(&db, big)
        .await
        .unwrap();
    common::run_pipeline(&db, k.user).await;
    assert!(
        rows(&db, stranger)
            .await
            .contains(&r("Big.Bob", "grouping"))
    );
    assert_eq!(derived().await, before);
}

/// The people leaves take their own minimum, whatever the views use (feature 44 §5).
#[sqlx::test(migrator = "MIGRATOR")]
async fn rules_ignore_small_faces_whoever_placed_them(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    let bob = person(&db, &k, "Bob", Some(BOB)).await;
    let rule = |predicate: Value, tag: &str| json!({"predicate": predicate, "assign_tag": tag});
    let raw = json!({"rules": [
        rule(json!({"person": bob}), "R.Bob"),
        rule(json!({"person": bob, "min_face_size": 0.25}), "R.BigBob"),
        rule(json!({"not": {"person": bob, "min_face_size": 0.25}}), "R.NoBigBob"),
        rule(json!({"people_count": {"min": 2, "min_face_size": 0.25}}), "R.TwoBig"),
    ]});
    let cfg = ServiceConfig::parse(ServiceType::Rule, &raw).unwrap();
    TaggingServiceRepository::create(
        &db,
        k.user,
        ServiceType::Rule,
        &NewService::default(),
        &cfg.to_value(),
    )
    .await
    .unwrap();
    let couple = [near(ALICE, STRONG, 100), near(BOB, STRONG, 101)];
    let (p, f) = pic(&db, &k, "a", &couple).await;
    resize(&db, f[0], 0.25).await;
    resize(&db, f[1], 0.125).await;
    let ruled = || async {
        settle(&db, &k).await;
        let all = rows(&db, p).await.into_iter().map(|(t, _)| t);
        all.filter(|t| t.starts_with("R.")).collect::<Vec<_>>()
    };
    assert_eq!(ruled().await, ["R.Bob", "R.NoBigBob"]);
    edit(&db, &k, p, f[1], Some(PersonChoice::Id(bob))).await;
    assert_eq!(ruled().await, ["R.Bob", "R.NoBigBob"], "pinned");
    resize(&db, f[1], 0.25).await;
    PipelineRepository::invalidate(&db, &[p]).await.unwrap();
    assert_eq!(ruled().await, ["R.BigBob", "R.Bob", "R.TwoBig"]);
}

/// `GET /grouping-models/{id}/pictures` `state=face_unknown` and `state=pool`.
#[sqlx::test(migrator = "MIGRATOR")]
async fn face_unknown_and_pool_listings(db: PgPool) {
    use archypix_back::repository::picture::{GroupingFilter, GroupingState};
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    let (placed, _) = pic(&db, &k, "a", &[near(ALICE, STRONG, 100)]).await;
    let (pool, _) = pic(&db, &k, "b", &[near(91, 1.0, 101)]).await;
    let (unknown, _) = pic(&db, &k, "c", &[near(92, 1.0, 102), near(93, 1.0, 103)]).await;
    manual(&db, k.user, unknown, "People.Alice").await;
    settle(&db, &k).await;
    let settings = archypix_back::infra::settings::test_settings_with(&[]);
    let state = common::test_app_state(db.clone(), &settings);
    let list = |s: GroupingState| {
        let state = state.clone();
        async move {
            let filter = GroupingFilter {
                model_id: k.model,
                group_id: None,
                state: s,
                requires: vec![],
                excludes: vec![],
            };
            let mut ids: Vec<Uuid> = archypix_back::services::pictures::list_pictures(
                &state,
                k.user,
                serde_json::from_value(json!({})).unwrap(),
                Some(filter),
            )
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|i| i.id)
            .collect();
            ids.sort();
            ids
        }
    };
    assert_eq!(list(GroupingState::FaceUnknown).await, [unknown]);
    let mut want = vec![pool, unknown];
    want.sort();
    assert_eq!(list(GroupingState::Pool).await, want);
    assert!(list(GroupingState::Members).await.contains(&placed));
}

/// One more anchored face does not move a settled person's prototypes (no re-solve fan-out).
#[sqlx::test(migrator = "MIGRATOR")]
async fn prototypes_do_not_churn(db: PgPool) {
    let k = setup(&db, json!({})).await;
    person(&db, &k, "Alice", Some(ALICE)).await;
    for i in 0..6 {
        pic(&db, &k, &format!("a{i}"), &[near(ALICE, 0.995, 100 + i)]).await;
    }
    settle(&db, &k).await;
    refresh(&db, k.model).await;
    let (p, _) = pic(&db, &k, "new", &[near(ALICE, 0.995, 120)]).await;
    common::run_pipeline(&db, k.user).await;
    let r = refresh_model(&db, &text(), k.model, Some(&[p]))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.learned, 0, "prototypes unchanged");
    assert!(r.rewritten <= 1);
}

/// Face-count trees show only people on faces; rule person ids resolve through merges and are
/// validated on save.
#[sqlx::test(migrator = "MIGRATOR")]
async fn face_count_trees_and_person_ids(db: PgPool) {
    let k = setup(&db, json!({})).await;
    let alice = person(&db, &k, "Alice", Some(ALICE)).await;
    let p7 = person_data(&db, &k, "Person_7", Some(80), true).await;
    tree(
        &db,
        k.user,
        k.model,
        "Group",
        json!({"faces_per_picture": {"min": 2}}),
    )
    .await
    .unwrap();
    let (p, _) = pic(
        &db,
        &k,
        "a",
        &[
            near(ALICE, STRONG, 100),
            near(80, STRONG, 101),
            near(95, 1.0, 102),
        ],
    )
    .await;
    manual(&db, k.user, p, "People.Dan").await;
    settle(&db, &k).await;
    let group_rows: Vec<String> = rows(&db, p)
        .await
        .into_iter()
        .filter(|(t, _)| t.starts_with("Group"))
        .map(|(t, _)| t)
        .collect();
    assert_eq!(
        group_rows,
        ["Group.Alice", "Group.Person_7"],
        "no face-unknown Dan"
    );

    assert!(
        grouping::validate_person_ids(&db, k.user, &[Uuid::new_v4()])
            .await
            .is_err()
    );
    grouping::validate_person_ids(&db, k.user, &[alice, p7])
        .await
        .unwrap();
    let mut conn = db.acquire().await.unwrap();
    grouping::corrections::merge(&mut conn, GroupingKind::People, k.model, p7, alice)
        .await
        .unwrap();
    drop(conn);
    grouping::validate_person_ids(&db, k.user, &[p7])
        .await
        .unwrap();
    let raw =
        json!({"rules": [{"predicate": {"person": p7.to_string()}, "assign_tag": "Auto.Seven"}]});
    let cfg = ServiceConfig::parse(ServiceType::Rule, &raw).unwrap();
    TaggingServiceRepository::create(
        &db,
        k.user,
        ServiceType::Rule,
        &NewService::default(),
        &cfg.to_value(),
    )
    .await
    .unwrap();
    PipelineRepository::invalidate(&db, &[p]).await.unwrap();
    settle(&db, &k).await;
    assert!(
        rows(&db, p).await.contains(&r("Auto.Seven", "rule")),
        "the merged id names Alice"
    );
}

/// A people tree's root and category levels take the view defaults (§19) without overwriting a
/// field the user set, once; an auto-named person is flagged on the tag payload until it gets a
/// display name, and covers carry their display fields.
#[sqlx::test(migrator = "MIGRATOR")]
async fn people_view_defaults_and_unnamed_flag(db: PgPool) {
    use archypix_back::domain::tag_metadata::{TagMetadata, TagOrder, TagTileShape};
    use archypix_back::repository::tag_metadata::TagMetadataRepository;
    use archypix_back::services::tag_metadata;
    let k = setup(&db, json!({"by_category": true})).await;
    let cache = common::InMemoryCache::new();
    let write = |patch: Value| {
        let cache = &cache;
        let db = &db;
        async move {
            tag_metadata::upsert(
                db,
                cache,
                k.user,
                vec![serde_json::from_value(patch).unwrap()],
            )
            .await
            .unwrap();
        }
    };
    write(json!({"tag_path": "People", "children_order": "display_name"})).await;
    let cfg = TaggingServiceRepository::list_by_owner(&db, k.user)
        .await
        .unwrap()[0]
        .grouping_config()
        .unwrap();
    let mut tx = db.begin().await.unwrap();
    assert!(
        grouping::seed_tree_view(&mut tx, k.user, None, &cfg)
            .await
            .unwrap()
    );
    assert!(
        !grouping::seed_tree_view(&mut tx, k.user, Some(&cfg), &cfg)
            .await
            .unwrap(),
        "an unchanged tree seeds nothing"
    );
    tx.commit().await.unwrap();
    let row = |path: &'static str| {
        let db = &db;
        async move {
            TagMetadataRepository::find_many(db, k.user, &[path.to_string()])
                .await
                .unwrap()
                .pop()
                .unwrap_or_else(|| TagMetadata::new(path.into()))
        }
    };
    let root = row("People").await;
    assert_eq!(
        root.children_order,
        TagOrder::DisplayName,
        "customised: kept"
    );
    assert_eq!(root.children_shape, TagTileShape::Portrait);
    assert!(!root.children_collapsed, "an existing row keeps its choice");
    let level = row("People.Others").await;
    assert_eq!(level.children_order, TagOrder::Count);
    assert!(level.children_collapsed && level.children_order_desc);

    person(&db, &k, "Alice", Some(ALICE)).await;
    person_data(&db, &k, "Person_1", Some(BOB), true).await;
    let (p, _) = pic(
        &db,
        &k,
        "a",
        &[near(ALICE, STRONG, 100), near(BOB, STRONG, 101)],
    )
    .await;
    sqlx::query("UPDATE pictures SET width = 640, height = 480 WHERE id = $1")
        .bind(p)
        .execute(&db)
        .await
        .unwrap();
    common::run_pipeline(&db, k.user).await;
    let unnamed = |path: &'static str| {
        let (db, cache) = (&db, &cache);
        async move {
            let items = tag_metadata::list_tree(db, cache, k.user, false)
                .await
                .unwrap();
            let item = items.into_iter().find(|i| i.path == path).unwrap();
            assert_eq!(
                item.cover.and_then(|c| c.width),
                Some(640),
                "{path}: cover display"
            );
            item.unnamed
        }
    };
    assert!(!unnamed("People.Others.Alice").await);
    assert!(unnamed("People.Others.Person_1").await);
    write(json!({"tag_path": "People.Others.Person_1", "display_name": "Bob"})).await;
    assert!(
        !unnamed("People.Others.Person_1").await,
        "a display name names it"
    );
}
