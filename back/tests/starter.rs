//! Starter pack (feature 41 §2): seeding a new account, idempotency by root, faces off, removal,
//! the instance setting, the `/me/starter` endpoint and the onboarding settings.

mod common;

use archypix_back::domain::tagging::ServiceType;
use archypix_back::domain::user_settings::UserSettingsPatch;
use archypix_back::infra::settings::test_settings_with;
use archypix_back::repository::grouping::GroupingRepository;
use archypix_back::repository::hierarchy::HierarchyRepository;
use archypix_back::repository::tag_metadata::TagMetadataRepository;
use archypix_back::repository::tagging::TaggingServiceRepository;
use archypix_back::services::starter::{self, Piece, PieceState, StarterEdit};
use archypix_back::services::user_settings;
use archypix_back::state::AppState;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

async fn new_user(db: &PgPool, overrides: &[(&str, &str)]) -> (AppState, Uuid) {
    let state = common::test_app_state(db.clone(), &test_settings_with(overrides));
    let user = common::seed_user(db, "alice", "pw").await;
    (state, user)
}

fn present(states: &[PieceState], piece: Piece) -> bool {
    states.iter().any(|s| s.id == piece && s.present)
}

async fn service_roots(db: &PgPool, user: Uuid) -> Vec<(ServiceType, String, bool)> {
    TaggingServiceRepository::list_by_owner(db, user)
        .await
        .unwrap()
        .into_iter()
        .map(|s| {
            let root = match s.service_type {
                ServiceType::Segmentation => s.segmentation_config().unwrap().root_tag,
                ServiceType::Rule => s.rule_config().unwrap().rules[0].assign_tag.clone(),
                _ => s.config["root"].as_str().unwrap().to_string(),
            };
            (s.service_type, root, s.enabled)
        })
        .collect()
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn new_account_gets_the_whole_pack(db: PgPool) {
    let (state, user) = new_user(&db, &[]).await;
    starter::seed_new_user(&state, user).await;

    let states = starter::states(&state, user).await.unwrap();
    for piece in Piece::ALL {
        assert!(present(&states, piece), "{piece:?} seeded");
    }
    let mut roots = service_roots(&db, user).await;
    roots.sort_by(|a, b| a.1.cmp(&b.1));
    let names: Vec<(&str, bool)> = roots.iter().map(|(_, r, on)| (r.as_str(), *on)).collect();
    assert_eq!(
        names,
        [
            ("Kinds", true),
            ("People", true),
            ("Places", true),
            ("Portraits", false),
            ("Timeline", true),
            ("Trips", true),
            ("Videos", false),
            ("Years", true),
        ],
        "extras are created disabled"
    );
    let models = GroupingRepository::list_models(&db, user).await.unwrap();
    assert_eq!(models.len(), 3, "timeline, people, kinds");

    // The Library lists each picture once: kinds before Trips before Years.
    let library = HierarchyRepository::list_by_owner(&db, user).await.unwrap();
    assert_eq!(library.len(), 1);
    let nodes = library[0].config["nodes"].as_array().unwrap();
    let ids: Vec<&str> = nodes.iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["n_camera", "n_kinds", "n_trips", "n_years"]);
    assert_eq!(nodes[0]["kind"], "drop");
    let kinds: Vec<&Value> = nodes[1]["children"].as_array().unwrap().iter().collect();
    assert_eq!(kinds[0]["tagRoot"], "Kinds.Screenshot");
    assert_eq!(kinds[2]["exclude"], json!(["Kinds.Screenshot", "Kinds.Document"]));
    assert_eq!(
        nodes[3]["exclude"],
        json!(["Trips", "Kinds.Screenshot", "Kinds.Document", "Kinds.Receipt"])
    );
    assert_eq!(nodes[2]["writeBackEnabled"], false);

    // The roots show in the tag tree before any upload.
    let meta = TagMetadataRepository::find_many(&db, user, &["Trips".into(), "Camera".into()])
        .await
        .unwrap();
    assert_eq!(meta.len(), 2);
    assert!(meta.iter().all(|m| m.show_when_empty));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn applying_again_adds_nothing(db: PgPool) {
    let (state, user) = new_user(&db, &[]).await;
    starter::seed_new_user(&state, user).await;
    let before = service_roots(&db, user).await.len();
    let edit = StarterEdit { add: Piece::ALL.to_vec(), remove: vec![] };
    starter::apply(&state, user, &edit).await.unwrap();
    assert_eq!(service_roots(&db, user).await.len(), before);
    assert_eq!(HierarchyRepository::list_by_owner(&db, user).await.unwrap().len(), 1);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_root_with_pictures_is_left_alone(db: PgPool) {
    let (state, user) = new_user(&db, &[]).await;
    common::seed_picture_with_tag(&db, user, "Years.2020").await;
    starter::seed_new_user(&state, user).await;
    let states = starter::states(&state, user).await.unwrap();
    let years = states.iter().find(|s| s.id == Piece::Years).unwrap();
    assert!(!years.present && !years.available);
    assert!(!service_roots(&db, user).await.iter().any(|(_, r, _)| r == "Years"));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn faces_off_skips_people(db: PgPool) {
    let (state, user) = new_user(&db, &[]).await;
    let off = UserSettingsPatch { faces_enabled: Some(false), ..Default::default() };
    user_settings::update(&db, user, &off).await.unwrap();
    starter::seed_new_user(&state, user).await;
    let states = starter::states(&state, user).await.unwrap();
    let people = states.iter().find(|s| s.id == Piece::People).unwrap();
    assert!(!people.present && !people.available);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn instance_setting_trims_the_pack(db: PgPool) {
    let (state, user) = new_user(&db, &[("STARTER_PACK", "years,library")]).await;
    starter::seed_new_user(&state, user).await;
    let states = starter::states(&state, user).await.unwrap();
    let seeded: Vec<Piece> = states.iter().filter(|s| s.present).map(|s| s.id).collect();
    assert_eq!(seeded, [Piece::Years, Piece::Library]);
    // No Kinds model: the Library has no kind folders and Trips/Years exclude no kind.
    let library = HierarchyRepository::list_by_owner(&db, user).await.unwrap();
    let ids: Vec<&str> = library[0].config["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["n_camera", "n_trips", "n_years"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn removing_pieces_deletes_what_they_created(db: PgPool) {
    let (state, user) = new_user(&db, &[]).await;
    starter::seed_new_user(&state, user).await;
    let edit = StarterEdit { add: vec![], remove: vec![Piece::Timeline, Piece::Library] };
    let states = starter::apply(&state, user, &edit).await.unwrap();
    assert!(!present(&states, Piece::Timeline) && !present(&states, Piece::Library));
    assert!(present(&states, Piece::Years));
    let roots = service_roots(&db, user).await;
    assert!(!roots.iter().any(|(_, r, _)| ["Timeline", "Trips", "Places"].contains(&r.as_str())));
    assert_eq!(GroupingRepository::list_models(&db, user).await.unwrap().len(), 2);
    assert!(HierarchyRepository::list_by_owner(&db, user).await.unwrap().is_empty());
    let meta = TagMetadataRepository::find_many(&db, user, &["Trips".into(), "Camera".into()])
        .await
        .unwrap();
    assert!(meta.is_empty(), "their roots no longer show as empty tags");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn endpoint_and_onboarding_settings(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    let api = common::Api::new(&db, "alice", user);

    let (status, body) = api.call("GET", "/settings".into(), None).await;
    assert!(status.is_success());
    assert_eq!(body["onboarded_at"], Value::Null, "a new account starts fresh");
    assert_eq!(body["advanced_ui"], false);

    let (status, body) = api
        .call("POST", "/me/starter".into(), Some(json!({"add": ["years"]})))
        .await;
    assert!(status.is_success());
    let years = body.as_array().unwrap().iter().find(|s| s["id"] == "years").unwrap();
    assert_eq!(years["present"], true);

    let patch = json!({"onboarded": true, "advanced_ui": true});
    let (_, body) = api.call("PATCH", "/settings".into(), Some(patch)).await;
    let stamped = body["onboarded_at"].clone();
    assert!(stamped.is_string());
    assert_eq!(body["advanced_ui"], true);
    let (_, body) = api
        .call("PATCH", "/settings".into(), Some(json!({"onboarded": true})))
        .await;
    assert_eq!(body["onboarded_at"], stamped, "stamped once");
}
