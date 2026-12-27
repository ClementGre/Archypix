mod common;

use archypix_back::infra::settings::test_settings_with;
use archypix_back::repository::picture::{
    PictureSortField, PresenceFilter, SortOrder, TrashFilter,
};
use archypix_back::repository::tag::TagRepository;
use archypix_back::services::hierarchy::{self, BrowseParams};
use archypix_back::state::AppState;
use archypix_common::error::AppError;
use sqlx::PgPool;
use std::collections::HashSet;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Insert a picture and assign it manual tags.
async fn pic_with_tags(db: &PgPool, user: Uuid, tags: &[&str]) -> Uuid {
    let id = common::seed_picture(db, user).await;
    let owned: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
    if !owned.is_empty() {
        TagRepository::batch_assign(db, user, &[id], &owned)
            .await
            .unwrap();
    }
    id
}

fn browse_params() -> BrowseParams {
    BrowseParams {
        page: 1,
        page_size: 100,
        sort: PictureSortField::default(),
        order: SortOrder::default(),
        trash: TrashFilter::Exclude,
        owned_only: false,
        shared_with_me: false,
        captured_after: None,
        captured_before: None,
        gps: PresenceFilter::default(),
        capture_date: PresenceFilter::default(),
        missing_any: false,
        sensitive: PresenceFilter::default(),
        incomplete: PresenceFilter::default(),
        near_time: None,
        near_lat: None,
        near_lng: None,
        thumbnail: None,
    }
}

async fn browse_ids(state: &AppState, user: Uuid, id: Uuid, path: &str) -> HashSet<Uuid> {
    let res = hierarchy::browse(
        &state.db,
        state.cache.as_ref(),
        state.storage.as_ref(),
        &test_settings_with(&[]),
        &state.federation,
        user,
        id,
        path,
        browse_params(),
    )
    .await
    .unwrap();
    res.items.into_iter().map(|i| i.id).collect()
}

async fn create(db: &PgPool, user: Uuid, name: &str, config: serde_json::Value) -> Uuid {
    hierarchy::create_hierarchy(db, user, name, &config)
        .await
        .unwrap()
        .id
}

// ─── CRUD & validation ───────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn create_get_update_delete(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    let id = create(&db, user, "Photos", serde_json::json!({"nodes": []})).await;

    let got = hierarchy::get_hierarchy(&db, user, id).await.unwrap();
    assert_eq!(got.name, "Photos");

    hierarchy::update_hierarchy(&db, user, id, Some("Renamed"), Some(false), None)
        .await
        .unwrap();
    let got = hierarchy::get_hierarchy(&db, user, id).await.unwrap();
    assert_eq!(got.name, "Renamed");
    assert!(!got.enabled);

    let list = hierarchy::list_hierarchies(&db, user).await.unwrap();
    assert_eq!(list.len(), 1);

    assert!(hierarchy::delete_hierarchy(&db, user, id).await.unwrap());
    assert!(matches!(
        hierarchy::get_hierarchy(&db, user, id).await,
        Err(AppError::NotFound)
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn save_stamps_the_current_config_version(db: PgPool) {
    // A v2 blob reads forward; once saved it carries the current version (feature 39 §10).
    let user = common::seed_user(&db, "alice", "pw").await;
    let id = create(
        &db,
        user,
        "H",
        serde_json::json!({"version": 2, "nodes": []}),
    )
    .await;
    let row = hierarchy::get_hierarchy(&db, user, id).await.unwrap();
    assert_eq!(row.config["version"], 3);
    assert_eq!(row.config["trashedDuplicate"], "restore");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn create_rejects_invalid_config(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    // Duplicate sibling names.
    let cfg = serde_json::json!({"nodes": [
        {"id": "a", "kind": "static", "name": "Dup", "children": []},
        {"id": "b", "kind": "static", "name": "Dup", "children": []}
    ]});
    assert!(matches!(
        hierarchy::create_hierarchy(&db, user, "H", &cfg).await,
        Err(AppError::BadRequest(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn create_rejects_empty_name(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    assert!(matches!(
        hierarchy::create_hierarchy(&db, user, "  ", &serde_json::json!({"nodes": []})).await,
        Err(AppError::BadRequest(_))
    ));
}

// ─── Mirror resolver ───────────────────────────────────────────────────────────

fn mirror_photos(keep_dir: bool) -> serde_json::Value {
    serde_json::json!({"nodes": [
        {"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": keep_dir}
    ]})
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_tree_keep_dir_and_containers(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;

    pic_with_tags(&db, user, &["Photos.Travel.Alps"]).await;
    pic_with_tags(&db, user, &["Photos.Travel"]).await;
    pic_with_tags(&db, user, &["Images.Icons"]).await;

    let id = create(&db, user, "H", mirror_photos(true)).await;

    // Root → Photos only (Images is not under the mirror).
    let root = hierarchy::resolve_tree(&db, user, id, "", 1, false)
        .await
        .unwrap();
    let names: Vec<&str> = root.directories.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, vec!["Photos"]);

    // Photos → Travel (a container dir: no exact tag, but Travel.Alps requires it).
    let photos = hierarchy::resolve_tree(&db, user, id, "Photos", 1, false)
        .await
        .unwrap();
    assert_eq!(
        photos
            .directories
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Travel"]
    );

    // Travel → Alps.
    let travel = hierarchy::resolve_tree(&db, user, id, "Photos/Travel", 1, false)
        .await
        .unwrap();
    assert_eq!(
        travel
            .directories
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Alps"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_keep_dir_false_strips_root_label(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    pic_with_tags(&db, user, &["Photos.Travel.Alps"]).await;

    let id = create(&db, user, "H", mirror_photos(false)).await;
    let root = hierarchy::resolve_tree(&db, user, id, "", 1, false)
        .await
        .unwrap();
    // keepDir=false: Photos is stripped, Travel sits at the root level.
    assert_eq!(
        root.directories
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Travel"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn root_has_no_direct_files(db: PgPool) {
    // The synthetic root is a pure container: browsing "" surfaces no pictures, even pictures
    // not covered by any node and even for an empty hierarchy (it carries no predicate).
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    pic_with_tags(&db, user, &["Photos.Travel"]).await;
    pic_with_tags(&db, user, &["Images.Icons"]).await; // not under the mirror

    // Empty hierarchy → root must not dump every picture.
    let empty = create(&db, user, "Empty", serde_json::json!({"nodes": []})).await;
    assert!(browse_ids(&state, user, empty, "").await.is_empty());

    // Mirror hierarchy → uncovered pictures (Images.Icons) do not leak into the root listing.
    let id = create(&db, user, "H", mirror_photos(true)).await;
    assert!(browse_ids(&state, user, id, "").await.is_empty());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_browse_most_specific_wins(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let alps = pic_with_tags(&db, user, &["Photos.Travel.Alps"]).await;
    let travel = pic_with_tags(&db, user, &["Photos.Travel"]).await;
    let photos = pic_with_tags(&db, user, &["Photos"]).await;

    let id = create(&db, user, "H", mirror_photos(true)).await;

    // Photos direct files = exact Photos only (Travel/Alps go to deeper dirs).
    assert_eq!(
        browse_ids(&state, user, id, "Photos").await,
        HashSet::from([photos])
    );
    assert_eq!(
        browse_ids(&state, user, id, "Photos/Travel").await,
        HashSet::from([travel])
    );
    assert_eq!(
        browse_ids(&state, user, id, "Photos/Travel/Alps").await,
        HashSet::from([alps])
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_multi_source_deepest_wins(db: PgPool) {
    // A picture with manual Photos.Travel AND rule Photos.Travel.France belongs to France,
    // not directly to Travel (§5.3 governing case).
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let p = pic_with_tags(&db, user, &["Photos.Travel"]).await;
    common::add_pipeline_tag(&db, p, "Photos.Travel.France").await;

    let id = create(&db, user, "H", mirror_photos(true)).await;

    assert!(
        !browse_ids(&state, user, id, "Photos/Travel")
            .await
            .contains(&p),
        "picture must not be a direct file of Travel"
    );
    assert!(
        browse_ids(&state, user, id, "Photos/Travel/France")
            .await
            .contains(&p),
        "picture appears under France"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_collapsed_rolls_up(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let day1 = pic_with_tags(&db, user, &["Photos.Travel.Alps.Hiking.Day1"]).await;

    let config_json = serde_json::json!({"nodes": [
        {"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true,
         "collapsed": ["Photos.Travel.Alps.Hiking"]}
    ]});
    let id = create(&db, user, "H", config_json).await;

    // No "Hiking" directory under Alps.
    let alps = hierarchy::resolve_tree(&db, user, id, "Photos/Travel/Alps", 1, false)
        .await
        .unwrap();
    assert!(alps.directories.is_empty(), "Hiking subtree collapsed");

    // The collapsed picture surfaces in the nearest enabled ancestor (Alps).
    assert!(
        browse_ids(&state, user, id, "Photos/Travel/Alps")
            .await
            .contains(&day1)
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_exclude_prunes(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let only_outdoor = pic_with_tags(&db, user, &["Photos.Outdoor.Trees"]).await;
    let both = pic_with_tags(&db, user, &["Photos.Outdoor.Trees", "Photos.Travel"]).await;

    let config_json = serde_json::json!({"nodes": [
        {"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true,
         "exclude": ["Photos.Outdoor"]}
    ]});
    let id = create(&db, user, "H", config_json).await;

    // No Outdoor directory.
    let photos = hierarchy::resolve_tree(&db, user, id, "Photos", 1, false)
        .await
        .unwrap();
    assert_eq!(
        photos
            .directories
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Travel"]
    );

    // The picture tagged only under the excluded subtree disappears; the multi-tag one survives
    // under Travel.
    let travel = browse_ids(&state, user, id, "Photos/Travel").await;
    assert!(travel.contains(&both));
    assert!(!travel.contains(&only_outdoor));
}

// ─── Query resolver ─────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn query_nested_inherits_ancestor_predicate(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let both = pic_with_tags(&db, user, &["Starred", "Photos.Travel"]).await;
    let only_travel = pic_with_tags(&db, user, &["Photos.Travel"]).await;
    let only_starred = pic_with_tags(&db, user, &["Starred"]).await;

    // Fav (include Starred) → FavTravel (include Photos.Travel). FavTravel = Starred AND Travel.
    let config_json = serde_json::json!({"nodes": [
        {"id": "fav", "kind": "query", "name": "Fav", "match": "all", "include": ["Starred"],
         "children": [
            {"id": "favtravel", "kind": "query", "name": "FavTravel", "match": "all",
             "include": ["Photos.Travel"]}
         ]}
    ]});
    let id = create(&db, user, "H", config_json).await;

    let fav_travel = browse_ids(&state, user, id, "Fav/FavTravel").await;
    assert_eq!(fav_travel, HashSet::from([both]));

    // Fav direct files = Starred but not in FavTravel child → only_starred (and not only_travel).
    let fav_direct = browse_ids(&state, user, id, "Fav").await;
    assert!(fav_direct.contains(&only_starred));
    assert!(!fav_direct.contains(&both));
    assert!(!fav_direct.contains(&only_travel));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn keep_dir_false_mirror_bubbles_root_tag_into_query_parent(db: PgPool) {
    // A keep_dir=false mirror strips its tagRoot directory, so a picture tagged exactly at
    // tagRoot has no mirror directory of its own. When the mirror sits under a `query` parent,
    // that picture surfaces as a direct file of the query: the query has a predicate, and the
    // mirror never contributes a tagRoot `own_for_parent` term for the parent to subtract.
    // Deeper-tag pictures still go to their own hoisted subdirectory (most-specific-wins).
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let exact = pic_with_tags(&db, user, &["Photos"]).await;

    // Query "Lib" (everything under Photos) containing a keep_dir=false mirror of Photos.
    let config_json = serde_json::json!({"nodes": [
        {"id": "lib", "kind": "query", "name": "Lib", "match": "all", "include": ["Photos"],
         "children": [
            {"id": "m", "kind": "mirror", "tagRoot": "Photos", "keepDir": false}
         ]}
    ]});
    let id = create(&db, user, "H", config_json).await;

    assert_eq!(
        browse_ids(&state, user, id, "Lib").await,
        HashSet::from([exact])
    );

    let deeper = pic_with_tags(&db, user, &["Photos.Travel"]).await;
    // Travel is hoisted to a direct child of Lib; the deeper picture lives there.
    assert_eq!(
        browse_ids(&state, user, id, "Lib/Travel").await,
        HashSet::from([deeper])
    );

    // The exact-`Photos` picture bubbles up into Lib's own direct files; the deeper one does not.
    let lib = browse_ids(&state, user, id, "Lib").await;
    assert!(
        lib.contains(&exact),
        "exact-tagRoot picture surfaces in the query parent"
    );
    assert!(
        !lib.contains(&deeper),
        "deeper picture stays in its own subdirectory"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn query_match_untagged(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let untagged = common::seed_picture(&db, user).await;
    let tagged = pic_with_tags(&db, user, &["Photos"]).await;

    let config_json = serde_json::json!({"nodes": [
        {"id": "u", "kind": "query", "name": "Untagged", "matchUntagged": true}
    ]});
    let id = create(&db, user, "H", config_json).await;

    let ids = browse_ids(&state, user, id, "Untagged").await;
    assert!(ids.contains(&untagged));
    assert!(!ids.contains(&tagged));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn tree_counts_and_empty_dir_hiding(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    pic_with_tags(&db, user, &["Photos"]).await;

    // One matching query, one empty query.
    let config_json = serde_json::json!({"nodes": [
        {"id": "p", "kind": "query", "name": "HasPhotos", "match": "all", "include": ["Photos"]},
        {"id": "e", "kind": "query", "name": "Empty", "match": "all", "include": ["Nonexistent"]}
    ]});
    let id = create(&db, user, "H", config_json).await;

    // Without counts: both shown, picture_count is null.
    let no_counts = hierarchy::resolve_tree(&db, user, id, "", 1, false)
        .await
        .unwrap();
    assert_eq!(no_counts.directories.len(), 2);
    assert!(
        no_counts
            .directories
            .iter()
            .all(|d| d.picture_count.is_none())
    );

    // With counts: the empty query directory is hidden, the other reports a count.
    let with_counts = hierarchy::resolve_tree(&db, user, id, "", 1, true)
        .await
        .unwrap();
    let names: Vec<&str> = with_counts
        .directories
        .iter()
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(names, vec!["HasPhotos"]);
    assert_eq!(with_counts.directories[0].picture_count, Some(1));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn tree_bad_path_is_not_found(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    let id = create(&db, user, "H", mirror_photos(true)).await;
    assert!(matches!(
        hierarchy::resolve_tree(&db, user, id, "DoesNotExist", 1, false).await,
        Err(AppError::NotFound)
    ));
}

// ─── feature 18: drop nodes ───────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn drop_dir_always_shown_empty_and_writable(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;
    // A picture exists but the drop dir never lists it.
    pic_with_tags(&db, user, &["Inbox"]).await;

    let config_json = serde_json::json!({"nodes": [
        {"id": "d", "kind": "drop", "name": "Inbox", "onAdd": [{"op": "assign", "path": "Inbox"}]}
    ]});
    let id = create(&db, user, "H", config_json).await;

    // Shown even with counts on (exempt from empty-dir hiding); empty + writable.
    let tree = hierarchy::resolve_tree(&db, user, id, "", 1, true)
        .await
        .unwrap();
    assert_eq!(tree.directories.len(), 1);
    let d = &tree.directories[0];
    assert_eq!(d.name, "Inbox");
    assert!(d.writable);
    assert_eq!(d.child_count, 0);
    assert_eq!(d.picture_count, Some(0));

    // Browse returns nothing.
    assert!(browse_ids(&state, user, id, "Inbox").await.is_empty());
}

// ─── feature 18: mirror maxDepth ──────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_max_depth_collapse_rolls_up(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let deep = pic_with_tags(&db, user, &["Photos.Travel.Alps.Hiking"]).await;

    // maxDepth 1 (one level below Photos): Travel is the deepest allowed dir.
    let config_json = serde_json::json!({"nodes": [
        {"id": "m", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true,
         "maxDepth": 1, "deeperMode": "collapse"}
    ]});
    let id = create(&db, user, "H", config_json).await;

    // No directory below Travel.
    let travel = hierarchy::resolve_tree(&db, user, id, "Photos/Travel", 1, false)
        .await
        .unwrap();
    assert!(travel.directories.is_empty(), "cut below maxDepth");
    // The deep picture rolls up into Travel.
    assert!(
        browse_ids(&state, user, id, "Photos/Travel")
            .await
            .contains(&deep)
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_max_depth_exclude_drops_deeper(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let deep_only = pic_with_tags(&db, user, &["Photos.Travel.Alps.Hiking"]).await;
    let at_cut = pic_with_tags(&db, user, &["Photos.Travel"]).await;

    let config_json = serde_json::json!({"nodes": [
        {"id": "m", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true,
         "maxDepth": 1, "deeperMode": "exclude"}
    ]});
    let id = create(&db, user, "H", config_json).await;

    let travel = hierarchy::resolve_tree(&db, user, id, "Photos/Travel", 1, false)
        .await
        .unwrap();
    assert!(travel.directories.is_empty(), "no dir below cut");

    let ids = browse_ids(&state, user, id, "Photos/Travel").await;
    assert!(ids.contains(&at_cut), "exact-at-cut picture stays");
    assert!(!ids.contains(&deep_only), "deeper-only picture dropped");
}

// ─── feature 18: foreign mirror excludes ──────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_foreign_exclude_cuts_pictures_not_dirs(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let clean = pic_with_tags(&db, user, &["Photos.Travel"]).await;
    let private = pic_with_tags(&db, user, &["Photos.Travel", "Private"]).await;

    // `Private` is a sibling root, not under Photos → pure membership cut.
    let config_json = serde_json::json!({"nodes": [
        {"id": "m", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true,
         "exclude": ["Private"]}
    ]});
    let id = create(&db, user, "H", config_json).await;

    // The Travel directory still exists (foreign exclude has no directory effect).
    let photos = hierarchy::resolve_tree(&db, user, id, "Photos", 1, false)
        .await
        .unwrap();
    assert_eq!(
        photos
            .directories
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Travel"]
    );

    let ids = browse_ids(&state, user, id, "Photos/Travel").await;
    assert!(ids.contains(&clean));
    assert!(
        !ids.contains(&private),
        "picture also tagged Private is cut"
    );
}

// ─── feature 18: tri-state write-back ─────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn writability_tri_state_and_master_ceiling(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    pic_with_tags(&db, user, &["Photos.Travel"]).await;

    // Master on: a static "Locked" (writeBackEnabled=false) makes its mirror child read-only,
    // but a nested mirror with writeBackEnabled=true is writable again. A drop is always writable.
    let config_json = serde_json::json!({
        "writeBack": true,
        "nodes": [
            {"id": "locked", "kind": "static", "name": "Locked", "writeBackEnabled": false,
             "children": [
                {"id": "ro", "kind": "mirror", "name": "RO", "tagRoot": "Photos", "keepDir": true},
                {"id": "rw", "kind": "mirror", "name": "RW", "tagRoot": "Photos", "keepDir": true,
                 "writeBackEnabled": true}
             ]},
            {"id": "d", "kind": "drop", "name": "Inbox", "onAdd": [{"op": "assign", "path": "Inbox"}]}
        ]
    });
    let id = create(&db, user, "H", config_json).await;

    let tree = hierarchy::resolve_tree(&db, user, id, "", 2, false)
        .await
        .unwrap();
    let locked = tree
        .directories
        .iter()
        .find(|d| d.name == "Locked")
        .unwrap();
    assert!(!locked.writable, "static is never writable");
    let ro = locked.children.iter().find(|d| d.name == "RO").unwrap();
    let rw = locked.children.iter().find(|d| d.name == "RW").unwrap();
    assert!(!ro.writable, "inherits the off ancestor");
    assert!(rw.writable, "explicit override re-enables");
    let inbox = tree.directories.iter().find(|d| d.name == "Inbox").unwrap();
    assert!(inbox.writable, "drop always writable");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn master_off_forces_read_only_except_drop(db: PgPool) {
    let user = common::seed_user(&db, "alice", "pw").await;
    pic_with_tags(&db, user, &["Photos.Travel"]).await;

    let config_json = serde_json::json!({
        "writeBack": false,
        "nodes": [
            {"id": "m", "kind": "mirror", "name": "Photos", "tagRoot": "Photos",
             "writeBackEnabled": true},
            {"id": "d", "kind": "drop", "name": "Inbox", "onAdd": [{"op": "assign", "path": "Inbox"}]}
        ]
    });
    let id = create(&db, user, "H", config_json).await;

    let tree = hierarchy::resolve_tree(&db, user, id, "", 1, false)
        .await
        .unwrap();
    let travel = tree
        .directories
        .iter()
        .find(|d| d.name == "Travel")
        .unwrap();
    assert!(!travel.writable, "master off is a hard ceiling");
    let inbox = tree.directories.iter().find(|d| d.name == "Inbox").unwrap();
    assert!(inbox.writable, "drop exempt from master ceiling");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_exclude_cuts_picture_from_ancestor_dir(db: PgPool) {
    // A mirror `exclude` of a sub-tag must also remove a picture from the excluded tag's *ancestor*
    // directory, even when the picture independently carries the exact ancestor tag from another
    // source (a rule/segment `Photos` row) — otherwise it leaks into /Photos despite excluding
    // /Photos/Test (matches the query-node behaviour). Sibling branches are unaffected.
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;

    let excluded = pic_with_tags(&db, user, &["Photos.Test"]).await;
    common::add_pipeline_tag(&db, excluded, "Photos").await; // exact Photos from a rule
    let sibling = pic_with_tags(&db, user, &["Photos.Other"]).await;
    common::add_pipeline_tag(&db, sibling, "Photos").await; // exact Photos, but no excluded tag

    let mirror = serde_json::json!({"nodes": [
        {"id": "m", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true,
         "exclude": ["Photos.Test"]}
    ]});
    let hm = create(&db, user, "M", mirror).await;
    let in_photos = browse_ids(&state, user, hm, "Photos").await;
    assert!(
        !in_photos.contains(&excluded),
        "excluded-tag picture must not leak into /Photos"
    );
    assert!(
        !in_photos.contains(&sibling),
        "a picture without the excluded tag but with a deeper tag leak into /Photos"
    );

    // Same picture, query node — was already correct; assert parity.
    let query = serde_json::json!({"nodes": [
        {"id": "q", "kind": "query", "name": "Ph", "match": "all", "include": ["Photos"],
         "exclude": ["Photos.Test"]}
    ]});
    let hq = create(&db, user, "Q", query).await;
    let in_q = browse_ids(&state, user, hq, "Ph").await;
    assert!(!in_q.contains(&excluded));
    assert!(in_q.contains(&sibling));
}

// ─── feature 39: mirror projection & precise pruning ─────────────────────────────────

async fn tree_names(db: &PgPool, user: Uuid, id: Uuid, path: &str) -> Vec<String> {
    hierarchy::resolve_tree(db, user, id, path, 1, false)
        .await
        .unwrap()
        .directories
        .into_iter()
        .map(|d| d.name)
        .collect()
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mirror_min_depth_projects_one_level(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;
    let japan = pic_with_tags(&db, user, &["Era.2025.Japan"]).await;
    let above = pic_with_tags(&db, user, &["Era.2026"]).await;
    let id = create(
        &db,
        user,
        "H",
        serde_json::json!({"nodes": [
            {"id": "m", "kind": "mirror", "tagRoot": "Era", "minDepth": 2, "maxDepth": 2}
        ]}),
    )
    .await;

    assert_eq!(tree_names(&db, user, id, "").await, ["Japan"]);
    let ids = browse_ids(&state, user, id, "Japan").await;
    assert!(
        ids.contains(&japan) && !ids.contains(&above),
        "above the cut is dropped"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn foreign_include_prunes_directories_precisely(db: PgPool) {
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;
    let trip = pic_with_tags(&db, user, &["Era.2025.Japan", "Travel"]).await;
    pic_with_tags(&db, user, &["Era.2025.Home"]).await;
    pic_with_tags(&db, user, &["Era.2026.Work"]).await;
    let id = create(
        &db,
        user,
        "H",
        serde_json::json!({"nodes": [
            {"id": "m", "kind": "mirror", "tagRoot": "Era", "include": ["Travel"]}
        ]}),
    )
    .await;

    // Path presence alone would list 2026 and 2025/Home; neither holds a travel picture.
    assert_eq!(tree_names(&db, user, id, "").await, ["2025"]);
    assert_eq!(tree_names(&db, user, id, "2025").await, ["Japan"]);
    assert_eq!(
        browse_ids(&state, user, id, "2025/Japan").await,
        HashSet::from([trip])
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn sub_tag_and_foreign_exclude_keep_distinct_meanings(db: PgPool) {
    // 39 §5.4: a sub-tag exclude prunes a subtree yet lets a picture show under its other branch;
    // a foreign exclude cuts the picture from the whole mirror, emptied directories included.
    let state = common::test_app_state(db.clone(), &test_settings_with(&[]));
    let user = common::seed_user(&db, "alice", "pw").await;
    let both = pic_with_tags(&db, user, &["Photos.Travel", "Photos.Outdoor"]).await;
    pic_with_tags(&db, user, &["Photos.Medical", "Sensitive"]).await;
    let id = create(
        &db,
        user,
        "H",
        serde_json::json!({"nodes": [
            {"id": "m", "kind": "mirror", "tagRoot": "Photos",
             "exclude": ["Photos.Outdoor", "Sensitive"]}
        ]}),
    )
    .await;

    assert_eq!(tree_names(&db, user, id, "").await, ["Travel"]);
    assert!(browse_ids(&state, user, id, "Travel").await.contains(&both));
}
