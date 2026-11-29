//! Federation of analyses (feature 40 §14, phase 8): the recipient's drain pulls the owner's
//! analysis and identity hints over `PicturesMlAnalyses`. Each backend has its own database, as
//! analyses are content-keyed: a shared one would let the recipient reuse the owner's row directly.

use crate::common;
use crate::contract::settle_sender;

use archypix_back::clients::federation::FederationClient;
use archypix_back::domain::grouping::people::{PersonData, Prototype};
use archypix_back::repository::grouping::GroupingRepository;
use archypix_back::repository::share::IncomingShareRepository;
use archypix_back::routines::RoutineHandle;
use archypix_back::services::grouping::board;
use archypix_back::services::grouping::refresh::refresh_model;
use archypix_back::services::ml::text::TextEncoder;
use archypix_back::services::ml::{self, DrainReport};
use archypix_back::services::shares::{accept_incoming_share, create_outgoing_share};
use archypix_common::settings::Settings;
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

pub(crate) static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

const HASH: &str = "h1";
/// One extra database at a time: several at once starve the other suites' pools.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Alice on A (database `db`) shares `vacation` with bob on B (its own database).
struct Pair {
    db_b: PgPool,
    cache_b: Arc<common::InMemoryCache>,
    cfg_b: Arc<Settings>,
    fed_b: FederationClient,
    alice: Uuid,
    bob: Uuid,
    /// Alice's picture.
    picture: Uuid,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

impl Pair {
    async fn drain(&self) -> DrainReport {
        ml::drain(&self.db_b, self.cache_b.as_ref(), &self.cfg_b, &self.fed_b)
            .await
            .unwrap()
    }

    /// Bob's received row.
    async fn received(&self) -> Uuid {
        sqlx::query_scalar("SELECT id FROM pictures WHERE local_user_id = $1")
            .bind(self.bob)
            .fetch_one(&self.db_b)
            .await
            .unwrap()
    }

    async fn scalar<T>(&self, sql: &'static str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        sqlx::query_scalar(sql).fetch_one(&self.db_b).await.unwrap()
    }

    async fn jobs(&self) -> i64 {
        self.scalar("SELECT count(*) FROM jobs WHERE job_type = 'ml_analyze'")
            .await
    }
}

/// `owner_ml`: A's `ML_ENABLED`. Alice's picture is thumbnailed, not analysed.
async fn setup(db: &PgPool, owner_ml: bool) -> Pair {
    let serial = SERIAL.lock().await;
    let db_b = common::federation::second_db(db, &MIGRATOR).await;
    let ml = if owner_ml { "true" } else { "false" };
    let settings_a =
        Arc::new(common::federation::settings_a().cloned_with(&[("ML_ENABLED", ml.to_string())]));
    let (addr_a, cache_a, cfg_a) = common::federation::spawn_backend(db.clone(), settings_a).await;
    let (addr_b, cache_b, cfg_b) =
        common::federation::spawn_backend(db_b.clone(), common::federation::settings_b()).await;
    common::federation::seed_backend_url(&cache_a, "bob", "b.test", &format!("http://{addr_b}"))
        .await;
    common::federation::seed_backend_url(&cache_b, "alice", "a.test", &format!("http://{addr_a}"))
        .await;
    let fed_a = common::federation::make_client(&cfg_a, &cache_a);
    let fed_b = common::federation::make_client(&cfg_b, &cache_b);
    let alice = common::seed_user(db, "alice", "pass").await;
    let bob = common::seed_user(&db_b, "bob", "pass").await;

    let picture = common::seed_thumbnailed_picture(db, alice, HASH).await;
    archypix_back::repository::tag::TagRepository::batch_assign(
        db,
        alice,
        &[picture],
        &["vacation".to_string()],
    )
    .await
    .unwrap();
    create_outgoing_share(
        db,
        &*cache_a,
        &fed_a,
        &cfg_a,
        &RoutineHandle::<Uuid>::disconnected(),
        alice,
        "alice",
        "vacation",
        "Holidays",
        None,
        "bob",
        "b.test",
        false,
        false,
        false,
        None,
    )
    .await
    .unwrap();
    let incoming = IncomingShareRepository::list_by_recipient(&db_b, bob)
        .await
        .unwrap();
    accept_incoming_share(
        &db_b,
        &*cache_b,
        &fed_b,
        &cfg_b,
        &RoutineHandle::<Uuid>::disconnected(),
        bob,
        "bob",
        incoming[0].id,
    )
    .await
    .unwrap();
    settle_sender(db, &cfg_a, &fed_a, alice).await;
    let pair = Pair {
        db_b,
        cache_b,
        cfg_b,
        fed_b,
        alice,
        bob,
        picture,
        _serial: serial,
    };
    assert_eq!(
        pair.scalar::<String>("SELECT ml_key FROM pictures WHERE remote_picture_id IS NOT NULL")
            .await,
        format!("{HASH}:1"),
        "the received row shares the owner's key"
    );
    pair
}

fn face(axis: usize) -> Vec<f32> {
    common::face_vector(&[(axis, 1.0)])
}

/// Alice's analysis: faces on axes 0 and 2, image embedding `embedding`.
async fn analyse_owner(db: &PgPool, p: &Pair, embedding: Vec<f32>) {
    let key = format!("{HASH}:1");
    common::record_analysis_for(db, p.picture, &key, embedding, &[face(0), face(2)]).await;
}

/// A person of `user`'s people model placed (pinned) on face `index` of `picture`.
async fn placed_person(
    db: &PgPool,
    user: Uuid,
    picture: Uuid,
    index: i16,
    slug: &str,
    data: PersonData,
) {
    let model = board::people_model(db, user).await.unwrap().id;
    let g = GroupingRepository::create_group(
        db,
        model,
        slug,
        None,
        &serde_json::to_value(data).unwrap(),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO derived_members (model_id, picture_id, group_id, face_id, how, score)
         SELECT $1, $2, $3, f.id, 'pin', 1 FROM pictures p
           JOIN ml_analyses a ON a.ml_key = p.ml_key JOIN ml_faces f ON f.analysis_id = a.id
          WHERE p.id = $2 AND f.face_index = $4",
    )
    .bind(model)
    .bind(picture)
    .bind(g.id)
    .bind(index)
    .execute(db)
    .await
    .unwrap();
}

/// The received row gets the owner's analysis and hints without a job; the hints name an unnamed
/// recipient person but never a named one.
#[sqlx::test(migrator = "MIGRATOR")]
async fn received_rows_get_the_owners_analysis_and_hints(db: PgPool) {
    let p = setup(&db, true).await;
    analyse_owner(&db, &p, common::text_vector("beach")).await;
    let alice_data = PersonData {
        identity: Some("@alice:a.test".into()),
        ..Default::default()
    };
    placed_person(&db, p.alice, p.picture, 0, "Me", alice_data).await;
    placed_person(&db, p.alice, p.picture, 1, "Robert", PersonData::default()).await;

    // Bob: an unnamed person and a named one, each with a prototype on one of the faces.
    let model = board::people_model(&p.db_b, p.bob).await.unwrap().id;
    common::seed_grouping_tree(&p.db_b, p.bob, model, "People", json!({}))
        .await
        .unwrap();
    for (slug, axis, unnamed) in [("Person_3", 0, true), ("Bobby", 2, false)] {
        let data = PersonData {
            unnamed,
            prototypes: vec![Prototype {
                face: Uuid::new_v4(),
                vector: face(axis),
            }],
            ..Default::default()
        };
        GroupingRepository::create_group(
            &p.db_b,
            model,
            slug,
            None,
            &serde_json::to_value(data).unwrap(),
        )
        .await
        .unwrap();
    }

    let report = p.drain().await;
    assert_eq!((report.pulled.analysed, report.enqueued), (1, 0));
    assert_eq!(report.users, [p.bob]);
    let row = p.received().await;
    assert_eq!(
        p.scalar::<String>(
            "SELECT ml_status::text FROM pictures WHERE remote_picture_id IS NOT NULL"
        )
        .await,
        "analyzed"
    );
    assert_eq!(
        p.scalar::<String>("SELECT origin FROM ml_analyses").await,
        "remote"
    );
    assert_eq!(p.jobs().await, 0, "no job");
    let hints: Vec<(i16, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT f.face_index, h.identity, h.name FROM ml_face_hints h
           JOIN ml_faces f ON f.id = h.face_id WHERE h.picture_id = $1 ORDER BY 1",
    )
    .bind(row)
    .fetch_all(&p.db_b)
    .await
    .unwrap();
    assert_eq!(
        hints,
        [
            (0, Some("@alice:a.test".into()), None),
            (1, None, Some("Robert".into()))
        ]
    );

    // Pipeline places both people; the routine names the unnamed one from its hint.
    let text = Arc::new(TextEncoder::stub());
    common::run_pipeline(&p.db_b, p.bob).await;
    refresh_model(&p.db_b, &text, model, None)
        .await
        .unwrap()
        .unwrap();
    common::run_pipeline(&p.db_b, p.bob).await;
    let groups = GroupingRepository::list_groups(&p.db_b, model)
        .await
        .unwrap();
    let slugs: Vec<&str> = groups.iter().map(|g| g.slug.as_str()).collect();
    assert!(
        slugs.contains(&"alice") && slugs.contains(&"Bobby"),
        "{slugs:?}"
    );
    let named = groups.iter().find(|g| g.slug == "alice").unwrap();
    let data = PersonData::from_group(named);
    assert!(!data.unnamed);
    assert_eq!(data.identity.as_deref(), Some("@alice:a.test"));
    let tags = common::received_picture_tags(&p.db_b, p.bob).await;
    assert!(tags.contains(&"People.alice".to_string()), "{tags:?}");
    common::federation::drop_second_db(&db, p.db_b).await;
}

/// `not_yet` backs off without a job; once unanswered for 24 h the row is analysed locally.
#[sqlx::test(migrator = "MIGRATOR")]
async fn not_yet_backs_off_then_falls_back_to_local(db: PgPool) {
    let p = setup(&db, true).await;
    let report = p.drain().await;
    assert_eq!((report.pulled.deferred, report.enqueued), (1, 0));
    assert!(
        p.scalar::<bool>("SELECT ml_retry_at > now() AT TIME ZONE 'utc' FROM pictures WHERE remote_picture_id IS NOT NULL")
            .await
    );
    let report = p.drain().await;
    assert_eq!(
        report.pulled.deferred, 0,
        "not asked again before the retry"
    );

    sqlx::query(
        "UPDATE pictures SET ml_pull_since = ml_pull_since - interval '25 hours',
                ml_retry_at = ml_retry_at - interval '1 day'",
    )
    .execute(&p.db_b)
    .await
    .unwrap();
    let report = p.drain().await;
    assert_eq!(
        (report.pulled.deferred, report.enqueued),
        (1, 1),
        "past 24 h: local"
    );
    assert_eq!(p.jobs().await, 1);
    common::federation::drop_second_db(&db, p.db_b).await;
}

/// Owner ML off: `unavailable`, analysed locally at once.
#[sqlx::test(migrator = "MIGRATOR")]
async fn unavailable_analyses_locally(db: PgPool) {
    let p = setup(&db, false).await;
    analyse_owner(&db, &p, common::text_vector("beach")).await;
    let report = p.drain().await;
    assert_eq!((report.pulled.local, report.enqueued), (1, 1));
    common::federation::drop_second_db(&db, p.db_b).await;
}

/// A non-unit owner vector is refused: nothing stored, analysed locally.
#[sqlx::test(migrator = "MIGRATOR")]
async fn invalid_vectors_are_rejected(db: PgPool) {
    let p = setup(&db, true).await;
    analyse_owner(&db, &p, vec![1.0; archypix_ml::IMAGE_EMBEDDING_DIM]).await;
    let report = p.drain().await;
    assert_eq!(
        (report.pulled.analysed, report.pulled.local, report.enqueued),
        (0, 1, 1)
    );
    assert_eq!(p.scalar::<i64>("SELECT count(*) FROM ml_analyses").await, 0);
    common::federation::drop_second_db(&db, p.db_b).await;
}

/// Owner unreachable: retried later, never analysed locally before the 24 h.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_offline_owner_is_retried(db: PgPool) {
    let p = setup(&db, true).await;
    common::federation::seed_backend_url(&p.cache_b, "alice", "a.test", "http://127.0.0.1:9").await;
    let report = p.drain().await;
    assert_eq!((report.pulled.deferred, report.enqueued), (1, 0));
    common::federation::drop_second_db(&db, p.db_b).await;
}
