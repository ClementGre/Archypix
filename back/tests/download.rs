//! Batch download endpoints (feature 46): the file list of a selection or a public share, and the
//! presigned originals fetched along the way.

mod common;

use archypix_back::services::shares::public::{self, PublicShareInput};
use archypix_back::state::AppState;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

async fn seed(state: &AppState, user: Uuid, filename: &str, tag: &str) -> Uuid {
    common::seed_full_picture(state, user, filename, "image/jpeg", filename.as_bytes(), tag).await
}

/// The filenames of a file list, sorted.
fn names(files: &Value) -> Vec<&str> {
    let mut names: Vec<&str> =
        files.as_array().unwrap().iter().map(|f| f["filename"].as_str().unwrap()).collect();
    names.sort();
    names
}

async fn share(state: &AppState, owner: Uuid, tag: &str, allow_originals: bool) -> String {
    let input = PublicShareInput {
        tag_path: tag.to_string(),
        name: "Album".to_string(),
        message: None,
        password: None,
        expires_at: None,
        allow_originals,
        allow_upload: false,
        allow_share_back: false,
        conv_allow_exif_edit: false,
        conv_future: true,
        token: None,
    };
    public::create_public_share(&state.db, &state.settings, owner, input).await.unwrap().token
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_selection_lists_its_files_and_presigns_only_the_callers(db: PgPool) {
    let (state, _) = common::state_with_storage(db.clone());
    let alice = common::seed_user(&db, "alice", "pw").await;
    let bob = common::seed_user(&db, "bob", "pw").await;
    let a = seed(&state, alice, "a.jpg", "Trip.Alps").await;
    let b = seed(&state, alice, "b.jpg", "Trip").await;
    seed(&state, alice, "c.jpg", "Home").await;
    let theirs = seed(&state, bob, "d.jpg", "Trip").await;

    let api = common::Api::new(&db, "alice", alice);
    let (status, files) = api
        .call(
            "POST",
            "/pictures/download".into(),
            Some(json!({ "selection": { "query": { "kind": "flat", "include_tags": ["Trip"] } } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names(&files), ["a.jpg", "b.jpg"], "the tag and its subtags");
    assert_eq!(files[0]["file_size"], 5);

    let (status, urls) = api
        .call("POST", "/pictures/download/urls".into(), Some(json!({ "picture_ids": [a, b, theirs] })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(urls.as_object().unwrap().len(), 2);
    assert!(urls[a.to_string()].is_string());
    assert!(urls.get(theirs.to_string()).is_none(), "another user's picture gets no URL");

    let too_many: Vec<Uuid> = (0..201).map(|_| Uuid::new_v4()).collect();
    let (status, _) = api
        .call("POST", "/pictures/download/urls".into(), Some(json!({ "picture_ids": too_many })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_public_share_gives_out_only_what_it_covers(db: PgPool) {
    let (state, _) = common::state_with_storage(db.clone());
    let alice = common::seed_user(&db, "alice", "pw").await;
    let a = seed(&state, alice, "a.jpg", "Trip.Alps").await;
    seed(&state, alice, "b.jpg", "Trip").await;
    let out = seed(&state, alice, "c.jpg", "Home").await;
    let api = common::Api::new(&db, "visitor", Uuid::new_v4());

    let base = format!("/api/public/shares/{}/download", share(&state, alice, "Trip", true).await);
    let (status, files) = api.request("POST", &base, Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names(&files), ["a.jpg", "b.jpg"]);
    let (_, files) = api.request("POST", &base, Some(json!({ "include_ids": [a, out] }))).await;
    assert_eq!(names(&files), ["a.jpg"]);
    let (_, files) = api.request("POST", &base, Some(json!({ "include_ids": [] }))).await;
    assert_eq!(files, json!([]), "no ids is not the whole share");

    let urls = format!("{base}/urls");
    let (_, urls) = api.request("POST", &urls, Some(json!({ "picture_ids": [a, out] }))).await;
    assert_eq!(urls.as_object().unwrap().keys().collect::<Vec<_>>(), [&a.to_string()]);

    // A view-only share gives out neither.
    let base = format!("/api/public/shares/{}/download", share(&state, alice, "Trip", false).await);
    let (status, _) = api.request("POST", &base, Some(json!({}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = api
        .request("POST", &format!("{base}/urls"), Some(json!({ "picture_ids": [a] })))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
