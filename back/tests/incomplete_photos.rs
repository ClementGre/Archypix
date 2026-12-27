//! JPEG originals possibly cut short before their upload (feature 45): the flag, the filter, the admin's
//! scan and the WebDAV guard.

mod common;

use archypix_back::clients::federation::models::AnnouncedPicture;
use archypix_back::domain::picture::Picture;
use archypix_back::domain::user_settings::{UserSettingsPatch, VersioningMode};
use archypix_back::infra::s3::{self, Kind};
use archypix_back::infra::settings::test_settings_with;
use archypix_back::repository::incomplete_scan::IncompleteScanRepository as Scan;
use archypix_back::repository::picture::PictureRepository;
use archypix_back::repository::user_settings::UserSettingsRepository;
use archypix_back::routines::incomplete_scan::IncompleteScanRoutine;
use archypix_back::routines::{Routine, RoutineHandle};
use archypix_back::services::jobs::enqueue_thumbnail_job;
use archypix_back::state::AppState;
use archypix_common::hash::hash_bytes;
use common::federation::{admin_jwt, user_jwt};
use common::{Api, MockStorage, Mount, make_hierarchy, mirror_config, seed_full_picture, state_with_storage};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::watch;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A JPEG of `len` bytes of image data; `seed` tells two of them apart.
fn jpeg(seed: u8, len: usize) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 0, 9, 0, 9, 1, 1, 0x11, 0];
    v.extend([0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0]);
    v.extend((0..len).map(|i| (i * 31 % 200) as u8 + seed));
    v.extend([0xFF, 0xD9]);
    v
}

/// The first bytes of [`jpeg`].
fn cut(seed: u8) -> Vec<u8> {
    jpeg(seed, 500)[..300].to_vec()
}

/// A Samsung panorama: no end marker, the image data running into the trailer.
fn panorama(seed: u8, len: usize) -> Vec<u8> {
    let mut v = jpeg(seed, len);
    v.truncate(v.len() - 2);
    // What a real one holds may look like markers.
    v.extend([0xFF, 0xE1, 0xFF, 0xF0]);
    for word in [*b"SEFH", 101u32.to_le_bytes(), [1, 0, 0, 0], [0, 0, 1, 10], [4, 0, 0, 0], [4, 0, 0, 0]] {
        v.extend(word);
    }
    v.extend(24u32.to_le_bytes());
    v.extend(b"SEFT");
    v
}

async fn row(db: &PgPool, id: Uuid) -> Picture {
    PictureRepository::find_by_id(db, id).await.unwrap().unwrap()
}

/// Alice, with one photo in `Photos` flagged `flag`.
async fn alice_with(state: &AppState, bytes: &[u8], flag: Option<bool>) -> (Uuid, Uuid) {
    let user = common::seed_user(&state.db, "alice", "pw").await;
    let pic = seed_full_picture(state, user, "a.jpg", "image/jpeg", bytes, "Photos").await;
    PictureRepository::set_file_incomplete(&state.db, pic, flag).await.unwrap();
    (user, pic)
}

/// Claim the next `job_type` job and answer it with `product`.
async fn work(state: &AppState, job_type: &str, product: Value) {
    let worker = Api::on(state.clone(), common::worker_token(&state.settings));
    let uri = format!("/api/worker/jobs/next?types={job_type}");
    let (_, job) = worker.request("GET", &uri, None).await;
    let mut body = json!({ "claim_token": job["claim_token"], "outcome": "done", "job": job_type });
    body.as_object_mut().unwrap().extend(product.as_object().unwrap().clone());
    let uri = format!("/api/worker/jobs/{}/respond", job["job_id"].as_str().unwrap());
    assert_eq!(worker.request("POST", &uri, Some(body)).await.0, 204);
}

// ── The flag ──────────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_worker_reports_the_flag(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let (user, pic) = alice_with(&state, &cut(1), None).await;
    let extract = async |key: &str, reported: Option<bool>, exif: Value| {
        enqueue_thumbnail_job(&db, user, pic, true, Some(key)).await.unwrap();
        let mut product = json!({ "file_hash": "h", "exif": exif });
        if let Some(reported) = reported {
            product["file_incomplete"] = json!(reported);
        }
        work(&state, "gen_thumbnail", product).await;
        row(&db, pic).await.file_incomplete
    };
    let read = json!({ "extracted": {} });
    assert_eq!(extract("1", Some(true), read.clone()).await, Some(true));
    assert_eq!(extract("2", Some(false), read.clone()).await, Some(false));
    // Whatever else could be read of the file.
    assert_eq!(extract("3", Some(true), json!("failed")).await, Some(true));
    // Undecided, or an older worker, whose reply lacks the field.
    assert_eq!(extract("4", None, read).await, None);
}

/// An edit gives a cut file a proper ending, not its missing part.
#[sqlx::test(migrator = "MIGRATOR")]
async fn other_jobs_keep_the_flag(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let (user, pic) = alice_with(&state, &cut(1), Some(true)).await;
    archypix_back::services::jobs::edit_pictures_exif(
        &db,
        state.cache.as_ref(),
        &RoutineHandle::disconnected(),
        user,
        &[pic],
        serde_json::from_value(json!({ "gps_lat": 1.0, "gps_lng": 2.0 })).unwrap(),
        Default::default(),
    )
    .await
    .unwrap();
    for (job_type, reported) in [("edit_picture", None), ("gen_thumbnail", Some(false))] {
        if job_type == "gen_thumbnail" {
            enqueue_thumbnail_job(&db, user, pic, false, None).await.unwrap();
        }
        let product = json!({ "file_hash": job_type, "file_incomplete": reported });
        work(&state, job_type, product).await;
        let row = row(&db, pic).await;
        assert_eq!((row.file_hash.as_deref(), row.file_incomplete), (Some(job_type), Some(true)));
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_copy_of_the_bytes_carries_the_flag(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let (user, pic) = alice_with(&state, &cut(1), Some(true)).await;
    let copy = archypix_back::services::pictures::copy_picture(
        &db,
        state.cache.as_ref(),
        state.storage.as_ref(),
        &state.settings,
        &state.federation,
        &state.routines.pipeline,
        user,
        "alice",
        pic,
    )
    .await
    .unwrap();
    work(&state, "gen_thumbnail", json!({ "file_hash": "h" })).await;
    let copy = row(&db, copy.id).await;
    assert_eq!((copy.file_hash.as_deref(), copy.file_incomplete), (Some("h"), Some(true)));
}

/// A verdict on unchanged bytes does not make the picture look edited, here or to its recipients.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_verdict_is_not_an_edit(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let (_, pic) = alice_with(&state, &cut(1), None).await;
    let before = row(&db, pic).await;
    Scan::record(&db, pic, before.file_hash.as_deref(), None, true).await.unwrap();
    let after = row(&db, pic).await;
    assert_eq!((after.file_incomplete, after.updated_at), (Some(true), before.updated_at));
    // New bytes are one, and unchecked.
    PictureRepository::set_file_hash(&db, pic, "new", None).await.unwrap();
    let after = row(&db, pic).await;
    assert_eq!(after.file_incomplete, None);
    assert!(after.updated_at > before.updated_at);
    // A verdict on the former bytes comes too late.
    Scan::record(&db, pic, before.file_hash.as_deref(), None, true).await.unwrap();
    assert_eq!(row(&db, pic).await.file_incomplete, None);
}

// ── Where it shows ────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_owner_can_list_incomplete_photos(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let (user, cut_one) = alice_with(&state, &cut(1), Some(true)).await;
    let mut others = vec![];
    for (i, flag) in [(2, Some(false)), (3, None)] {
        let id = seed_full_picture(&state, user, &format!("{i}.jpg"), "image/jpeg", &jpeg(i, 90), "Photos").await;
        PictureRepository::set_file_incomplete(&db, id, flag).await.unwrap();
        others.push((id, json!(flag)));
    }
    others.sort_by_key(|(id, _)| *id);
    let h = make_hierarchy(&db, user, mirror_config("singleBranch")).await;
    let api = Api::on(state.clone(), user_jwt(&state.settings, "alice", user));
    let list = async |uri: String| {
        let (status, body) = api.call("GET", uri, None).await;
        assert_eq!(status, 200, "{body}");
        let id = |i: &Value| i["id"].as_str().unwrap().parse::<Uuid>().unwrap();
        let items = body["items"].as_array().unwrap();
        let mut found: Vec<_> = items.iter().map(|i| (id(i), i["file_incomplete"].clone())).collect();
        found.sort_by_key(|(id, _)| *id);
        found
    };
    let flagged = vec![(cut_one, json!(true))];
    assert_eq!(list("/pictures?incomplete=present".into()).await, flagged);
    assert_eq!(list("/pictures?incomplete=missing".into()).await, others);
    assert_eq!(list("/pictures".into()).await.len(), 3);
    assert_eq!(list(format!("/hierarchies/{h}/browse?path=/Photos&incomplete=present")).await, flagged);

    let (_, detail) = api.call("GET", format!("/pictures/{cut_one}"), None).await;
    assert_eq!(detail["file_incomplete"], json!(true));

    let selection = json!({ "query": { "kind": "flat", "incomplete": "present" } });
    let selection = serde_json::from_value(selection).unwrap();
    let resolved = archypix_back::services::selection::resolve(&db, user, &selection).await.unwrap();
    let ids = PictureRepository::resolve_selection_ids(&db, user, &resolved).await.unwrap();
    assert_eq!(ids, vec![cut_one]);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn nobody_else_learns_of_it(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let (user, pic) = alice_with(&state, &cut(1), Some(true)).await;
    let picture = row(&db, pic).await;
    let announced = AnnouncedPicture::from_picture(&picture, Uuid::new_v4(), "alice", "test.com", None);
    assert!(!serde_json::to_string(&announced).unwrap().contains("incomplete"));

    let api = Api::on(state.clone(), user_jwt(&state.settings, "alice", user));
    let share = json!({ "tag_path": "Photos", "name": "Link", "allow_originals": true });
    let (status, share) = api.call("POST", "/shares/public".into(), Some(share)).await;
    assert!(status.is_success(), "{status} {share}");
    let base = format!("/api/public/shares/{}/pictures", share["token"].as_str().unwrap());
    // The filter is not one of a link's: it hides nothing, so tells nothing.
    for uri in [format!("{base}?incomplete=missing"), format!("{base}/{pic}")] {
        let (status, body) = api.request("GET", &uri, None).await;
        assert_eq!(status, 200, "{uri} {body}");
        assert!(body.to_string().contains(&pic.to_string()), "{body}");
        assert!(!body.to_string().contains("incomplete"), "{body}");
    }
}

// ── The scan ──────────────────────────────────────────────────────────────────

fn routine(state: &AppState) -> (IncompleteScanRoutine, watch::Sender<bool>) {
    let settings = test_settings_with(&[("INCOMPLETE_SCAN_PAUSE_MS", "0")]);
    let (stop, shutdown) = watch::channel(false);
    (IncompleteScanRoutine::new(state.db.clone(), state.storage.clone(), settings, shutdown), stop)
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_scan_checks_older_originals(db: PgPool) {
    let (state, storage) = state_with_storage(db.clone());
    let alice = common::seed_user(&db, "alice", "pw").await;
    let bob = common::seed_user(&db, "bob", "pw").await;
    let seed = async |user, name: &str, mime: &str, bytes: &[u8]| {
        seed_full_picture(&state, user, name, mime, bytes, "Photos").await
    };
    let large = seed(alice, "large.jpg", "image/jpeg", &jpeg(1, 500_000)).await;
    let cut_large = seed(alice, "cut.jpg", "image/jpeg", &jpeg(2, 500_000)[..400_000]).await;
    let cut_small = seed(bob, "small.jpg", "image/jpeg", &cut(3)).await;
    let not_jpeg = seed(bob, "text.jpg", "image/jpeg", b"text").await;
    let png = seed(bob, "a.png", "image/png", &cut(1)).await;
    let lost = seed(bob, "lost.jpg", "image/jpeg", &jpeg(1, 80)).await;
    let at = s3::picture(&state.settings, Kind::Original, bob, lost);
    state.storage.delete_object(&at.bucket, &at.key).await.unwrap();

    let uri = "/api/admin/pictures/incomplete-scan";
    let start = format!("{uri}/start");
    let user = Api::on(state.clone(), user_jwt(&state.settings, "alice", alice));
    assert_eq!(user.request("GET", uri, None).await.0, 401);
    assert_eq!(user.request("POST", &start, None).await.0, 401);
    let admin = Api::on(state.clone(), admin_jwt(&state.settings, "alice", alice));
    assert_eq!(admin.request("GET", uri, None).await.1["scan"], Value::Null);

    // Nothing runs before an admin asks for it.
    let (routine, _stop) = routine(&state);
    routine.run(()).await.unwrap();
    assert_eq!(row(&db, large).await.file_incomplete, None);

    let (_, started) = admin.request("POST", &start, None).await;
    assert_eq!(started["scan"]["status"], "running");
    let counts = |id, name, incomplete, unchecked| {
        json!({ "user_id": id, "username": name, "incomplete": incomplete, "unchecked": unchecked })
    };
    assert_eq!(started["users"], json!([counts(alice, "alice", 0, 2), counts(bob, "bob", 0, 3)]));
    routine.run(()).await.unwrap();

    for (id, flag) in [
        (large, Some(false)),
        (cut_large, Some(true)),
        (cut_small, Some(true)),
        (not_jpeg, None),
        (png, None),
        (lost, None),
    ] {
        assert_eq!(row(&db, id).await.file_incomplete, flag, "{id}");
    }
    // The large complete photo was not downloaded, and the lost one has no bytes to read.
    assert_eq!(storage.gets.load(Ordering::Relaxed), 3);

    let (_, report) = admin.request("GET", uri, None).await;
    let scan = &report["scan"];
    assert_eq!(scan["status"], "finished");
    assert!(scan["finished_at"].is_string());
    let totals = ["checked", "incomplete", "undecided", "failed"].map(|k| scan[k].as_i64().unwrap());
    assert_eq!(totals, [5, 2, 1, 1]);
    assert_eq!(report["users"], json!([counts(alice, "alice", 1, 0), counts(bob, "bob", 1, 2)]));
    assert!(!report.to_string().contains(".jpg"));

    // Another scan starts from zero, on what is left and what is marked.
    Scan::start(&db).await.unwrap();
    routine.run(()).await.unwrap();
    let scan = Scan::state(&db).await.unwrap().unwrap();
    assert_eq!((scan.checked, scan.incomplete, scan.undecided, scan.failed), (4, 2, 1, 1));
}

/// Marks that an older check put on Samsung panoramas go away with a new scan, and no others: an edit gave
/// a cut photo a proper ending, not its missing part.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_new_scan_clears_the_marks_of_panoramas(db: PgPool) {
    let (state, storage) = state_with_storage(db.clone());
    let user = common::seed_user(&db, "alice", "pw").await;
    let seed = async |name: &str, bytes: &[u8], flag| {
        let id = seed_full_picture(&state, user, name, "image/jpeg", bytes, "Photos").await;
        PictureRepository::set_file_incomplete(&db, id, flag).await.unwrap();
        id
    };
    let small = seed("small.jpg", &panorama(1, 500), Some(true)).await;
    let large = seed("large.jpg", &panorama(2, 500_000), Some(true)).await;
    let unchecked = seed("new.jpg", &panorama(3, 500_000), None).await;
    let edited = seed("edited.jpg", &jpeg(4, 500), Some(true)).await;
    let cut_one = seed("cut.jpg", &panorama(5, 500)[..530], Some(true)).await;
    let before = row(&db, small).await.updated_at;

    Scan::start(&db).await.unwrap();
    routine(&state).0.run(()).await.unwrap();
    for (id, flag) in [(small, false), (large, false), (unchecked, false), (edited, true), (cut_one, true)] {
        assert_eq!(row(&db, id).await.file_incomplete, Some(flag), "{id}");
    }
    assert_eq!(row(&db, small).await.updated_at, before);
    assert_eq!(storage.gets.load(Ordering::Relaxed), 0);
    let scan = Scan::state(&db).await.unwrap().unwrap();
    assert_eq!((scan.checked, scan.incomplete, scan.undecided, scan.failed), (5, 2, 0, 0));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn the_scan_stops_and_resumes(db: PgPool) {
    let (state, _) = state_with_storage(db.clone());
    let user = common::seed_user(&db, "alice", "pw").await;
    for i in 0..3 {
        // Undecided, so still on the list once visited.
        seed_full_picture(&state, user, &format!("{i}.jpg"), "image/jpeg", b"text", "Photos").await;
    }
    let progress = async || {
        let s = Scan::state(&db).await.unwrap().unwrap();
        (s.status, s.checked)
    };
    // Stopped while on its first photo: the run ends there, and another does nothing.
    Scan::start(&db).await.unwrap();
    let first = Scan::to_check(&db, None, 1).await.unwrap()[0].id;
    Scan::stop(&db).await.unwrap();
    assert!(!Scan::advance(&db, first, Some(None)).await.unwrap());
    routine(&state).0.run(()).await.unwrap();
    assert_eq!(progress().await, ("stopped".to_string(), 1));

    // Started again, then the server shuts down and restarts.
    Scan::start(&db).await.unwrap();
    let (interrupted, shutdown) = routine(&state);
    shutdown.send(true).unwrap();
    interrupted.run(()).await.unwrap();
    assert_eq!(progress().await, ("running".to_string(), 1));
    assert!(interrupted.run_on_startup());
    routine(&state).0.run(()).await.unwrap();
    assert_eq!(progress().await, ("finished".to_string(), 3));
}

// ── The WebDAV guard ──────────────────────────────────────────────────────────

struct Library {
    state: AppState,
    storage: Arc<MockStorage>,
    user: Uuid,
    pic: Uuid,
    mount: Mount,
}

/// Alice's mounted `Photos`, keeping every version, with `a.jpg` in it, not checked yet.
async fn library(db: PgPool, a_jpg: &[u8]) -> Library {
    let (state, storage) = state_with_storage(db);
    let (user, pic) = alice_with(&state, a_jpg, None).await;
    let patch = UserSettingsPatch { versioning_mode: Some(VersioningMode::FullVersioning), ..Default::default() };
    UserSettingsRepository::upsert(&state.db, user, &patch).await.unwrap();
    let h = make_hierarchy(&state.db, user, mirror_config("singleBranch")).await;
    let mount = Mount::open(&state, user, h).await;
    Library { state, storage, user, pic, mount }
}

impl Library {
    fn stored(&self) -> Vec<u8> {
        self.storage.at(&s3::picture(&self.state.settings, Kind::Original, self.user, self.pic)).unwrap()
    }

    /// Everything a refused write must leave alone, but the verdict on the current file.
    async fn snapshot(&self) -> String {
        let row = Picture { file_incomplete: None, ..row(&self.state.db, self.pic).await };
        let counts: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM pictures), (SELECT count(*) FROM jobs),
                    (SELECT count(*) FROM picture_versions), (SELECT count(*) FROM tags)",
        )
        .fetch_one(&self.state.db)
        .await
        .unwrap();
        format!("{row:?} {counts:?} {:?}", hash_bytes(&self.stored()))
    }
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_cut_photo_never_replaces_a_complete_one(db: PgPool) {
    let lib = library(db.clone(), &jpeg(1, 500)).await;
    let before = lib.snapshot().await;

    // Unchecked until now: it is checked, then kept.
    let reply = lib.mount.send("PUT", "Photos/a.jpg", cut(1)).await;
    assert_eq!(reply.status(), 400);
    let message = axum::body::to_bytes(reply.into_body(), 1 << 16).await.unwrap();
    assert!(String::from_utf8_lossy(&message).contains("possibly incomplete"));
    assert_eq!(row(&db, lib.pic).await.file_incomplete, Some(false));
    assert_eq!(lib.snapshot().await, before);

    // An atomic save: temporary file, then renamed over the photo.
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg.tmp", &cut(2)).await, 201);
    assert_eq!(lib.mount.status("MOVE", "Photos/a.jpg.tmp", b"").await, 400);
    assert_eq!(lib.snapshot().await, before);

    // Complete ones pass, by both ways.
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg", &jpeg(2, 500)).await, 204);
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg.tmp", &jpeg(3, 500)).await, 201);
    assert_eq!(lib.mount.status("MOVE", "Photos/a.jpg.tmp", b"").await, 204);
    assert_eq!(lib.stored(), jpeg(3, 500));
}

/// A sync client's cancelled download leaves a partial local file, which its next sync uploads in full,
/// announcing the length it really has: as a new file, or over the photo it came from.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_cancelled_download_sent_back_does_no_harm(db: PgPool) {
    let photo = jpeg(1, 500);
    let lib = library(db.clone(), &photo).await;
    let partial = photo[..300].to_vec();
    let length = partial.len().to_string();
    let send = async |path: &str| {
        let headers = [("OC-Total-Length", length.as_str()), ("X-Expected-Entity-Length", &length)];
        lib.mount.send_with("PUT", path, &headers, partial.clone()).await.status().as_u16()
    };
    assert_eq!(send("Photos/a.jpg").await, 400);
    assert_eq!(lib.stored(), photo);

    assert_eq!(send("Photos/b.jpg").await, 201);
    let hash = hash_bytes(&partial).unwrap();
    let new = PictureRepository::find_owned_by_hash(&db, lib.user, &hash, false).await.unwrap().unwrap();
    work(&lib.state, "gen_thumbnail", json!({ "file_hash": hash, "file_incomplete": true })).await;
    assert_eq!(row(&db, new.id).await.file_incomplete, Some(true));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_current_file_that_cannot_be_judged_is_kept(db: PgPool) {
    let lib = library(db, b"unknown").await;
    let before = lib.snapshot().await;
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg", &cut(1)).await, 400);
    assert_eq!(lib.snapshot().await, before);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_panorama_is_a_complete_photo(db: PgPool) {
    // Marked by an older check, it is still protected.
    let lib = library(db.clone(), &panorama(1, 500)).await;
    PictureRepository::set_file_incomplete(&db, lib.pic, Some(true)).await.unwrap();
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg", &cut(1)).await, 400);
    assert_eq!(row(&db, lib.pic).await.file_incomplete, Some(false));
    // And it can replace another photo, by both ways.
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg", &panorama(2, 500)).await, 204);
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg.tmp", &panorama(3, 500)).await, 201);
    assert_eq!(lib.mount.status("MOVE", "Photos/a.jpg.tmp", b"").await, 204);
    assert_eq!(lib.stored(), panorama(3, 500));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_cut_photo_can_be_replaced(db: PgPool) {
    let lib = library(db.clone(), &cut(1)).await;
    let flag = |flag| PictureRepository::set_file_incomplete(&db, lib.pic, flag);
    // By another cut one, whether or not the first was known to be.
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg", &cut(2)).await, 204);
    flag(Some(true)).await.unwrap();
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg", &cut(3)).await, 204);
    assert_eq!(lib.stored(), cut(3));
    // By the complete one, which clears the flag.
    flag(Some(true)).await.unwrap();
    assert_eq!(lib.mount.status("PUT", "Photos/a.jpg", &jpeg(1, 500)).await, 204);
    assert_eq!(row(&db, lib.pic).await.file_incomplete, None);
}
