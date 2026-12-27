//! End-to-end tests for the WebDAV `VirtualFs` over a hierarchy (06_webdav.md §18).
//!
//! These drive `services::vfs::Vfs` directly against a seeded Postgres DB and an in-memory
//! `MockStorage`, covering list/stat/read and the full write taxonomy (PUT new/overwrite/
//! dedupe/un-delete, MOVE/COPY/DELETE), versioning-on-overwrite, and case-insensitive tag reuse.

mod common;

use archypix_back::domain::user_settings::{UserSettingsPatch, VersioningMode};
use archypix_back::infra::s3::{self, Kind};
use archypix_back::infra::settings::keys;
use archypix_back::repository::picture::PictureRepository;
use archypix_back::repository::picture_version::PictureVersionRepository;
use archypix_back::repository::pipeline::PipelineRepository;
use archypix_back::repository::tag::TagRepository;
use archypix_back::repository::user_storage::UserStorageRepository;
use archypix_back::repository::user_settings::UserSettingsRepository;
use archypix_back::services::hierarchy;
use archypix_back::services::vfs::{ReadTarget, Vfs};
use archypix_back::state::AppState;
use archypix_common::error::AppError;
use common::{MockStorage, Mount};
use sqlx::PgPool;
use std::io::Write;
use std::sync::Arc;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Build an `AppState` whose storage is an inspectable `MockStorage`.
fn state_with_storage(db: PgPool) -> (AppState, Arc<MockStorage>) {
    let cfg = archypix_back::infra::settings::test_settings_with(&[]);
    let storage = Arc::new(MockStorage::new());
    let cache: Arc<dyn archypix_back::infra::redis::Cache> = Arc::new(common::InMemoryCache::new());
    let dyn_storage: Arc<dyn archypix_back::infra::s3::Storage> = storage.clone();
    let state = common::test_app_state_with_storage(db, &cfg, cache, dyn_storage);
    (state, storage)
}

/// Insert a fully-populated owned picture (filename, mime, size, hash) with `bytes` stored in the
/// pictures bucket, assign `tag`, and return its id.
async fn seed_full_picture(
    state: &AppState,
    user: Uuid,
    filename: &str,
    mime: &str,
    bytes: &[u8],
    tag: &str,
) -> Uuid {
    let id = Uuid::new_v4();
    let hash = archypix_common::hash::hash_bytes(&bytes.to_vec()).unwrap();
    sqlx::query!(
        "INSERT INTO pictures (id, local_user_id, filename, mime_type, file_size, file_hash, exif_sync_status) \
         VALUES ($1, $2, $3, $4, $5, $6, 'synced')",
        id,
        user,
        filename,
        mime,
        bytes.len() as i64,
        hash,
    )
    .execute(&state.db)
    .await
    .unwrap();
    TagRepository::batch_assign(&state.db, user, &[id], &[tag.to_string()])
        .await
        .unwrap();
    let at = s3::picture(&state.settings, Kind::Original, user, id);
    state
        .storage
        .put_object(
            &at.bucket,
            &at.key,
            bytes.to_vec(),
            Some(mime),
        )
        .await
        .unwrap();
    id
}

fn seg(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

/// PUT helper: stream `bytes` to a temp file (as the handler does), hash it, and call `put_file`.
async fn put(
    vfs: &Vfs<'_>,
    segments: &[&str],
    bytes: &[u8],
    ct: Option<&str>,
) -> Result<bool, AppError> {
    let mut tmp = tempfile::NamedTempFile::new().unwrap();
    tmp.write_all(bytes).unwrap();
    tmp.flush().unwrap();
    let path = tmp.path().to_path_buf();
    let hash = archypix_common::hash::hash_file(&path).unwrap();
    vfs.put_file(&seg(segments), &path, &hash, bytes.len() as i64, ct, None)
        .await
}

/// A mirror of `Photos` (keepDir=true) plus a writable `query` node `Lower` used for the
/// case-fold test. `safeDeleteMode` lets each test pick its delete semantics.
fn mirror_config(safe_delete: &str) -> serde_json::Value {
    serde_json::json!({
        "safeDeleteMode": safe_delete,
        "nodes": [
            {"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true}
        ]
    })
}

async fn make_hierarchy(db: &PgPool, user: Uuid, cfg: serde_json::Value) -> Uuid {
    hierarchy::create_hierarchy(db, user, "Photos", &cfg)
        .await
        .unwrap()
        .id
}

async fn tags_of(db: &PgPool, user: Uuid, pic: Uuid) -> Vec<String> {
    let mut paths: Vec<String> = TagRepository::list_for_picture(db, user, pic)
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.tag_path)
        .collect();
    paths.sort();
    paths
}

/// The owned, non-deleted picture currently carrying `hash`.
async fn pic_by_hash(
    db: &PgPool,
    user: Uuid,
    bytes: &[u8],
) -> archypix_back::domain::picture::Picture {
    let hash = archypix_common::hash::hash_bytes(&bytes.to_vec()).unwrap();
    PictureRepository::find_owned_by_hash(db, user, &hash, false)
        .await
        .unwrap()
        .expect("picture for hash")
}

// ── Reads / listing ─────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn list_dir_and_stat_project_files(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"hello",
        "Photos.Travel",
    )
    .await;

    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    // Root lists the "Photos" mirror directory.
    let root = vfs.list_dir(&[]).await.unwrap();
    assert!(root.iter().any(|e| e.is_dir && e.name == "Photos"));

    // Photos lists the "Travel" subdir.
    let photos = vfs.list_dir(&seg(&["Photos"])).await.unwrap();
    assert!(photos.iter().any(|e| e.is_dir && e.name == "Travel"));

    // Photos/Travel lists the file with its projected name, size and ETag.
    let travel = vfs.list_dir(&seg(&["Photos", "Travel"])).await.unwrap();
    let file = travel.iter().find(|e| !e.is_dir).expect("a file");
    assert_eq!(file.name, "a.jpg");
    assert_eq!(file.size, 5);
    assert_eq!(file.picture_id, Some(pic));
    assert!(file.etag.is_some());

    // stat the file directly.
    let st = vfs
        .stat(&seg(&["Photos", "Travel", "a.jpg"]))
        .await
        .unwrap();
    assert!(!st.is_dir);
    assert_eq!(st.size, 5);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn read_proxy_returns_bytes_and_redirect_mode_redirects(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"PNGDATA",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    // Proxy mode (use_redirect=false): backend streams the bytes.
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    match vfs
        .read_file(&seg(&["Photos", "Travel", "a.jpg"]))
        .await
        .unwrap()
    {
        ReadTarget::Object { object, mime } => {
            assert_eq!(object.size, 7);
            assert_eq!(bytes_of(object.body).await, b"PNGDATA");
            assert_eq!(mime.as_deref(), Some("image/jpeg"));
        }
        ReadTarget::Redirect(_) => panic!("expected proxied bytes"),
    }

    // Redirect mode (use_redirect=true): 302 to a presigned URL.
    let vfs = Vfs::load(&state, user, h, true).await.unwrap();
    match vfs
        .read_file(&seg(&["Photos", "Travel", "a.jpg"]))
        .await
        .unwrap()
    {
        ReadTarget::Redirect(url) => assert!(url.contains("mock-s3")),
        ReadTarget::Object { .. } => panic!("expected redirect"),
    }
}

// ── Writes: PUT ───────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_new_picture_ingests_and_tags(db: PgPool) {
    let (state, storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // Existing tag so the Photos/Travel mirror directory exists.
    seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"existing",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let created = put(
        &vfs,
        &["Photos", "Travel", "new.jpg"],
        b"brandnewbytes",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert!(created, "new path PUT creates a resource");

    // A new owned picture exists, tagged Photos.Travel (mirror auto-tag), with hash set inline.
    let hash = archypix_common::hash::hash_bytes(&b"brandnewbytes".to_vec()).unwrap();
    let pic = PictureRepository::find_owned_by_hash(&state.db, user, &hash, false)
        .await
        .unwrap()
        .expect("new picture with inline hash");
    assert_eq!(pic.filename.as_deref(), Some("new.jpg"));
    assert_eq!(pic.file_size, Some(13));
    assert_eq!(
        tags_of(&state.db, user, pic.id).await,
        vec!["Photos.Travel"]
    );
    // Bytes streamed to the pictures bucket.
    assert_eq!(
        storage.at(&s3::picture(&state.settings, Kind::Original, user, pic.id)),
        Some(b"brandnewbytes".to_vec())
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_empty_body_is_noop(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"existing",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let before: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM pictures WHERE local_user_id = $1",
        user
    )
    .fetch_one(&state.db)
    .await
    .unwrap()
    .unwrap_or(0);
    let created = put(&vfs, &["Photos", "Travel", "empty.jpg"], b"", None)
        .await
        .unwrap();
    assert!(created);
    let after: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM pictures WHERE local_user_id = $1",
        user
    )
    .fetch_one(&state.db)
    .await
    .unwrap()
    .unwrap_or(0);
    assert_eq!(before, after, "a zero-byte PUT must not create a picture");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_overwrite_replaces_bytes_no_version_when_none(db: PgPool) {
    let (state, storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"v1bytes",
        "Photos.Travel",
    )
    .await;
    UserSettingsRepository::upsert(
        &state.db,
        user,
        &UserSettingsPatch { versioning_mode: Some(VersioningMode::None), ..Default::default() },
    )
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let created = put(
        &vfs,
        &["Photos", "Travel", "a.jpg"],
        b"v2-newer-bytes",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert!(!created, "overwrite returns false (no new resource)");

    // Bytes replaced in place; hash updated inline; no version snapshot under `none`.
    assert_eq!(
        storage.at(&s3::picture(&state.settings, Kind::Original, user, pic)),
        Some(b"v2-newer-bytes".to_vec())
    );
    let row = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.file_size, Some(14));
    assert_eq!(
        row.file_hash,
        archypix_common::hash::hash_bytes(&b"v2-newer-bytes".to_vec())
    );
    assert!(
        !PictureVersionRepository::has_versions(&state.db, pic)
            .await
            .unwrap(),
        "versioning_mode=none never snapshots"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_overwrite_snapshots_version_full_versioning(db: PgPool) {
    let (state, storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"original-v1",
        "Photos.Travel",
    )
    .await;
    UserSettingsRepository::upsert(
        &state.db,
        user,
        &UserSettingsPatch { versioning_mode: Some(VersioningMode::FullVersioning), ..Default::default() },
    )
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    put(
        &vfs,
        &["Photos", "Travel", "a.jpg"],
        b"overwrite-v2",
        Some("image/jpeg"),
    )
    .await
    .unwrap();

    // A version row exists and the pre-overwrite bytes were copied to the versions bucket.
    let versions = PictureVersionRepository::list_by_picture(&state.db, pic)
        .await
        .unwrap();
    assert_eq!(
        versions.len(),
        1,
        "FullVersioning snapshots before overwrite"
    );
    let v = &versions[0];
    assert_eq!(
        storage.at(&s3::version(&state.settings, user, pic, v.id)),
        Some(b"original-v1".to_vec()),
        "the version holds the pristine pre-overwrite bytes"
    );
    // Live picture now has the new bytes.
    assert_eq!(
        storage.at(&s3::picture(&state.settings, Kind::Original, user, pic)),
        Some(b"overwrite-v2".to_vec())
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_overwrite_identical_hash_is_noop(db: PgPool) {
    // A dumb sync client re-PUTs byte-identical content. Even under FullVersioning (which snapshots
    // on every real overwrite), an identical-hash PUT must short-circuit: no version, no re-upload.
    let (state, storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"identical-bytes",
        "Photos.Travel",
    )
    .await;
    UserSettingsRepository::upsert(
        &state.db,
        user,
        &UserSettingsPatch { versioning_mode: Some(VersioningMode::FullVersioning), ..Default::default() },
    )
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let created = put(
        &vfs,
        &["Photos", "Travel", "a.jpg"],
        b"identical-bytes",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert!(!created, "identical re-PUT returns false (no new resource)");

    assert!(
        !PictureVersionRepository::has_versions(&state.db, pic)
            .await
            .unwrap(),
        "identical-hash re-PUT must not snapshot a version even under FullVersioning"
    );
    // Bytes untouched in place.
    assert_eq!(
        storage.at(&s3::picture(&state.settings, Kind::Original, user, pic)),
        Some(b"identical-bytes".to_vec())
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_dedupe_existing_hash_retags_without_new_picture(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // An existing picture tagged elsewhere; its mirror dir Photos/Beach exists.
    let existing = seed_full_picture(
        &state,
        user,
        "shared.jpg",
        "image/jpeg",
        b"dedupe-me",
        "Photos.Beach",
    )
    .await;
    // Another tag so Photos/Travel dir exists to drop into.
    seed_full_picture(
        &state,
        user,
        "filler.jpg",
        "image/jpeg",
        b"filler",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let before: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM pictures WHERE local_user_id = $1",
        user
    )
    .fetch_one(&state.db)
    .await
    .unwrap()
    .unwrap_or(0);

    // PUT the SAME bytes into Photos/Travel — a dumb client's relocate expressed as a fresh upload.
    let created = put(
        &vfs,
        &["Photos", "Travel", "copy.jpg"],
        b"dedupe-me",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert!(
        created,
        "hash hit on a live picture is a retag, but is a new resource for the webdav client"
    );

    let after: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM pictures WHERE local_user_id = $1",
        user
    )
    .fetch_one(&state.db)
    .await
    .unwrap()
    .unwrap_or(0);
    assert_eq!(before, after, "no new picture row created");
    // The existing picture gained the target directory's tag.
    assert_eq!(
        tags_of(&state.db, user, existing).await,
        vec!["Photos.Beach", "Photos.Travel"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_undeletes_trashed_hash_match(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let trashed = seed_full_picture(
        &state,
        user,
        "old.jpg",
        "image/jpeg",
        b"resurrect",
        "Photos.Beach",
    )
    .await;
    // Trash it (simulating a delete+upload rename under fullDelete).
    PictureRepository::set_deleted(&state.db, user, trashed, true)
        .await
        .unwrap();
    // Filler so Photos/Travel exists.
    seed_full_picture(
        &state,
        user,
        "filler.jpg",
        "image/jpeg",
        b"filler",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let created = put(
        &vfs,
        &["Photos", "Travel", "new.jpg"],
        b"resurrect",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert!(created, "un-delete reinstates the resource");

    let row = PictureRepository::find_by_id(&state.db, trashed)
        .await
        .unwrap()
        .unwrap();
    assert!(row.deleted_at.is_none(), "trashed picture was un-deleted");
    assert!(
        tags_of(&state.db, user, trashed)
            .await
            .contains(&"Photos.Travel".to_string())
    );
}

// ── Writes: MOVE / COPY / DELETE ─────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn move_rename_within_dir_sets_filename(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "old.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.move_(
        &seg(&["Photos", "Travel", "old.jpg"]),
        &seg(&["Photos", "Travel", "renamed.jpg"]),
    )
    .await
    .unwrap();
    let row = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.filename.as_deref(), Some("renamed.jpg"));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn move_across_dirs_refiles_tags(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    // Destination dir must already exist.
    seed_full_picture(
        &state,
        user,
        "b.jpg",
        "image/jpeg",
        b"other",
        "Photos.Beach",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.move_(
        &seg(&["Photos", "Travel", "a.jpg"]),
        &seg(&["Photos", "Beach", "a.jpg"]),
    )
    .await
    .unwrap();
    // Travel tag removed, Beach tag added.
    assert_eq!(tags_of(&state.db, user, pic).await, vec!["Photos.Beach"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn move_across_dirs_invalidates_pipeline(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    seed_full_picture(
        &state,
        user,
        "b.jpg",
        "image/jpeg",
        b"other",
        "Photos.Beach",
    )
    .await;
    // Pretend the pipeline already ran on this picture.
    sqlx::query!(
        "UPDATE pictures SET last_pipeline_run_at = now() AT TIME ZONE 'utc' WHERE id = $1",
        pic,
    )
    .execute(&state.db)
    .await
    .unwrap();

    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    vfs.move_(
        &seg(&["Photos", "Travel", "a.jpg"]),
        &seg(&["Photos", "Beach", "a.jpg"]),
    )
    .await
    .unwrap();

    // The WebDAV re-file re-dirties the picture so the pipeline re-evaluates requires/excludes gates.
    let dirty = sqlx::query_scalar!(
        r#"SELECT (last_pipeline_run_at IS NULL) AS "dirty!" FROM pictures WHERE id = $1"#,
        pic,
    )
    .fetch_one(&state.db)
    .await
    .unwrap();
    assert!(dirty, "a WebDAV move must invalidate the pipeline");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn copy_adds_destination_tag_keeping_source(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    seed_full_picture(
        &state,
        user,
        "b.jpg",
        "image/jpeg",
        b"other",
        "Photos.Beach",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.copy(
        &seg(&["Photos", "Travel", "a.jpg"]),
        &seg(&["Photos", "Beach", "a.jpg"]),
    )
    .await
    .unwrap();
    assert_eq!(
        tags_of(&state.db, user, pic).await,
        vec!["Photos.Beach", "Photos.Travel"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn delete_single_branch_removes_only_accessed_tag(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    // Give it a second tag so the picture survives the single-branch delete.
    TagRepository::batch_assign(&state.db, user, &[pic], &["Photos.Beach".to_string()])
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.delete(&seg(&["Photos", "Travel", "a.jpg"]))
        .await
        .unwrap();
    let row = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap();
    assert!(
        row.deleted_at.is_none(),
        "picture survives singleBranch delete"
    );
    assert_eq!(tags_of(&state.db, user, pic).await, vec!["Photos.Beach"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn delete_full_delete_trashes_picture(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("fullDelete")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.delete(&seg(&["Photos", "Travel", "a.jpg"]))
        .await
        .unwrap();
    let row = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap();
    assert!(row.deleted_at.is_some(), "fullDelete trashes the picture");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn delete_single_branch_conflicts_on_non_manual_tag(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    // A live rule service also asserts Photos.Travel — a singleBranch delete must 409.
    sqlx::query(
        "INSERT INTO tags (picture_id, tag_path, source, source_id) \
         VALUES ($1, 'Photos.Travel'::text::ltree, 'rule'::tag_source, $2)",
    )
    .bind(pic)
    .bind(Uuid::new_v4())
    .execute(&state.db)
    .await
    .unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let err = vfs
        .delete(&seg(&["Photos", "Travel", "a.jpg"]))
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::Conflict(_)),
        "expected 409 when a service still asserts the tag, got {err:?}"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn delete_empty_directory_is_noop_but_nonempty_conflicts(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // A picture under Photos/Travel makes the mirror's `Photos` directory non-empty.
    seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    let cfg = serde_json::json!({
        "safeDeleteMode": "singleBranch",
        "nodes": [
            {"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true},
            {"id": "n2", "kind": "static", "name": "Empty"}
        ]
    });
    let h = make_hierarchy(&state.db, user, cfg).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    // An empty (static) directory deletes as a no-op — sync clients clean up empty dirs and that
    // must not fail (it stores nothing of its own).
    vfs.delete(&seg(&["Empty"])).await.unwrap();

    // A non-empty directory (Photos has the Travel child) is refused with 409.
    let err = vfs.delete(&seg(&["Photos"])).await.unwrap_err();
    assert!(
        matches!(err, AppError::Conflict(_)),
        "non-empty directory delete should 409, got {err:?}"
    );
}

// ── Case-insensitive write-side tag reuse (§10c) ────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn copy_folds_onto_existing_case_variant_tag(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // Existing canonical-cased tag.
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    // The picture we will COPY into the lowercase-writeBack node.
    let pic = seed_full_picture(&state, user, "b.jpg", "image/jpeg", b"b", "Photos.Beach").await;

    // A writable query node whose writeBack assigns the lowercase `photos.travel`.
    let cfg = serde_json::json!({
        "nodes": [
            {"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true},
            {"id": "low", "kind": "query", "name": "Lower", "match": "all",
             "include": ["photos.travel"],
             "writeBack": {
                 "onAdd": [{"op": "assign", "path": "photos.travel"}],
                 "onRemove": [{"op": "remove", "path": "photos.travel"}]
             }}
        ]
    });
    let h = make_hierarchy(&state.db, user, cfg).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.copy(
        &seg(&["Photos", "Beach", "b.jpg"]),
        &seg(&["Lower", "b.jpg"]),
    )
    .await
    .unwrap();

    // §10c: the lowercase `photos.travel` is folded onto the existing-cased `Photos.Travel`;
    // a case-only duplicate is never minted.
    let tags = tags_of(&state.db, user, pic).await;
    assert!(
        tags.contains(&"Photos.Travel".to_string()),
        "folded to existing case: {tags:?}"
    );
    assert!(
        !tags.contains(&"photos.travel".to_string()),
        "no case-only duplicate: {tags:?}"
    );
}

// ── Brand-new mirror subdir auto-tag (§9) ────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_into_brand_new_mirror_subdir_mints_deep_tag(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // Existing tag so the Photos/Travel mirror directory exists.
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    // No MKCOL — PUT straight into a path whose parent dir does not yet exist.
    let created = put(
        &vfs,
        &["Photos", "Travel", "NewPlace", "x.jpg"],
        b"deepbytes",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert!(created);

    let pic = pic_by_hash(&state.db, user, b"deepbytes").await;
    assert_eq!(
        tags_of(&state.db, user, pic.id).await,
        vec!["Photos.Travel.NewPlace"],
        "deepest tag = tagRoot + new segments"
    );
    // Reloading the hierarchy, the new directory now resolves from the live tag.
    let vfs2 = Vfs::load(&state, user, h, false).await.unwrap();
    let travel = vfs2.list_dir(&seg(&["Photos", "Travel"])).await.unwrap();
    assert!(travel.iter().any(|e| e.is_dir && e.name == "NewPlace"));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_into_multi_level_new_path_mints_deepest_tag(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    put(
        &vfs,
        &["Photos", "Travel", "A", "B", "x.jpg"],
        b"multilevel",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    let pic = pic_by_hash(&state.db, user, b"multilevel").await;
    assert_eq!(
        tags_of(&state.db, user, pic.id).await,
        vec!["Photos.Travel.A.B"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mkcol_creates_a_persistent_empty_directory(db: PgPool) {
    // 34_tag_metadata.md §8.1: MKCOL now mints a `show_when_empty` tag-metadata row, so the
    // directory persists and lists with no pictures in it — no Redis pending-dir sidecar.
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .mkcol(&seg(&["Photos", "Travel", "Empty"]))
        .await
        .unwrap();

    // Each WebDAV request builds a fresh Vfs, so the next one resolves the new tag.
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    let listed = vfs.list_dir(&seg(&["Photos", "Travel"])).await.unwrap();
    assert!(
        listed.iter().any(|e| e.is_dir && e.name == "Empty"),
        "the empty MKCOL'd directory shows in the listing"
    );
    assert!(
        vfs.stat(&seg(&["Photos", "Travel", "Empty"]))
            .await
            .unwrap()
            .is_dir
    );
    // A second MKCOL on the same path conflicts.
    assert!(matches!(
        vfs.mkcol(&seg(&["Photos", "Travel", "Empty"]))
            .await
            .unwrap_err(),
        AppError::Conflict(_)
    ));

    // A file landing in it carries the directory's tag.
    put(
        &vfs,
        &["Photos", "Travel", "Empty", "p.jpg"],
        b"emptybytes",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    let pic = pic_by_hash(&state.db, user, b"emptybytes").await;
    assert_eq!(
        tags_of(&state.db, user, pic.id).await,
        vec!["Photos.Travel.Empty"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn move_renames_a_bare_empty_mkcol_directory(db: PgPool) {
    // 34 §8: Finder mints `untitled folder` with MKCOL and immediately MOVEs it to the typed name.
    use archypix_back::repository::tag_metadata::TagMetadataRepository;

    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .mkcol(&seg(&["Photos", "untitled folder"]))
        .await
        .unwrap();
    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .move_(
            &seg(&["Photos", "untitled folder"]),
            &seg(&["Photos", "Vietnam 2026"]),
        )
        .await
        .unwrap();

    let rows = TagMetadataRepository::list_for_user(&state.db, user).await.unwrap();
    assert_eq!(rows.len(), 1, "the row moved, it was not duplicated");
    assert_eq!(rows[0].tag_path, "Photos.Vietnam_2026");
    assert_eq!(rows[0].webdav_dir_name.as_deref(), Some("Vietnam 2026"));
    assert!(rows[0].show_when_empty);

    let listed = Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .list_dir(&seg(&["Photos"]))
        .await
        .unwrap();
    assert!(listed.iter().any(|e| e.is_dir && e.name == "Vietnam 2026"));
    assert!(!listed.iter().any(|e| e.name == "untitled folder"));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn move_of_a_directory_with_trashed_pictures_mints_a_new_tag(db: PgPool) {
    // §8: the swap is a metadata rename, so it is only safe when nothing at all hangs off the old
    // path — a trashed picture still carries it and re-filing those is the tag-rename cascade's job.
    use archypix_back::repository::tag_metadata::TagMetadataRepository;

    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .mkcol(&seg(&["Photos", "Event"]))
        .await
        .unwrap();
    // A picture lands in it, then goes to the trash: the directory looks empty again.
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    put(&vfs, &["Photos", "Event", "p.jpg"], b"eventbytes", Some("image/jpeg"))
        .await
        .unwrap();
    let pic = pic_by_hash(&state.db, user, b"eventbytes").await;
    sqlx::query!(
        "UPDATE pictures SET deleted_at = now() AT TIME ZONE 'utc' WHERE id = $1",
        pic.id
    )
    .execute(&state.db)
    .await
    .unwrap();

    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .move_(&seg(&["Photos", "Event"]), &seg(&["Photos", "Renamed"]))
        .await
        .unwrap();

    let mut rows = TagMetadataRepository::list_for_user(&state.db, user).await.unwrap();
    rows.sort_by(|a, b| a.tag_path.cmp(&b.tag_path));
    assert_eq!(rows.len(), 2, "a fresh tag at the destination, the source kept");
    assert_eq!(rows[0].tag_path, "Photos.Event");
    assert!(!rows[0].show_when_empty, "the source directory is retired");
    assert_eq!(rows[1].tag_path, "Photos.Renamed");
    assert!(rows[1].show_when_empty);
    // The trashed picture keeps the tag it was filed under (`tags_of` hides trashed rows).
    let still_tagged: Vec<String> = sqlx::query_scalar!(
        r#"SELECT tag_path::text as "tag_path!" FROM tags WHERE picture_id = $1"#,
        pic.id
    )
    .fetch_all(&state.db)
    .await
    .unwrap();
    assert_eq!(still_tagged, vec!["Photos.Event"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn move_of_a_non_empty_directory_is_method_not_allowed(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    assert!(matches!(
        vfs.move_(&seg(&["Photos", "Travel"]), &seg(&["Photos", "Trips"]))
            .await
            .unwrap_err(),
        AppError::MethodNotAllowed(_)
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mkcol_folds_onto_an_existing_empty_tags_case_variant(db: PgPool) {
    // §10c: an empty tag carries no picture, so the `tags` query cannot see it — it must still fold
    // like any other sibling, or a case-folding client ends up with two directories it cannot tell
    // apart.
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .mkcol(&seg(&["Photos", "Vietnam"]))
        .await
        .unwrap();

    assert!(matches!(
        Vfs::load(&state, user, h, false)
            .await
            .unwrap()
            .mkcol(&seg(&["Photos", "vietnam"]))
            .await
            .unwrap_err(),
        AppError::Conflict(_)
    ));
    assert_eq!(
        archypix_back::repository::tag_metadata::TagMetadataRepository::list_for_user(
            &state.db, user
        )
        .await
        .unwrap()
        .len(),
        1,
        "no second row for the case variant"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mkcol_keeps_the_requested_name_and_delete_drops_the_row(db: PgPool) {
    // Finder creates "dossier sans titre": the tag is slugified, the folder keeps its own name via
    // `webdav_dir_name` (§8.1). Deleting the empty directory deletes the row again.
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .mkcol(&seg(&["Photos", "dossier sans titre"]))
        .await
        .unwrap();

    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    let listed = vfs.list_dir(&seg(&["Photos"])).await.unwrap();
    assert!(
        listed
            .iter()
            .any(|e| e.is_dir && e.name == "dossier sans titre"),
        "the folder keeps the requested name"
    );
    let meta = archypix_back::repository::tag_metadata::TagMetadataRepository::list_for_user(
        &state.db, user,
    )
    .await
    .unwrap();
    let row = meta
        .iter()
        .find(|m| m.tag_path == "Photos.dossier_sans_titre")
        .expect("the slugified tag carries the row");
    assert!(row.show_when_empty);
    assert_eq!(row.webdav_dir_name.as_deref(), Some("dossier sans titre"));

    // Dropping a photo in tags it with the slugified path.
    put(
        &vfs,
        &["Photos", "dossier sans titre", "p.jpg"],
        b"slugme",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    let pic = pic_by_hash(&state.db, user, b"slugme").await;
    assert_eq!(
        tags_of(&state.db, user, pic.id).await,
        vec!["Photos.dossier_sans_titre"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn deleting_an_empty_mkcol_directory_drops_its_row(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .mkcol(&seg(&["Photos", "Travel", "Gone"]))
        .await
        .unwrap();
    Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .delete(&seg(&["Photos", "Travel", "Gone"]))
        .await
        .unwrap();

    let listed = Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .list_dir(&seg(&["Photos", "Travel"]))
        .await
        .unwrap();
    assert!(!listed.iter().any(|e| e.name == "Gone"));
    assert!(
        archypix_back::repository::tag_metadata::TagMetadataRepository::list_for_user(
            &state.db, user
        )
        .await
        .unwrap()
        .is_empty(),
        "the row that *was* the directory is gone"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn deleting_a_directory_emptied_by_an_exclude_keeps_the_tags_metadata(db: PgPool) {
    // A kept-empty directory emptied by a foreign `exclude` (18 §7.3) keeps its tag decoration;
    // `show_when_empty` keeps the directory listed past 39 §5.3 pruning.
    use archypix_back::domain::tag_metadata::TagMetadata;
    use archypix_back::repository::tag_metadata::TagMetadataRepository;

    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    TagRepository::batch_assign(&state.db, user, &[pic], &["Private".to_string()])
        .await
        .unwrap();
    TagMetadataRepository::upsert_many(
        &state.db,
        user,
        &[TagMetadata {
            display_name: Some("Travels".into()),
            show_when_empty: true,
            ..TagMetadata::new("Photos.Travel".into())
        }],
    )
    .await
    .unwrap();

    let h = make_hierarchy(
        &state.db,
        user,
        serde_json::json!({
            "safeDeleteMode": "singleBranch",
            "nodes": [{"id": "n1", "kind": "mirror", "name": "Photos", "tagRoot": "Photos",
                       "keepDir": true, "exclude": ["Private"]}]
        }),
    )
    .await;

    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    assert!(
        vfs.list_dir(&seg(&["Photos", "Travel"])).await.unwrap().is_empty(),
        "the foreign exclude hides the only picture"
    );
    vfs.delete(&seg(&["Photos", "Travel"])).await.unwrap();

    let rows = TagMetadataRepository::list_for_user(&state.db, user).await.unwrap();
    assert_eq!(rows.len(), 1, "the tag still has a picture — keep its row");
    assert_eq!(rows[0].display_name.as_deref(), Some("Travels"));
    assert_eq!(tags_of(&state.db, user, pic).await.len(), 2);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn custom_dir_name_resolves_before_the_label(db: PgPool) {
    // §8: resolution is custom `webdav_dir_name` → ltree label → slugify-and-mint. A near-miss on
    // a custom name must not silently mint a new tag.
    use archypix_back::domain::tag_metadata::TagMetadata;
    use archypix_back::repository::tag_metadata::TagMetadataRepository;

    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Vietnam_2024").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    TagMetadataRepository::upsert_many(
        &state.db,
        user,
        &[TagMetadata {
            webdav_dir_name: Some("Vietnam 2024".into()),
            ..TagMetadata::new("Photos.Vietnam_2024".into())
        }],
    )
    .await
    .unwrap();

    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    let listed = vfs.list_dir(&seg(&["Photos"])).await.unwrap();
    assert!(
        listed.iter().any(|e| e.is_dir && e.name == "Vietnam 2024"),
        "the custom name replaces the ltree label"
    );
    assert!(!listed.iter().any(|e| e.name == "Vietnam_2024"));

    // Writing through the custom name reuses the existing tag rather than slugifying a new one.
    put(
        &vfs,
        &["Photos", "Vietnam 2024", "x.jpg"],
        b"customname",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    let pic = pic_by_hash(&state.db, user, b"customname").await;
    assert_eq!(
        tags_of(&state.db, user, pic.id).await,
        vec!["Photos.Vietnam_2024"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn custom_dir_name_losing_a_collision_falls_back_to_the_label(db: PgPool) {
    // §8: within one directory the later sibling (by path sort) falls back to its ltree label, and
    // the comparison is case-insensitive so a case-folding client never sees two identical names.
    use archypix_back::domain::tag_metadata::TagMetadata;
    use archypix_back::repository::tag_metadata::TagMetadataRepository;

    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Alps").await;
    seed_full_picture(&state, user, "b.jpg", "image/jpeg", b"b", "Photos.Jura").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;

    TagMetadataRepository::upsert_many(
        &state.db,
        user,
        &[TagMetadata {
            // Differs from the sibling label only by case.
            webdav_dir_name: Some("jura".into()),
            ..TagMetadata::new("Photos.Alps".into())
        }],
    )
    .await
    .unwrap();

    let listed = Vfs::load(&state, user, h, false)
        .await
        .unwrap()
        .list_dir(&seg(&["Photos"]))
        .await
        .unwrap();
    let mut names: Vec<&str> = listed
        .iter()
        .filter(|e| e.is_dir)
        .map(|e| e.name.as_str())
        .collect();
    names.sort();
    assert_eq!(names, vec!["Alps", "Jura"], "the custom name was refused");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_into_invalid_named_dir_slugifies_tag(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    // No MKCOL — a direct PUT into a spaced path slugifies the new segment.
    put(
        &vfs,
        &["Photos", "Bad Name!", "x.jpg"],
        b"directslug",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    let pic = pic_by_hash(&state.db, user, b"directslug").await;
    assert_eq!(
        tags_of(&state.db, user, pic.id).await,
        vec!["Photos.Bad_Name"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mkcol_outside_mirror_is_forbidden(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    // The mount root is a container, not a mirror — cannot create a brand-new top-level directory.
    let err = vfs.mkcol(&seg(&["NewTop"])).await.unwrap_err();
    assert!(matches!(err, AppError::Forbidden(_)), "got {err:?}");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn copy_into_brand_new_mirror_subdir_mints_tag(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // Source is under Photos/Beach; the new subdir is under a different branch (Photos/Travel),
    // so the source tag is kept and the minted deep tag is added (no ancestor subsumption).
    let pic = seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Beach").await;
    seed_full_picture(&state, user, "b.jpg", "image/jpeg", b"b", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.copy(
        &seg(&["Photos", "Beach", "a.jpg"]),
        &seg(&["Photos", "Travel", "Sub", "a.jpg"]),
    )
    .await
    .unwrap();
    assert_eq!(
        tags_of(&state.db, user, pic).await,
        vec!["Photos.Beach", "Photos.Travel.Sub"]
    );
}

// ── OS-junk sidecars (§11) ───────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn sidecar_is_stored_listed_read_and_deleted(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"a", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let path = seg(&["Photos", "Travel", ".DS_Store"]);
    vfs.put_sidecar(&path, b"\x00\x01junk", Some("application/octet-stream"))
        .await
        .unwrap();

    // It round-trips in the directory listing and via stat, but is never a picture.
    let listed = vfs.list_dir(&seg(&["Photos", "Travel"])).await.unwrap();
    let entry = listed
        .iter()
        .find(|e| e.name == ".DS_Store")
        .expect("sidecar listed");
    assert!(!entry.is_dir);
    assert_eq!(entry.size, 6);
    assert!(vfs.stat(&path).await.unwrap().picture_id.is_none());

    // Its bytes are served back.
    let (data, mime) = vfs.read_sidecar(&path).await.unwrap().unwrap();
    assert_eq!(data, b"\x00\x01junk");
    assert_eq!(mime.as_deref(), Some("application/octet-stream"));

    // No picture was created for it.
    let pics: i64 = sqlx::query_scalar!(
        "SELECT COUNT(*) FROM pictures WHERE local_user_id = $1",
        user
    )
    .fetch_one(&state.db)
    .await
    .unwrap()
    .unwrap_or(0);
    assert_eq!(pics, 1, "sidecar never becomes a picture");

    // DELETE removes it.
    vfs.delete_sidecar(&path).await.unwrap();
    assert!(vfs.read_sidecar(&path).await.unwrap().is_none());
    let listed = vfs.list_dir(&seg(&["Photos", "Travel"])).await.unwrap();
    assert!(!listed.iter().any(|e| e.name == ".DS_Store"));
}

// ── feature 18: drop nodes ────────────────────────────────────────────────────────

/// A hierarchy with a `drop` inbox alongside a read-only mirror; master switch off, so only the
/// drop is writable (feature 18 §4, §5.4).
fn drop_config() -> serde_json::Value {
    serde_json::json!({
        "writeBack": false,
        "nodes": [
            {"id": "m", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": true},
            {"id": "d", "kind": "drop", "name": "Inbox",
             "onAdd": [{"op": "assign", "path": "Inbox"}]}
        ]
    })
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn drop_lists_nothing_but_is_writable(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // A picture already tagged Inbox must NOT appear in the drop listing.
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"x", "Inbox").await;
    let h = make_hierarchy(&state.db, user, drop_config()).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let listed = vfs.list_dir(&seg(&["Inbox"])).await.unwrap();
    assert!(listed.is_empty(), "drop inbox lists nothing");

    let st = vfs.stat(&seg(&["Inbox"])).await.unwrap();
    assert!(st.is_dir && st.writable);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_into_drop_applies_on_add_even_with_master_off(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let h = make_hierarchy(&state.db, user, drop_config()).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let created = put(
        &vfs,
        &["Inbox", "new.jpg"],
        b"dropbytes",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert!(created);

    let hash = archypix_common::hash::hash_bytes(&b"dropbytes".to_vec()).unwrap();
    let pic = PictureRepository::find_owned_by_hash(&state.db, user, &hash, false)
        .await
        .unwrap()
        .expect("new picture");
    assert_eq!(tags_of(&state.db, user, pic.id).await, vec!["Inbox"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_into_mirror_with_master_off_is_read_only(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"x", "Photos.Travel").await;
    let h = make_hierarchy(&state.db, user, drop_config()).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    // The mirror is read-only under master-off: a PUT into it is forbidden.
    let res = put(
        &vfs,
        &["Photos", "Travel", "new.jpg"],
        b"nope",
        Some("image/jpeg"),
    )
    .await;
    assert!(matches!(res, Err(AppError::Forbidden(_))));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn mkcol_inside_drop_is_method_not_allowed(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let h = make_hierarchy(&state.db, user, drop_config()).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let res = vfs.mkcol(&seg(&["Inbox", "sub"])).await;
    assert!(matches!(res, Err(AppError::MethodNotAllowed(_))));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn new_top_level_dir_maps_to_hoisted_keep_dir_false_mirror(db: PgPool) {
    // A keepDir=false mirror at root hoists its children, so a brand-new top-level directory maps
    // to the mirror's tagRoot (feature 18 §11).
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let cfg = serde_json::json!({
        "nodes": [
            {"id": "m", "kind": "mirror", "name": "Photos", "tagRoot": "Photos", "keepDir": false}
        ]
    });
    let h = make_hierarchy(&state.db, user, cfg).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    // MKCOL a new top-level dir, then PUT a file into it → tag Photos.Trips.
    vfs.mkcol(&seg(&["Trips"])).await.unwrap();
    let created = put(&vfs, &["Trips", "p.jpg"], b"tripbytes", Some("image/jpeg"))
        .await
        .unwrap();
    assert!(created);

    let hash = archypix_common::hash::hash_bytes(&b"tripbytes".to_vec()).unwrap();
    let pic = PictureRepository::find_owned_by_hash(&state.db, user, &hash, false)
        .await
        .unwrap()
        .expect("new picture");
    assert_eq!(tags_of(&state.db, user, pic.id).await, vec!["Photos.Trips"]);
}

// ── Atomic-save staging (08_webdav_issues.md §1) ──────────────────────────────────

/// Stage scratch bytes the way the handler does: stream to a temp file, hash, then `put_staging`.
async fn put_staging(vfs: &Vfs<'_>, segments: &[&str], bytes: &[u8], ct: Option<&str>) {
    let mut tmp = tempfile::NamedTempFile::new().unwrap();
    tmp.write_all(bytes).unwrap();
    tmp.flush().unwrap();
    let path = tmp.path().to_path_buf();
    let hash = archypix_common::hash::hash_file(&path).unwrap();
    vfs.put_staging(&seg(segments), &path, &hash, bytes.len() as i64, ct)
        .await
        .unwrap();
}

async fn count_pictures(state: &AppState, user: Uuid) -> i64 {
    sqlx::query_scalar!(
        "SELECT COUNT(*) FROM pictures WHERE local_user_id = $1",
        user
    )
    .fetch_one(&state.db)
    .await
    .unwrap()
    .unwrap_or(0)
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn macos_safe_save_resolves_to_a_single_versioned_overwrite(db: PgPool) {
    // The full Preview flow: MKCOL `<name>.sb-…` temp dir → stage the edited bytes inside it → the
    // scratch round-trips under its exact name → terminal MOVE promotes it as an overwrite. No
    // spurious tag, no duplicate picture (08_webdav_issues.md §1.1, §1.5–1.6).
    let (state, storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(&state, user, "phare.jpg", "image/jpeg", b"orig", "Photos").await;
    UserSettingsRepository::upsert(
        &state.db,
        user,
        &UserSettingsPatch { versioning_mode: Some(VersioningMode::FullVersioning), ..Default::default() },
    )
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let temp_dir = "phare.jpg.sb-93035015-3rqb93";
    vfs.add_staging_dir(&seg(&["Photos", temp_dir]))
        .await
        .unwrap();
    put_staging(
        &vfs,
        &["Photos", temp_dir, "phare.jpg"],
        b"edited-bytes",
        Some("image/jpeg"),
    )
    .await;

    // Round-trips under the exact scratch name (this is what unblocks Preview's follow-up PROPFIND).
    let listed = vfs.list_dir(&seg(&["Photos"])).await.unwrap();
    let d = listed
        .iter()
        .find(|e| e.name == temp_dir)
        .expect("scratch dir listed");
    assert!(d.is_dir);
    assert!(vfs.stat(&seg(&["Photos", temp_dir])).await.unwrap().is_dir);
    let inner = vfs.list_dir(&seg(&["Photos", temp_dir])).await.unwrap();
    assert!(inner.iter().any(|e| e.name == "phare.jpg" && !e.is_dir));

    // The terminal rename over the original — the step that was previously lost.
    let created = vfs
        .promote_staging(
            &seg(&["Photos", temp_dir, "phare.jpg"]),
            &seg(&["Photos", "phare.jpg"]),
            true,
        )
        .await
        .unwrap();
    assert!(
        !created,
        "promotion over an existing picture is an overwrite"
    );

    // The original picture now holds the edited bytes, versioned; no new tag, no new picture.
    assert_eq!(
        storage.at(&s3::picture(&state.settings, Kind::Original, user, pic)),
        Some(b"edited-bytes".to_vec())
    );
    let row = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.file_hash,
        archypix_common::hash::hash_bytes(&b"edited-bytes".to_vec())
    );
    let versions = PictureVersionRepository::list_by_picture(&state.db, pic)
        .await
        .unwrap();
    assert_eq!(versions.len(), 1, "the pre-edit bytes were snapshotted");
    assert_eq!(tags_of(&state.db, user, pic).await, vec!["Photos"]);
    assert_eq!(
        count_pictures(&state, user).await,
        1,
        "no duplicate picture"
    );

    // The scratch file marker is gone once promoted; the temp dir is cleaned by the client's DELETE.
    assert!(
        vfs.read_staging(&seg(&["Photos", temp_dir, "phare.jpg"]))
            .await
            .unwrap()
            .is_none()
    );
    vfs.delete_staging(&seg(&["Photos", temp_dir]))
        .await
        .unwrap();
    let listed = vfs.list_dir(&seg(&["Photos"])).await.unwrap();
    assert!(!listed.iter().any(|e| e.name == temp_dir));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn atomic_save_of_a_new_file_promotes_to_a_new_picture(db: PgPool) {
    // A Windows-style temp file (`.tmp`) staged then renamed onto a brand-new path becomes a new
    // picture with the mirror auto-tag (§1.6, §1.10).
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    // An existing picture keeps the mirror `Photos/` directory populated (the new file lands beside it).
    seed_full_picture(
        &state,
        user,
        "existing.jpg",
        "image/jpeg",
        b"existing",
        "Photos",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    put_staging(
        &vfs,
        &["Photos", "new.jpg.tmp"],
        b"fresh",
        Some("image/jpeg"),
    )
    .await;
    let created = vfs
        .promote_staging(
            &seg(&["Photos", "new.jpg.tmp"]),
            &seg(&["Photos", "new.jpg"]),
            true,
        )
        .await
        .unwrap();
    assert!(created, "a new path yields a new resource");

    let hash = archypix_common::hash::hash_bytes(&b"fresh".to_vec()).unwrap();
    let pic = PictureRepository::find_owned_by_hash(&state.db, user, &hash, false)
        .await
        .unwrap()
        .expect("new picture");
    assert_eq!(tags_of(&state.db, user, pic.id).await, vec!["Photos"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn staged_bytes_without_a_terminal_move_never_touch_the_original(db: PgPool) {
    // Crash-before-MOVE: staging alone must not mutate the target picture. The marker/object are
    // left to the TTL + staging bucket lifecycle (§1.8).
    let (state, storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(&state, user, "phare.jpg", "image/jpeg", b"orig", "Photos").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.add_staging_dir(&seg(&["Photos", "phare.jpg.sb-aaaaaaaa-bbbbbb"]))
        .await
        .unwrap();
    put_staging(
        &vfs,
        &["Photos", "phare.jpg.sb-aaaaaaaa-bbbbbb", "phare.jpg"],
        b"never-committed",
        Some("image/jpeg"),
    )
    .await;

    // Original untouched: same bytes, same hash, no version, still one picture.
    assert_eq!(
        storage.at(&s3::picture(&state.settings, Kind::Original, user, pic)),
        Some(b"orig".to_vec())
    );
    let row = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.file_hash,
        archypix_common::hash::hash_bytes(&b"orig".to_vec())
    );
    assert!(
        !PictureVersionRepository::has_versions(&state.db, pic)
            .await
            .unwrap()
    );
    assert_eq!(count_pictures(&state, user).await, 1);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn backup_reference_move_then_delete_is_a_no_op(db: PgPool) {
    // The "move the original out of the way" step (real → scratch): a reference is recorded, no
    // picture mutated; a later DELETE of the backup discards it (§1.5).
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(&state, user, "phare.jpg", "image/jpeg", b"orig", "Photos").await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.stage_backup_ref(
        &seg(&["Photos", "phare.jpg"]),
        &seg(&["Photos", "phare.jpg.tmp"]),
    )
    .await
    .unwrap();
    // The backup round-trips and serves the referenced picture's bytes (redirect mode here).
    assert!(matches!(
        vfs.read_staging(&seg(&["Photos", "phare.jpg.tmp"]))
            .await
            .unwrap(),
        Some(ReadTarget::Redirect(_)) | Some(ReadTarget::Object { .. })
    ));
    // The real picture is untouched and still listed.
    assert!(
        vfs.list_dir(&seg(&["Photos"]))
            .await
            .unwrap()
            .iter()
            .any(|e| e.name == "phare.jpg" && e.picture_id == Some(pic))
    );

    vfs.delete_staging(&seg(&["Photos", "phare.jpg.tmp"]))
        .await
        .unwrap();
    assert!(
        vfs.read_staging(&seg(&["Photos", "phare.jpg.tmp"]))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(count_pictures(&state, user).await, 1);
}

// ── Last-modified (feature 32) ──────────────────────────────────────────────────

/// The `modified` of the file named `name` in directory `dir`.
async fn mtime_of(vfs: &Vfs<'_>, dir: &[&str], name: &str) -> chrono::NaiveDateTime {
    vfs.list_dir(&seg(dir))
        .await
        .unwrap()
        .into_iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("{name} listed in /{}", dir.join("/")))
        .modified
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn tagging_does_not_move_webdav_last_modified(db: PgPool) {
    // The regression feature 32 exists for: `updated_at` moves on *any* row write — the pipeline's
    // `last_pipeline_run_at = NULL` included — so re-tagging made every mtime-comparing sync client
    // re-download the picture.
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let before = mtime_of(&vfs, &["Photos", "Travel"], "a.jpg").await;
    let updated_before = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap()
        .updated_at;

    // Re-tag into a new directory, plus the pipeline invalidation that actually writes the row.
    TagRepository::batch_assign(
        &state.db,
        user,
        &[pic],
        &["Photos.Travel.Italy".to_string()],
    )
    .await
    .unwrap();
    PipelineRepository::invalidate(&state.db, &[pic])
        .await
        .unwrap();

    let row = PictureRepository::find_by_id(&state.db, pic)
        .await
        .unwrap()
        .unwrap();
    assert!(
        row.updated_at > updated_before,
        "sanity: the re-tag did move updated_at (what WebDAV used to report)"
    );
    assert_eq!(row.file_modified_at, before, "no bytes changed");
    // The deeper tag refiles the picture into `Italy`; it keeps its old mtime there (§3). A sync
    // client fetches a path it does not hold regardless of how old the file claims to be.
    // (Reload: a new mirror directory resolves from the live tags at load time.)
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    assert_eq!(
        mtime_of(&vfs, &["Photos", "Travel", "Italy"], "a.jpg").await,
        before,
        "a re-tag must not move the WebDAV last-modified"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn overwrite_put_moves_last_modified_and_identical_reput_does_not(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"v1", "Photos.Travel").await;
    UserSettingsRepository::upsert(
        &state.db,
        user,
        &UserSettingsPatch { versioning_mode: Some(VersioningMode::None), ..Default::default() },
    )
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let before = mtime_of(&vfs, &["Photos", "Travel"], "a.jpg").await;

    // Different bytes: mtime and ETag move together.
    let etag_before = vfs
        .stat(&seg(&["Photos", "Travel", "a.jpg"]))
        .await
        .unwrap()
        .etag;
    put(
        &vfs,
        &["Photos", "Travel", "a.jpg"],
        b"v2-different",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    let after_overwrite = mtime_of(&vfs, &["Photos", "Travel"], "a.jpg").await;
    assert!(
        after_overwrite > before,
        "an overwrite with different bytes must move the last-modified"
    );
    assert_ne!(
        vfs.stat(&seg(&["Photos", "Travel", "a.jpg"]))
            .await
            .unwrap()
            .etag,
        etag_before,
        "mtime and ETag change together"
    );

    // Identical bytes (a dumb sync client re-PUT): neither moves.
    put(
        &vfs,
        &["Photos", "Travel", "a.jpg"],
        b"v2-different",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    assert_eq!(
        mtime_of(&vfs, &["Photos", "Travel"], "a.jpg").await,
        after_overwrite,
        "an identical re-PUT must not move the last-modified"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn rename_and_trash_do_not_move_last_modified(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(
        &state,
        user,
        "a.jpg",
        "image/jpeg",
        b"bytes",
        "Photos.Travel",
    )
    .await;
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    let before = mtime_of(&vfs, &["Photos", "Travel"], "a.jpg").await;

    vfs.move_(
        &seg(&["Photos", "Travel", "a.jpg"]),
        &seg(&["Photos", "Travel", "b.jpg"]),
    )
    .await
    .unwrap();
    assert_eq!(
        mtime_of(&vfs, &["Photos", "Travel"], "b.jpg").await,
        before,
        "a MOVE rewrites the filename, not the bytes"
    );

    PictureRepository::set_deleted(&state.db, user, pic, true)
        .await
        .unwrap();
    PictureRepository::set_deleted(&state.db, user, pic, false)
        .await
        .unwrap();
    assert_eq!(
        mtime_of(&vfs, &["Photos", "Travel"], "b.jpg").await,
        before,
        "trash + restore moves no bytes"
    );
}

// ── feature 39: write-back transitions, trashed duplicates, drop verification, projection ──

/// Tag paths of `pic` even while it is trashed (`tags_of` reads through the live-picture filter).
async fn raw_tags_of(db: &PgPool, pic: Uuid) -> Vec<String> {
    sqlx::query_scalar("SELECT tag_path::text FROM tags WHERE picture_id = $1 ORDER BY tag_path")
        .bind(pic)
        .fetch_all(db)
        .await
        .unwrap()
}

/// `Voyage` (query on Travel, whose onRemove also assigns `Archived` so a stray fire shows) over a
/// mirror of `Era`, plus a sibling `Other` query.
fn voyage_config(safe_delete: &str) -> serde_json::Value {
    serde_json::json!({
        "safeDeleteMode": safe_delete,
        "nodes": [
            {"id": "q", "kind": "query", "name": "Voyage", "include": ["Travel"],
             "writeBack": {"onAdd": [{"op": "assign", "path": "Travel"}],
                           "onRemove": [{"op": "remove", "path": "Travel"},
                                        {"op": "assign", "path": "Archived"}]},
             "children": [{"id": "m", "kind": "mirror", "tagRoot": "Era"}]},
            {"id": "o", "kind": "query", "name": "Other", "include": ["Other"],
             "writeBack": {"onAdd": [{"op": "assign", "path": "Other"}],
                           "onRemove": [{"op": "remove", "path": "Other"}]}}
        ]
    })
}

/// Two travel pictures, `a.jpg` in Vietnam and `b.jpg` in Laos (so both directories exist).
async fn seed_voyage(state: &AppState, user: Uuid) -> (Uuid, Uuid) {
    let a = seed_full_picture(
        state,
        user,
        "a.jpg",
        "image/jpeg",
        b"aa",
        "Era.2026.Vietnam",
    )
    .await;
    let b = seed_full_picture(state, user, "b.jpg", "image/jpeg", b"bb", "Era.2026.Laos").await;
    TagRepository::batch_assign(&state.db, user, &[a, b], &["Travel".to_string()])
        .await
        .unwrap();
    (a, b)
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn sibling_move_under_a_shared_query_fires_nothing_for_it(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let (a, _) = seed_voyage(&state, user).await;
    let h = make_hierarchy(&state.db, user, voyage_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.move_(
        &seg(&["Voyage", "2026", "Vietnam", "a.jpg"]),
        &seg(&["Voyage", "2026", "Laos", "a.jpg"]),
    )
    .await
    .unwrap();
    assert_eq!(
        tags_of(&state.db, user, a).await,
        ["Era.2026.Laos", "Travel"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn move_out_of_the_subtree_fires_the_whole_chain(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let (a, _) = seed_voyage(&state, user).await;
    let h = make_hierarchy(&state.db, user, voyage_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.move_(
        &seg(&["Voyage", "2026", "Vietnam", "a.jpg"]),
        &seg(&["Other", "a.jpg"]),
    )
    .await
    .unwrap();
    assert_eq!(tags_of(&state.db, user, a).await, ["Archived", "Other"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn put_enters_every_node_of_the_chain(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_voyage(&state, user).await;
    let h = make_hierarchy(&state.db, user, voyage_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    assert!(
        put(
            &vfs,
            &["Voyage", "2026", "Vietnam", "c.jpg"],
            b"cc",
            Some("image/jpeg")
        )
        .await
        .unwrap()
    );
    let c = pic_by_hash(&state.db, user, b"cc").await;
    assert_eq!(
        tags_of(&state.db, user, c.id).await,
        ["Era.2026.Vietnam", "Travel"]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn single_branch_delete_is_deepest_only(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let (a, _) = seed_voyage(&state, user).await;
    let h = make_hierarchy(&state.db, user, voyage_config("singleBranch")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.delete(&seg(&["Voyage", "2026", "Vietnam", "a.jpg"]))
        .await
        .unwrap();
    assert_eq!(tags_of(&state.db, user, a).await, ["Travel"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn full_delete_mutates_no_tags(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let (a, _) = seed_voyage(&state, user).await;
    let h = make_hierarchy(&state.db, user, voyage_config("fullDelete")).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    vfs.delete(&seg(&["Voyage", "2026", "Vietnam", "a.jpg"]))
        .await
        .unwrap();
    assert_eq!(
        raw_tags_of(&state.db, a).await,
        ["Era.2026.Vietnam", "Travel"]
    );
    let row = PictureRepository::find_by_id(&state.db, a)
        .await
        .unwrap()
        .unwrap();
    assert!(row.deleted_at.is_some());
}

fn inbox_config(trashed_duplicate: Option<&str>) -> serde_json::Value {
    let mut node = serde_json::json!({"id": "d", "kind": "drop", "name": "Inbox",
                                      "onAdd": [{"op": "assign", "path": "Inbox"}]});
    if let Some(td) = trashed_duplicate {
        node["trashedDuplicate"] = serde_json::json!(td);
    }
    serde_json::json!({"nodes": [node]})
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn trashed_duplicate_ignore_leaves_the_delete_standing(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let trashed = seed_full_picture(&state, user, "x.jpg", "image/jpeg", b"xx", "Photos").await;
    PictureRepository::set_deleted(&state.db, user, trashed, true)
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, inbox_config(Some("ignore"))).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    assert!(
        put(&vfs, &["Inbox", "x.jpg"], b"xx", Some("image/jpeg"))
            .await
            .unwrap()
    );
    let row = PictureRepository::find_by_id(&state.db, trashed)
        .await
        .unwrap()
        .unwrap();
    assert!(row.deleted_at.is_some(), "the delete stands");
    assert_eq!(
        raw_tags_of(&state.db, trashed).await,
        ["Photos"],
        "no ops applied"
    );
    // Still listed for verification, so the client stops retrying (§7).
    let listed = vfs.list_dir(&seg(&["Inbox"])).await.unwrap();
    assert_eq!(
        listed.iter().map(|e| e.picture_id).collect::<Vec<_>>(),
        [Some(trashed)]
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn trashed_duplicate_inherits_restore_from_the_root(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let trashed = seed_full_picture(&state, user, "x.jpg", "image/jpeg", b"xx", "Photos").await;
    PictureRepository::set_deleted(&state.db, user, trashed, true)
        .await
        .unwrap();
    let h = make_hierarchy(&state.db, user, inbox_config(None)).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    put(&vfs, &["Inbox", "x.jpg"], b"xx", Some("image/jpeg"))
        .await
        .unwrap();
    let row = PictureRepository::find_by_id(&state.db, trashed)
        .await
        .unwrap()
        .unwrap();
    assert!(row.deleted_at.is_none(), "restore and tag, or do neither");
    assert_eq!(tags_of(&state.db, user, trashed).await, ["Inbox", "Photos"]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn drop_lists_recent_uploads_for_verification(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let h = make_hierarchy(&state.db, user, inbox_config(Some("ignore"))).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    assert!(
        put(&vfs, &["Inbox", "IMG_1.jpg"], b"one", Some("image/jpeg"))
            .await
            .unwrap()
    );
    let first = pic_by_hash(&state.db, user, b"one").await;
    let listed = vfs.list_dir(&seg(&["Inbox"])).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "IMG_1.jpg");
    assert_eq!(listed[0].picture_id, Some(first.id));
    assert_eq!(
        vfs.stat(&seg(&["Inbox", "IMG_1.jpg"])).await.unwrap().size,
        3
    );
    match vfs.read_file(&seg(&["Inbox", "IMG_1.jpg"])).await.unwrap() {
        ReadTarget::Object { object, .. } => assert_eq!(bytes_of(object.body).await, b"one"),
        ReadTarget::Redirect(_) => panic!("expected proxied bytes"),
    }

    // A same-named upload with other bytes is a new photo, not an overwrite.
    assert!(
        put(&vfs, &["Inbox", "IMG_1.jpg"], b"two", Some("image/jpeg"))
            .await
            .unwrap()
    );
    let second = pic_by_hash(&state.db, user, b"two").await;
    assert_ne!(first.id, second.id);
    let listed = vfs.list_dir(&seg(&["Inbox"])).await.unwrap();
    assert_eq!(
        listed.iter().map(|e| e.picture_id).collect::<Vec<_>>(),
        [Some(second.id)]
    );

    // A delete acts on the picture and drops the entry.
    vfs.delete(&seg(&["Inbox", "IMG_1.jpg"])).await.unwrap();
    assert!(vfs.list_dir(&seg(&["Inbox"])).await.unwrap().is_empty());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn drop_verification_window_zero_lists_nothing(db: PgPool) {
    let cfg = archypix_back::infra::settings::test_settings_with(&[(
        "WEBDAV_DROP_VERIFY_WINDOW_SECS",
        "0",
    )]);
    let cache: Arc<dyn archypix_back::infra::redis::Cache> = Arc::new(common::InMemoryCache::new());
    let state = common::test_app_state_with_storage(db, &cfg, cache, Arc::new(MockStorage::new()));
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let h = make_hierarchy(&state.db, user, inbox_config(None)).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    put(&vfs, &["Inbox", "IMG_1.jpg"], b"one", Some("image/jpeg"))
        .await
        .unwrap();
    assert!(vfs.list_dir(&seg(&["Inbox"])).await.unwrap().is_empty());
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn min_depth_projection_writes_into_real_tags(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"aa", "Era.2025.Japan").await;
    let h = make_hierarchy(
        &state.db,
        user,
        serde_json::json!({"nodes": [{"id": "m", "kind": "mirror", "tagRoot": "Era", "minDepth": 2}]}),
    )
    .await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let root = vfs.list_dir(&[]).await.unwrap();
    assert_eq!(
        root.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["Japan"]
    );
    put(&vfs, &["Japan", "b.jpg"], b"bb", Some("image/jpeg"))
        .await
        .unwrap();
    let b = pic_by_hash(&state.db, user, b"bb").await;
    assert_eq!(tags_of(&state.db, user, b.id).await, ["Era.2025.Japan"]);

    // Below the projected level a new directory extends the real tag; at it there is none to map to.
    vfs.mkcol(&seg(&["Japan", "Kyoto"])).await.unwrap();
    assert!(matches!(
        vfs.mkcol(&seg(&["Peru"])).await,
        Err(AppError::Forbidden(_))
    ));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn foreign_include_assigns_its_arm_and_prunes_empty_dirs(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let trip =
        seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"aa", "Era.2025.Japan").await;
    TagRepository::batch_assign(&state.db, user, &[trip], &["Travel".to_string()])
        .await
        .unwrap();
    seed_full_picture(&state, user, "h.jpg", "image/jpeg", b"hh", "Era.2026.Home").await;
    let h = make_hierarchy(
        &state.db,
        user,
        serde_json::json!({"nodes": [{"id": "m", "kind": "mirror", "tagRoot": "Era", "include": ["Travel"]}]}),
    )
    .await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();

    let root = vfs.list_dir(&[]).await.unwrap();
    assert_eq!(
        root.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["2025"],
        "§5.3"
    );
    put(&vfs, &["2025", "Japan", "b.jpg"], b"bb", Some("image/jpeg"))
        .await
        .unwrap();
    let b = pic_by_hash(&state.db, user, b"bb").await;
    assert_eq!(
        tags_of(&state.db, user, b.id).await,
        ["Era.2025.Japan", "Travel"]
    );
}

// ── Grouping trees (feature 40 §10.3) ──────────────────────────────────────────

/// WebDAV over a primary concepts tree: deleting a grouping file records a rejection, the
/// `unmatched` bucket is 409 on DELETE but leaves through a MOVE into a group.
#[sqlx::test(migrator = "MIGRATOR")]
async fn webdav_removal_under_a_grouping_tree(db: PgPool) {
    let (state, _storage) = state_with_storage(db);
    let db = &state.db;
    let user = common::seed_user(db, "alice", "pw").await;
    let (model, _) =
        common::seed_concepts_tree(db, user, "Kinds", &["Screenshot"], Some("Other")).await;
    let shot = seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"shot", "Misc").await;
    let other = seed_full_picture(&state, user, "b.jpg", "image/jpeg", b"other", "Misc").await;
    for (pic, bytes, prompt) in [(shot, &b"shot"[..], "screenshot"), (other, b"other", "noise")] {
        let hash = archypix_common::hash::hash_bytes(&bytes.to_vec()).unwrap();
        common::record_embedding(db, pic, &hash, common::text_vector(prompt)).await;
    }
    common::run_pipeline(db, user).await;
    assert!(tags_of(db, user, shot).await.contains(&"Kinds.Screenshot".to_string()));
    assert!(tags_of(db, user, other).await.contains(&"Kinds.Other".to_string()));

    let cfg = serde_json::json!({"safeDeleteMode": "singleBranch", "nodes": [
        {"id": "n1", "kind": "mirror", "name": "Kinds", "tagRoot": "Kinds", "keepDir": true}]});
    let h = make_hierarchy(db, user, cfg).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    assert!(matches!(
        vfs.delete(&seg(&["Kinds", "Other", "b.jpg"])).await,
        Err(AppError::Conflict(_))
    ));
    vfs.delete(&seg(&["Kinds", "Screenshot", "a.jpg"])).await.unwrap();
    assert!(!tags_of(db, user, shot).await.iter().any(|t| t.starts_with("Kinds")));
    let rejections: i64 = sqlx::query_scalar("SELECT count(*) FROM rejections WHERE model_id = $1")
        .bind(model)
        .fetch_one(db)
        .await
        .unwrap();
    assert_eq!(rejections, 1);

    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    vfs.move_(&seg(&["Kinds", "Other", "b.jpg"]), &seg(&["Kinds", "Screenshot", "b.jpg"]))
        .await
        .unwrap();
    common::run_pipeline(db, user).await;
    let tags = tags_of(db, user, other).await;
    assert!(tags.contains(&"Kinds.Screenshot".to_string()) && !tags.contains(&"Kinds.Other".to_string()));
}

// ── People over WebDAV (feature 40 §10.6 W1–W6) ───────────────────────────────

/// Record eligible `faces` on a `seed_full_picture` row (its key is `{file_hash}:1`).
async fn record_faces(db: &PgPool, pic: Uuid, bytes: &[u8], faces: &[Vec<f32>]) {
    let hash = archypix_common::hash::hash_bytes(&bytes.to_vec()).unwrap();
    common::record_analysis_for(
        db,
        pic,
        &format!("{hash}:1"),
        common::text_vector("x"),
        faces,
    )
    .await;
}

async fn face_person(state: &AppState, user: Uuid, pic: Uuid, face: usize) -> Option<String> {
    let text = Arc::new(archypix_back::services::ml::text::TextEncoder::stub());
    archypix_back::services::grouping::faces::picture_faces(&state.db, &text, user, pic)
        .await
        .unwrap()
        .faces[face]
        .person
        .as_ref()
        .map(|p| p.slug.clone())
}

/// W1–W6: a WebDAV mirror over `People` and a `Family` static node with one mirror per person.
#[sqlx::test(migrator = "MIGRATOR")]
async fn webdav_people_transitions(db: PgPool) {
    use archypix_back::domain::grouping::people::{PersonData, Prototype};
    use archypix_back::repository::grouping::GroupingRepository;
    use archypix_back::services::grouping::{board, refresh::refresh_model};
    let (state, _storage) = state_with_storage(db);
    let db = &state.db;
    let user = common::seed_user(db, "alice", "pw").await;
    let model = board::people_model(db, user).await.unwrap().id;
    common::seed_grouping_tree(db, user, model, "People", serde_json::json!({}))
        .await
        .unwrap();
    let data = PersonData {
        prototypes: vec![Prototype {
            face: Uuid::new_v4(),
            vector: common::face_vector(&[(0, 1.0)]),
        }],
        ..Default::default()
    };
    GroupingRepository::create_group(
        db,
        model,
        "Alice",
        None,
        &serde_json::to_value(data).unwrap(),
    )
    .await
    .unwrap();
    let alice_face = || common::face_vector(&[(0, 0.95), (300, 0.31)]);
    let stranger = |a: usize| common::face_vector(&[(a, 1.0)]);
    let settle = || async {
        common::run_pipeline(db, user).await;
        let text = Arc::new(archypix_back::services::ml::text::TextEncoder::stub());
        refresh_model(db, &text, model, None).await.unwrap();
        common::run_pipeline(db, user).await;
    };
    let w1 = seed_full_picture(&state, user, "w1.jpg", "image/jpeg", b"w1", "Misc").await;
    // w1 and w3 are distinct from w6: Bob's and Dan's prototypes come from them.
    let w1_face = common::face_vector(&[(0, 0.8), (301, 0.6)]);
    record_faces(db, w1, b"w1", &[w1_face, stranger(100)]).await;
    let w2 = seed_full_picture(&state, user, "w2.jpg", "image/jpeg", b"w2", "Misc").await;
    record_faces(db, w2, b"w2", &[stranger(101)]).await;
    let w3 = seed_full_picture(&state, user, "w3.jpg", "image/jpeg", b"w3", "Misc").await;
    record_faces(db, w3, b"w3", &[common::face_vector(&[(0, 0.85), (302, 0.53)])]).await;
    let w6 = seed_full_picture(&state, user, "w6.jpg", "image/jpeg", b"w6", "Misc").await;
    record_faces(db, w6, b"w6", &[alice_face(), stranger(102)]).await;
    settle().await;
    assert!(
        tags_of(db, user, w2)
            .await
            .contains(&"People.Unknown".to_string())
    );

    let cfg = serde_json::json!({"safeDeleteMode": "singleBranch", "nodes": [
        {"id": "p", "kind": "mirror", "name": "People", "tagRoot": "People", "keepDir": true},
        {"id": "f", "kind": "static", "name": "Family", "children": [
            {"id": "fa", "kind": "mirror", "name": "Alice", "tagRoot": "People.Alice", "keepDir": true},
            {"id": "fb", "kind": "mirror", "name": "Bob", "tagRoot": "People.Bob", "keepDir": true}]}]});
    let h = make_hierarchy(db, user, cfg).await;
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    // W4: the bucket is not deletable.
    assert!(matches!(
        vfs.delete(&seg(&["People", "Unknown", "w2.jpg"])).await,
        Err(AppError::Conflict(_))
    ));
    // W1: the orphaned face goes to the new person; W2: as P7; W3: a copy acts as a move.
    vfs.move_(
        &seg(&["People", "Alice", "w1.jpg"]),
        &seg(&["People", "Bob", "w1.jpg"]),
    )
    .await
    .unwrap();
    vfs.move_(
        &seg(&["People", "Unknown", "w2.jpg"]),
        &seg(&["People", "Carol", "w2.jpg"]),
    )
    .await
    .unwrap();
    vfs.copy(
        &seg(&["People", "Alice", "w3.jpg"]),
        &seg(&["People", "Dan", "w3.jpg"]),
    )
    .await
    .unwrap();
    settle().await;
    assert_eq!(
        face_person(&state, user, w1, 0).await.as_deref(),
        Some("Bob"),
        "W1"
    );
    assert!(
        !tags_of(db, user, w1)
            .await
            .contains(&"People.Alice".to_string())
    );
    assert_eq!(
        face_person(&state, user, w2, 0).await.as_deref(),
        Some("Carol"),
        "W2"
    );
    assert!(
        !tags_of(db, user, w2)
            .await
            .contains(&"People.Unknown".to_string())
    );
    assert_eq!(
        face_person(&state, user, w3, 0).await.as_deref(),
        Some("Dan"),
        "W3"
    );
    assert!(
        !tags_of(db, user, w3)
            .await
            .contains(&"People.Alice".to_string())
    );
    // W6: the Family folders are `People.*` tags (Bob is known now).
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    vfs.move_(
        &seg(&["Family", "Alice", "w6.jpg"]),
        &seg(&["Family", "Bob", "w6.jpg"]),
    )
    .await
    .unwrap();
    settle().await;
    assert_eq!(
        face_person(&state, user, w6, 0).await.as_deref(),
        Some("Bob"),
        "W6"
    );

    // W5: a PUT into a person's folder is a manual tag; once analysed, the face is solved.
    let vfs = Vfs::load(&state, user, h, false).await.unwrap();
    put(
        &vfs,
        &["People", "Frank", "w5.jpg"],
        b"w5",
        Some("image/jpeg"),
    )
    .await
    .unwrap();
    let w5 = pic_by_hash(db, user, b"w5").await.id;
    assert!(
        tags_of(db, user, w5)
            .await
            .contains(&"People.Frank".to_string())
    );
    record_faces(db, w5, b"w5", &[stranger(103)]).await;
    settle().await;
    assert_eq!(
        face_person(&state, user, w5, 0).await.as_deref(),
        Some("Frank"),
        "W5"
    );
}

async fn bytes_of(body: axum::body::Body) -> Vec<u8> {
    axum::body::to_bytes(body, 1 << 20).await.unwrap().to_vec()
}

// ── Over HTTP: credentials, sidecars and scratch files ─────────────────────────

/// Every change to a mount's access holds for the very next request.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_revoked_mount_is_refused_at_once(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let user = common::seed_user(&db, "alice", "pw").await;
    let h = make_hierarchy(&db, user, mirror_config("singleBranch")).await;
    let set_enabled = async |on: bool| {
        sqlx::query("UPDATE hierarchies SET enabled = $2 WHERE id = $1")
            .bind(h).bind(on).execute(&db).await.unwrap();
    };

    let old = Mount::open(&state, user, h).await;
    assert_eq!(old.status("PROPFIND", "", b"").await, 207);
    set_enabled(false).await;
    assert_eq!(old.status("PROPFIND", "", b"").await, 401);
    set_enabled(true).await;
    assert_eq!(old.status("PROPFIND", "", b"").await, 207);

    hierarchy::regenerate_webdav_token(&db, &state.settings, user, h).await.unwrap();
    assert_eq!(old.status("PROPFIND", "", b"").await, 401);
    let new = Mount::open(&state, user, h).await;
    assert_eq!(new.status("PROPFIND", "", b"").await, 207);

    // After a change of JWT_SECRET the stored token is unreadable: refused, then replaced.
    let secret = "another_secret_long_enough_for_hmac_sha256";
    let cfg = archypix_back::infra::settings::test_settings_with(&[("JWT_SECRET", secret)]);
    let changed = common::test_app_state(db.clone(), &cfg);
    let mut kept = Mount::open(&state, user, h).await;
    kept.app = archypix_back::api::routes(cfg.clone()).with_state(changed.clone());
    assert_eq!(kept.status("PROPFIND", "", b"").await, 401);
    let new = Mount::open(&changed, user, h).await;
    assert_eq!(new.status("PROPFIND", "", b"").await, 207);

    sqlx::query("DELETE FROM users WHERE id = $1").bind(user).execute(&db).await.unwrap();
    assert_eq!(new.status("PROPFIND", "", b"").await, 401);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn sidecars_are_kept_up_to_a_small_size(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let user = common::seed_user(&db, "alice", "pw").await;
    let h = make_hierarchy(&db, user, mirror_config("singleBranch")).await;
    let mount = Mount::open(&state, user, h).await;
    let max = archypix_back::services::vfs::SIDECAR_MAX_BYTES;

    assert_eq!(mount.status("PUT", "._a.jpg", &vec![7; max]).await, 201);
    let kept = mount.send("GET", "._a.jpg", vec![]).await;
    assert_eq!(kept.headers()["content-length"], max.to_string());
    assert_eq!(mount.status("PUT", "._b.jpg", &vec![7; max + 1]).await, 201);
    assert_eq!(mount.status("GET", "._b.jpg", b"").await, 404);
}

/// Scratch files count against the quota while they exist, the first excepted so that an application
/// can still save over a picture.
#[sqlx::test(migrator = "MIGRATOR")]
async fn scratch_files_are_held_to_the_quota(db: PgPool) {
    let (state, storage) = state_with_storage(db.clone());
    let user = common::seed_user(&db, "alice", "pw").await;
    let h = make_hierarchy(&db, user, mirror_config("singleBranch")).await;
    let photo =
        seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"0123456789", "Photos").await;
    UserStorageRepository::set_quota(&db, user, Some(12)).await.unwrap();
    let mount = Mount::open(&state, user, h).await;
    let staged = || storage.count(&state.settings.get(keys::S3_BUCKET_STAGING));

    assert_eq!(mount.status("PUT", "Photos/a.jpg.tmp", b"abcdefghij").await, 201);
    assert_eq!(mount.status("PUT", "Photos/a.jpg.tmp", b"ABCDEFGHIJ").await, 201, "rewritten");
    assert_eq!(staged(), 1);
    assert_eq!(mount.status("PUT", "Photos/b.jpg.tmp", b"0123").await, 507);
    assert_eq!(staged(), 1);
    // The save completes: the staged bytes do not count twice.
    assert_eq!(mount.status("MOVE", "Photos/a.jpg.tmp", b"").await, 204);
    let at = s3::picture(&state.settings, Kind::Original, user, photo);
    assert_eq!(storage.at(&at).unwrap(), b"ABCDEFGHIJ");
    assert_eq!(staged(), 0);
    // The space is free again.
    assert_eq!(mount.status("PUT", "Photos/b.jpg.tmp", b"0123").await, 201);
    assert_eq!(mount.status("DELETE", "Photos/b.jpg.tmp", b"").await, 204);
    assert_eq!(mount.status("PUT", "Photos/c.jpg.tmp", b"0123").await, 201);
}

const EXPECTED: &str = "X-Expected-Entity-Length";
const TOTAL: &str = "OC-Total-Length";

/// A PUT is stored only once all the bytes its client announced are there.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_incomplete_put_is_refused(db: PgPool) {
    let (state, storage) = state_with_storage(db.clone());
    let user = common::seed_user(&db, "alice", "pw").await;
    let h = make_hierarchy(&db, user, mirror_config("singleBranch")).await;
    seed_full_picture(&state, user, "kept.jpg", "image/jpeg", b"kept", "Photos").await;
    let mount = Mount::open(&state, user, h).await;
    let staged = || storage.count(&state.settings.get(keys::S3_BUCKET_STAGING));
    let put = async |path: &str, headers: &[(&str, &str)], body: &[u8]| {
        mount.send_with("PUT", path, headers, body.to_vec()).await.status().as_u16()
    };

    for path in ["Photos/a.jpg", "Photos/a.jpg.tmp", "Photos/._a.jpg", "Photos/New/a.jpg"] {
        for headers in [
            &[(EXPECTED, "10")][..],
            &[(TOTAL, "10")],
            &[(EXPECTED, "9"), (TOTAL, "10")],
            &[("Content-Range", "bytes 0-8/10")],
            &[("Content-Range", "bytes 0-8/9"), (EXPECTED, "9")],
        ] {
            assert_eq!(put(path, headers, b"123456789").await, 400, "{path} {headers:?}");
        }
        // A copy that stopped before its first byte.
        assert_eq!(put(path, &[(EXPECTED, "10")], b"").await, 400, "{path}");
    }
    assert_eq!((count_pictures(&state, user).await, staged()), (1, 0));
    for path in ["Photos/a.jpg.tmp", "Photos/._a.jpg"] {
        assert_eq!(mount.status("GET", path, b"").await, 404, "{path}");
    }
    let refused = mount.send_with("PUT", "Photos/a.jpg", &[(TOTAL, "10")], b"123".to_vec()).await;
    let text = String::from_utf8(bytes_of(refused.into_body()).await).unwrap();
    assert!(text.contains("3 bytes received, 10 announced"), "{text}");

    // Exact, longer (the announced length is a hint), unreadable or absent lengths.
    let accepted: [&[(&str, &str)]; 7] = [
        &[(EXPECTED, "9")],
        &[(TOTAL, "9")],
        &[(EXPECTED, "4")],
        &[(EXPECTED, "ten")],
        &[(TOTAL, "-1")],
        &[(EXPECTED, "")],
        &[],
    ];
    for (i, headers) in accepted.into_iter().enumerate() {
        let body = format!("picture {i}");
        for name in ["", "._"] {
            let path = format!("Photos/{name}{i}.jpg");
            assert_eq!(put(&path, headers, body.as_bytes()).await, 201, "{path} {headers:?}");
        }
        let sidecar = mount.send("GET", &format!("Photos/._{i}.jpg"), vec![]).await;
        assert_eq!(bytes_of(sidecar.into_body()).await, body.as_bytes());
        let id: Uuid = sqlx::query_scalar("SELECT id FROM pictures WHERE filename = $1")
            .bind(format!("{i}.jpg"))
            .fetch_one(&db)
            .await
            .unwrap();
        let at = s3::picture(&state.settings, Kind::Original, user, id);
        assert_eq!(storage.at(&at).unwrap(), body.as_bytes());
    }
    assert_eq!(count_pictures(&state, user).await, 8);
}

/// What a client leaves unfinished never takes the place of a picture.
#[sqlx::test(migrator = "MIGRATOR")]
async fn an_incomplete_put_leaves_the_picture_alone(db: PgPool) {
    let (state, storage) = state_with_storage(db.clone());
    let user = common::seed_user(&db, "alice", "pw").await;
    let h = make_hierarchy(&db, user, mirror_config("singleBranch")).await;
    let photo =
        seed_full_picture(&state, user, "a.jpg", "image/jpeg", b"0123456789", "Photos").await;
    let mount = Mount::open(&state, user, h).await;
    let put = async |path: &str, headers: &[(&str, &str)], body: &[u8]| {
        mount.send_with("PUT", path, headers, body.to_vec()).await.status().as_u16()
    };
    let at = s3::picture(&state.settings, Kind::Original, user, photo);
    let snapshot = async || {
        let row: String = sqlx::query_scalar(
            "SELECT jsonb_build_array(to_jsonb(p), (SELECT jsonb_agg(to_jsonb(t) ORDER BY t.tag_path::text) FROM tags t
                                                    WHERE t.picture_id = p.id), (SELECT COUNT(*) FROM jobs))::text
             FROM pictures p WHERE p.id = $1",
        )
        .bind(photo)
        .fetch_one(&db)
        .await
        .unwrap();
        (row, storage.at(&at).unwrap())
    };
    let before = snapshot().await;

    assert_eq!(put("Photos/a.jpg", &[(EXPECTED, "12")], b"ABCDEFGHIJ").await, 400);
    assert_eq!(put("Photos/a.jpg", &[("Content-Range", "bytes 0-1/12")], b"AB").await, 400);
    assert_eq!(put("Photos/a.jpg", &[(EXPECTED, "12")], b"").await, 400);
    // Finder's placeholder announces nothing and is accepted, over a picture too.
    assert_eq!(put("Photos/a.jpg", &[], b"").await, 201);
    // The same bytes elsewhere, cut short of what was announced: not taken for a copy.
    assert_eq!(put("Photos/Other/b.jpg", &[(EXPECTED, "12")], b"0123456789").await, 400);
    // A safe-save: nothing was staged, so there is nothing to rename over the picture.
    assert_eq!(put("Photos/a.jpg.tmp", &[], b"").await, 201);
    assert_eq!(put("Photos/a.jpg.tmp", &[(EXPECTED, "12")], b"ABCDEFGHIJ").await, 400);
    assert_eq!(mount.status("MOVE", "Photos/a.jpg.tmp", b"").await, 404);
    assert_eq!(snapshot().await, before);

    // The next attempt, as Finder makes it, and a complete safe-save.
    assert_eq!(put("Photos/a.jpg", &[], b"").await, 201);
    assert_eq!(put("Photos/a.jpg", &[(EXPECTED, "12")], b"ABCDEFGHIJKL").await, 204);
    assert_eq!(storage.at(&at).unwrap(), b"ABCDEFGHIJKL");
    assert_eq!(put("Photos/a.jpg.tmp", &[(EXPECTED, "5")], b"saved").await, 201);
    assert_eq!(mount.status("MOVE", "Photos/a.jpg.tmp", b"").await, 204);
    assert_eq!(storage.at(&at).unwrap(), b"saved");
}
