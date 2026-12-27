//! Feature 27 (public shares) integration tests: coverage view, token/password gating, view-only
//! stripping, anonymous contribution (+ dedup-reject), and same-backend Subscribe + revoke cascade.

mod common;

use archypix_back::domain::auth::TokenType;
use archypix_back::domain::public_share::PublicShareStatus;
use archypix_back::domain::share::ShareStatus;
use archypix_back::infra::s3::Storage;
use archypix_back::infra::settings::{keys, test_settings_with};
use archypix_back::repository::picture::PictureRepository;
use archypix_back::repository::public_share::PublicShareRepository;
use archypix_back::repository::share::OutgoingShareRepository;
use archypix_back::services::pictures::{BatchUploadFile, PictureVariant};
use archypix_back::services::shares::public::{self, PublicShareInput};
use archypix_back::state::AppState;
use archypix_common::error::AppError;
use archypix_common::settings::Settings;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

fn settings() -> Arc<Settings> {
    test_settings_with(&[])
}

fn input(tag: &str, name: &str) -> PublicShareInput {
    PublicShareInput {
        tag_path: tag.to_string(),
        name: name.to_string(),
        message: None,
        password: None,
        expires_at: None,
        allow_originals: true,
        allow_upload: false,
        allow_share_back: false,
        conv_allow_exif_edit: false,
        conv_future: true,
        token: None,
    }
}

async fn create(
    state: &AppState,
    owner: Uuid,
    input: PublicShareInput,
) -> archypix_back::domain::public_share::PublicShare {
    public::create_public_share(&state.db, &state.settings, owner, input)
        .await
        .unwrap()
}

async fn post_json(
    app: &axum::Router,
    uri: &str,
    bearer: Option<&str>,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let mut req = Request::post(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .extension(common::local_peer());
    if let Some(b) = bearer {
        req = req.header(header::AUTHORIZATION, format!("Bearer {b}"));
    }
    let resp = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

// ── View ────────────────────────────────────────────────────────────────────────

async fn unlock_from(state: &AppState, ip: &str, token: &str, password: &str) -> Result<String, AppError> {
    let ip = ip.parse().unwrap();
    public::unlock(&state.db, &state.jwt, &state.settings, state.cache.as_ref(), ip, token, password).await
}

async fn unlock(state: &AppState, token: &str, password: &str) -> Result<String, AppError> {
    unlock_from(state, "203.0.113.9", token, password).await
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn coverage_view_lists_only_covered_pictures(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let in_cov = common::seed_picture_with_tag(&db, owner, "Photos.Travel.Alps").await;
    let _out = common::seed_picture_with_tag(&db, owner, "Photos.Other").await;

    let share = create(&state, owner, input("Photos.Travel", "Alps 2024")).await;

    let meta = public::public_meta(&db, &s, &share.token).await.unwrap();
    assert_eq!(meta.picture_count, 1);
    assert!(meta.owner_display.starts_with("@alice:"));

    let list = public::list_public_pictures(
        &db,
        state.cache.as_ref(),
        state.storage.as_ref(),
        &s,
        &state.federation,
        &share,
        1,
        50,
        PictureVariant::Medium,
    )
    .await
    .unwrap();
    let ids: Vec<Uuid> = list.items.iter().map(|i| i.id).collect();
    assert_eq!(ids, vec![in_cov], "only the covered picture is listed");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn unknown_and_revoked_tokens_are_404(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let share = create(&state, owner, input("Photos", "All")).await;

    assert!(matches!(
        public::public_meta(&db, &s, "nope").await,
        Err(AppError::NotFound)
    ));

    PublicShareRepository::revoke(&db, share.id, owner)
        .await
        .unwrap();
    assert!(matches!(
        public::public_meta(&db, &s, &share.token).await,
        Err(AppError::NotFound)
    ));
    let refreshed = PublicShareRepository::find_by_id(&db, share.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(refreshed.status, PublicShareStatus::Revoked);
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn password_gate_requires_valid_unlock_jwt(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let mut inp = input("Photos", "Locked");
    inp.password = Some("s3cret-link".to_string());
    let share = create(&state, owner, inp).await;

    // No bearer → Unauthorized.
    assert!(matches!(
        public::resolve_access(&db, &state.jwt, &s, &share.token, None).await,
        Err(AppError::Unauthorized(_))
    ));
    // Wrong password → Unauthorized.
    assert!(matches!(
        unlock(&state, &share.token, "wrong").await,
        Err(AppError::Unauthorized(_))
    ));
    // Correct password mints a JWT that unlocks access.
    let jwt = unlock(&state, &share.token, "s3cret-link")
        .await
        .unwrap();
    let claims = state.jwt.decode(&jwt, &s.get(keys::BACK_DOMAIN)).unwrap();
    assert_eq!(claims.token_type, TokenType::PublicShare);
    assert_eq!(claims.sub, share.id.to_string());
    assert!(
        public::resolve_access(&db, &state.jwt, &s, &share.token, Some(&jwt))
            .await
            .is_ok()
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn view_only_strips_captured_and_blocks_originals(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let pic = common::seed_picture_with_tag(&db, owner, "Photos.Travel").await;
    sqlx::query!(
        "UPDATE pictures SET captured_at = now() AT TIME ZONE 'utc' WHERE id = $1",
        pic
    )
    .execute(&db)
    .await
    .unwrap();

    let mut inp = input("Photos.Travel", "View only");
    inp.allow_originals = false; // ⇒ view-only gallery
    let share = create(&state, owner, inp).await;
    assert!(share.view_only());

    let list = public::list_public_pictures(
        &db,
        state.cache.as_ref(),
        state.storage.as_ref(),
        &s,
        &state.federation,
        &share,
        1,
        50,
        PictureVariant::Medium,
    )
    .await
    .unwrap();
    assert_eq!(list.items.len(), 1);
    assert!(
        list.items[0].captured_at.is_none(),
        "view-only strips captured_at"
    );

    // Original presign is forbidden on a view-only share.
    assert!(matches!(
        public::presign_public_picture(
            &db,
            state.cache.as_ref(),
            state.storage.as_ref(),
            &s,
            &state.federation,
            &share,
            pic,
            PictureVariant::Original,
        )
        .await,
        Err(AppError::Forbidden(_))
    ));
    // Nor does the listing hand them out as "thumbnails".
    assert!(matches!(
        public::list_public_pictures(
            &db,
            state.cache.as_ref(),
            state.storage.as_ref(),
            &s,
            &state.federation,
            &share,
            1,
            50,
            PictureVariant::Original,
        )
        .await,
        Err(AppError::Forbidden(_))
    ));
}

// ── Contribution ──────────────────────────────────────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn anonymous_contribution_lands_owned_tagged_and_credited(db: PgPool) {
    let s = settings();
    let storage = Arc::new(common::MockStorage::new());
    let cache: Arc<dyn archypix_back::infra::redis::Cache> = Arc::new(common::InMemoryCache::new());
    let state = common::test_app_state_with_storage(db.clone(), &s, cache, storage.clone());
    let owner = common::seed_user(&db, "alice", "pw").await;

    let mut inp = input("Photos.Album", "Drop your photos");
    inp.allow_upload = true;
    let share = create(&state, owner, inp).await;

    // Presign a fresh contribution slot.
    let files = vec![BatchUploadFile {
        filename: "beach.jpg".to_string(),
        file_hash: Some("hash-new".to_string()),
        size: 3,
    }];
    let slots = public::public_upload_batch(
        &db,
        state.cache.as_ref(),
        storage.as_ref(),
        &s,
        &state.routines.pipeline,
        &share,
        "1.2.3.4".parse().unwrap(),
        &files,
    )
    .await
    .unwrap();
    let pid = match &slots[0] {
        archypix_back::services::pictures::BatchUploadOutcome::New { picture_id, .. } => {
            *picture_id
        }
        _ => panic!("expected a fresh slot"),
    };

    // Simulate the client's S3 PUT into staging so complete finds the bytes.
    storage
        .put_object(
            &s.get(keys::S3_BUCKET_STAGING),
            &format!("staging/{owner}/{pid}"),
            vec![1, 2, 3],
            Some("image/jpeg"),
        )
        .await
        .unwrap();

    let meta = archypix_back::services::pictures::UploadMetadata {
        mime_type: Some("image/jpeg".to_string()),
        file_size: Some(3),
        file_hash: Some("hash-new".to_string()),
        width: Some(10),
        height: Some(10),
        exif_data: None,
        captured_at: None,
        original_file_created_at: None,
        initial_tags: None,
        upload_label: None,
        defer_pipeline: true,
    };
    let picture = public::public_complete_upload(
        &db,
        state.cache.as_ref(),
        storage.as_ref(),
        &s,
        &state.routines.pipeline,
        &share,
        pid,
        "Bob Contributor",
        meta,
    )
    .await
    .unwrap();

    assert!(
        picture.is_owned(),
        "contribution is owned by the album owner"
    );
    assert_eq!(picture.local_user_id, owner);
    assert_eq!(picture.creator.as_deref(), Some("#Bob Contributor"));
    // Tagged into the album.
    let tags: Vec<String> =
        sqlx::query_scalar("SELECT tag_path::text FROM tags WHERE picture_id = $1")
            .bind(picture.id)
            .fetch_all(&db)
            .await
            .unwrap();
    assert!(tags.iter().any(|t| t == "Photos.Album"));
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn contribution_dedup_rejects_hash_collision(db: PgPool) {
    let s = settings();
    let storage = Arc::new(common::MockStorage::new());
    let cache: Arc<dyn archypix_back::infra::redis::Cache> = Arc::new(common::InMemoryCache::new());
    let state = common::test_app_state_with_storage(db.clone(), &s, cache, storage.clone());
    let owner = common::seed_user(&db, "alice", "pw").await;

    // An existing owned picture with a known hash.
    let existing = common::seed_picture(&db, owner).await;
    PictureRepository::set_file_hash(&db, existing, "dup-hash", Some(100))
        .await
        .unwrap();

    let mut inp = input("Photos.Album", "Drop box");
    inp.allow_upload = true;
    let share = create(&state, owner, inp).await;

    let files = vec![BatchUploadFile {
        filename: "same.jpg".to_string(),
        file_hash: Some("dup-hash".to_string()),
        size: 100,
    }];
    let slots = public::public_upload_batch(
        &db,
        state.cache.as_ref(),
        storage.as_ref(),
        &s,
        &state.routines.pipeline,
        &share,
        "1.2.3.4".parse().unwrap(),
        &files,
    )
    .await
    .unwrap();
    assert!(
        matches!(
            slots[0],
            archypix_back::services::pictures::BatchUploadOutcome::Duplicate { .. }
        ),
        "a byte-dupe of the owner's picture is rejected, not stored"
    );
    // The existing picture must NOT be tagged into the album (no auto-tagging of dups).
    let tagged: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM tags WHERE picture_id = $1 AND tag_path <@ 'Photos.Album'::ltree)",
    )
        .bind(existing)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(
        !tagged,
        "dedup-reject must not tag the owner's existing picture into the album"
    );
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn upload_rejected_when_uploads_disabled(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let share = create(&state, owner, input("Photos", "No uploads")).await; // allow_upload = false

    let files = vec![BatchUploadFile {
        filename: "x.jpg".to_string(),
        file_hash: None,
        size: 1,
    }];
    assert!(matches!(
        public::public_upload_batch(
            &db,
            state.cache.as_ref(),
            state.storage.as_ref(),
            &s,
            &state.routines.pipeline,
            &share,
            "1.2.3.4".parse().unwrap(),
            &files,
        )
        .await,
        Err(AppError::Forbidden(_))
    ));
}

// ── Convert (same-backend Subscribe) + revocation ───────────────────────────────

#[sqlx::test(migrator = "MIGRATOR")]
async fn subscribe_same_backend_mints_derived_share(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let visitor = common::seed_user(&db, "bob", "pw").await;
    common::seed_picture_with_tag(&db, owner, "Photos.Travel").await;

    let mut inp = input("Photos.Travel", "Convertible");
    inp.allow_share_back = true;
    let share = create(&state, owner, inp).await;

    let meta = public::public_subscribe(
        &db,
        state.cache.as_ref(),
        &state.federation,
        &state.jwt,
        &s,
        &state.routines.pipeline,
        visitor,
        "bob",
        "alice",
        "test.com",
        &share.token,
        None,
    )
    .await
    .unwrap();

    // A derived OutgoingShare (owner → visitor) exists, provenance-stamped, awaiting first announce.
    let derived = OutgoingShareRepository::find_derived_by_public_share(&db, share.id)
        .await
        .unwrap();
    assert_eq!(derived.len(), 1);
    assert_eq!(derived[0].id, meta.outgoing_share_id);
    assert_eq!(derived[0].recipient_username, "bob");
    assert_eq!(derived[0].status, ShareStatus::PendingFirstAnnouncement);
    assert!(derived[0].allow_share_back);

    // The visitor holds an active IncomingShare against it.
    let incoming = sqlx::query_scalar::<_, String>(
        r#"SELECT status::text FROM incoming_shares
           WHERE recipient_id = $1 AND outgoing_share_id = $2"#,
    )
    .bind(visitor)
    .bind(meta.outgoing_share_id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(incoming, "active");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn revoke_cascade_revokes_derived_shares(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let visitor = common::seed_user(&db, "bob", "pw").await;
    common::seed_picture_with_tag(&db, owner, "Photos.Travel").await;

    let share = create(&state, owner, input("Photos.Travel", "Convertible")).await;
    public::public_subscribe(
        &db,
        state.cache.as_ref(),
        &state.federation,
        &state.jwt,
        &s,
        &state.routines.pipeline,
        visitor,
        "bob",
        "alice",
        "test.com",
        &share.token,
        None,
    )
    .await
    .unwrap();

    let outcome = public::revoke_public_share(
        &db,
        state.cache.as_ref(),
        &state.federation,
        &s,
        &state.routines.unannounce,
        &state.routines.pipeline,
        owner,
        "alice",
        share.id,
        true,  // cascade derived
        false, // keep contributions
    )
    .await
    .unwrap();
    assert!(outcome.revoked);
    assert_eq!(outcome.derived_revoked, 1);

    // The derived share is now revoked (excluded from the non-revoked lookup).
    assert!(
        OutgoingShareRepository::find_derived_by_public_share(&db, share.id)
            .await
            .unwrap()
            .is_empty()
    );
}

/// Regression: a cross-instance visitor has no user row on the owner's backend. The owner-side
/// `receive_public_claim` must resolve the *federated* identity (not a bare username lookup) so the
/// remote requester isn't 404'd — it mints the derived share for a recipient on another instance.
#[sqlx::test(migrator = "MIGRATOR")]
async fn claim_from_remote_visitor_mints_derived_share(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    common::seed_picture_with_tag(&db, owner, "Photos.Travel").await;
    let share = create(&state, owner, input("Photos.Travel", "Convertible")).await;

    // "carol" exists on no local backend; her instance is not this backend's global domain.
    let meta = archypix_back::services::federation::receive_public_claim(
        state.cache.as_ref(),
        &db,
        &state.routines.pipeline,
        &state.jwt,
        &s,
        &share.token,
        None,
        "carol",
        "remote.com",
    )
    .await
    .expect("a remote visitor must be able to claim");

    let derived = OutgoingShareRepository::find_derived_by_public_share(&db, share.id)
        .await
        .unwrap();
    assert_eq!(derived.len(), 1);
    assert_eq!(derived[0].id, meta.outgoing_share_id);
    assert_eq!(derived[0].recipient_username, "carol");
    assert_eq!(derived[0].recipient_instance, "remote.com");
}

/// The album owner cannot subscribe to their own public share (loop prevention).
#[sqlx::test(migrator = "MIGRATOR")]
async fn claim_by_owner_is_rejected(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    common::seed_picture_with_tag(&db, owner, "Photos.Travel").await;
    let share = create(&state, owner, input("Photos.Travel", "Convertible")).await;

    let err = archypix_back::services::federation::receive_public_claim(
        state.cache.as_ref(),
        &db,
        &state.routines.pipeline,
        &state.jwt,
        &s,
        &share.token,
        None,
        "alice",
        &s.get(keys::GLOBAL_DOMAIN),
    )
    .await
    .expect_err("subscribing to your own album must be rejected");
    assert!(matches!(err, AppError::BadRequest(_)));
}

/// The album owner cannot save a copy of their own pictures back into their own library.
#[sqlx::test(migrator = "MIGRATOR")]
async fn save_copy_from_own_share_is_rejected(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let pic = common::seed_picture_with_tag(&db, owner, "Photos.Travel").await;
    let share = create(&state, owner, input("Photos.Travel", "Convertible")).await;

    let err = public::public_save_copy(
        &db,
        state.cache.as_ref(),
        state.storage.as_ref(),
        &state.jwt,
        &s,
        &state.federation,
        &state.routines.pipeline,
        owner, // visitor is the owner
        "alice",
        &s.get(keys::GLOBAL_DOMAIN),
        &share.token,
        None,
        pic,
    )
    .await
    .expect_err("saving a copy from your own album must be rejected");
    assert!(matches!(err, AppError::BadRequest(_)));
}

/// A password-protected share asks for the unlock token on every route in: contribution, Save a copy,
/// Subscribe and a peer's claim.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_protected_share_needs_its_unlock_token_everywhere(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let visitor = common::seed_user(&db, "bob", "pw").await;
    let pic = common::seed_picture_with_tag(&db, owner, "Photos").await;
    let protected = |name| PublicShareInput {
        password: Some("s3cret-link".to_string()),
        allow_upload: true,
        ..input("Photos", name)
    };
    let share = create(&state, owner, protected("Locked")).await;
    let other = create(&state, owner, protected("Other")).await;
    let ours = unlock(&state, &share.token, "s3cret-link").await.unwrap();
    let others = unlock(&state, &other.token, "s3cret-link").await.unwrap();

    let app = archypix_back::api::routes(s.clone()).with_state(state.clone());
    let post = async |uri: &str, bearer: Option<&str>, body: serde_json::Value| {
        post_json(&app, uri, bearer, body).await.0
    };
    let session = common::federation::user_jwt(&s, "bob", visitor);
    let peer = common::federation::federation_jwt(&s, "remote.com");
    let uploads = format!("/api/public/shares/{}/uploads", share.token);
    let convert = |unlock: Option<&str>| {
        json!({ "owner_username": "alice", "owner_instance": s.get(keys::GLOBAL_DOMAIN),
                "token": share.token, "unlock_token": unlock, "picture_id": pic })
    };
    let claim = |unlock: Option<&str>| {
        let mut body = json!({ "msg_version": 1, "type": "public_share_claim", "token": share.token,
                "requester_username": "carol", "requester_instance": "remote.com" });
        if let Some(u) = unlock {
            body["unlock_token"] = json!(u);
        }
        body
    };
    let files = json!({ "files": [{ "filename": "a.jpg", "size": 5 }] });
    const SAVE_COPY: &str = "/api/authenticated/shares/public/save-copy";
    const SUBSCRIBE: &str = "/api/authenticated/shares/public/subscribe";
    const MESSAGE: &str = "/api/federation/message";

    for unlock in [None, Some(others.as_str()), Some("garbage")] {
        assert_eq!(post(&uploads, unlock, files.clone()).await, StatusCode::UNAUTHORIZED);
        assert_eq!(post(SAVE_COPY, Some(&session), convert(unlock)).await, StatusCode::FORBIDDEN);
        assert_eq!(post(SUBSCRIBE, Some(&session), convert(unlock)).await, StatusCode::FORBIDDEN);
        assert_eq!(post(MESSAGE, Some(&peer), claim(unlock)).await, StatusCode::FORBIDDEN);
    }
    let derived = OutgoingShareRepository::find_derived_by_public_share(&db, share.id).await.unwrap();
    assert!(derived.is_empty());

    assert_eq!(post(&uploads, Some(&ours), files).await, StatusCode::OK);
    assert_eq!(post(SAVE_COPY, Some(&session), convert(Some(&ours))).await, StatusCode::OK);
    assert_eq!(post(SUBSCRIBE, Some(&session), convert(Some(&ours))).await, StatusCode::OK);
    assert_eq!(post(MESSAGE, Some(&peer), claim(Some(&ours))).await, StatusCode::OK);
}

/// `complete` takes the unlock token too, so a contribution to a protected share can finish.
#[sqlx::test(migrator = "MIGRATOR")]
async fn a_contribution_to_a_protected_share_completes(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let share = create(
        &state,
        owner,
        PublicShareInput {
            password: Some("s3cret-link".to_string()),
            allow_upload: true,
            ..input("Photos", "Locked")
        },
    )
    .await;
    let unlock = unlock(&state, &share.token, "s3cret-link").await.unwrap();
    let app = archypix_back::api::routes(s.clone()).with_state(state.clone());
    let post = async |path: &str, bearer: Option<&str>, body: serde_json::Value| {
        let uri = format!("/api/public/shares/{}/uploads{path}", share.token);
        post_json(&app, &uri, bearer, body).await
    };
    let (status, slots) =
        post("", Some(&unlock), json!({ "files": [{ "filename": "a.jpg", "size": 5 }] })).await;
    assert_eq!(status, StatusCode::OK, "{slots}");
    let id: Uuid = slots[0]["picture_id"].as_str().unwrap().parse().unwrap();
    state
        .storage
        .put_object(
            &s.get(keys::S3_BUCKET_STAGING),
            &format!("staging/{owner}/{id}"),
            b"bytes".to_vec(),
            Some("image/jpeg"),
        )
        .await
        .unwrap();
    let body = json!({ "contributor_name": "Dan", "mime_type": "image/jpeg" });
    let path = format!("/{id}/complete");
    assert_eq!(post(&path, None, body.clone()).await.0, StatusCode::UNAUTHORIZED);
    let (status, done) = post(&path, Some(&unlock), body).await;
    assert_eq!(status, StatusCode::OK, "{done}");
}

/// Wrong share passwords are counted per share and client, and per share; right ones never are.
#[sqlx::test(migrator = "MIGRATOR")]
async fn wrong_share_passwords_are_limited(db: PgPool) {
    let s = archypix_back::infra::settings::test_settings_with(&[
        ("RATE_LIMIT_UNLOCK_MAX", "2"),
        ("RATE_LIMIT_UNLOCK_SHARE_MAX", "3"),
    ]);
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let locked = |name| PublicShareInput {
        password: Some("s3cret-link".to_string()),
        ..input("Photos", name)
    };
    let share = create(&state, owner, locked("Locked")).await;
    let other = create(&state, owner, locked("Other")).await;
    let attempt = async |ip: &str, token: &str, password: &str| {
        match unlock_from(&state, ip, token, password).await {
            Ok(_) => 200,
            Err(AppError::Unauthorized(_)) => 401,
            Err(AppError::TooManyRequests(_)) => 429,
            Err(e) => panic!("{e:?}"),
        }
    };
    let (a, b, c) = ("203.0.113.1", "203.0.113.2", "203.0.113.3");
    for _ in 0..4 {
        assert_eq!(attempt(a, &share.token, "s3cret-link").await, 200);
    }
    assert_eq!(attempt(a, &share.token, "wrong").await, 401);
    assert_eq!(attempt(a, &share.token, "wrong").await, 401);
    assert_eq!(attempt(a, &share.token, "s3cret-link").await, 429);
    assert_eq!(attempt(a, &other.token, "s3cret-link").await, 200);
    assert_eq!(attempt(b, &share.token, "wrong").await, 401);
    assert_eq!(attempt(c, &share.token, "s3cret-link").await, 429, "the share's own limit");
}

#[sqlx::test(migrator = "MIGRATOR")]
async fn a_share_password_follows_the_password_policy(db: PgPool) {
    let s = settings();
    let owner = common::seed_user(&db, "alice", "pw").await;
    let with = |password: &str| PublicShareInput {
        password: Some(password.to_string()),
        ..input("Photos", "Locked")
    };
    assert!(matches!(
        public::create_public_share(&db, &s, owner, with("short")).await,
        Err(AppError::BadRequest(_))
    ));
    let open = public::create_public_share(&db, &s, owner, with("  ")).await.unwrap();
    assert!(!open.requires_password(), "blank means no password");
}

/// A visitor's upload is held to the size it announced, and learns nothing about the owner's pictures.
#[sqlx::test(migrator = "MIGRATOR")]
async fn contributions_are_held_to_their_announced_size(db: PgPool) {
    let s = settings();
    let state = common::test_app_state(db.clone(), &s);
    let owner = common::seed_user(&db, "alice", "pw").await;
    let known = common::seed_picture(&db, owner).await;
    PictureRepository::set_file_hash(&db, known, "known", Some(5)).await.unwrap();
    let share = create(
        &state,
        owner,
        PublicShareInput { allow_upload: true, ..input("Photos", "Album") },
    )
    .await;
    let app = archypix_back::api::routes(s.clone()).with_state(state.clone());
    let base = format!("/api/public/shares/{}/uploads", share.token);
    let begin = async |file: serde_json::Value| {
        post_json(&app, &base, None, json!({ "files": [file] })).await
    };

    assert_eq!(begin(json!({ "filename": "a.jpg" })).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(begin(json!({ "filename": "a.jpg", "size": -1 })).await.0, StatusCode::BAD_REQUEST);
    let (_, slots) = begin(json!({ "filename": "a.jpg", "size": 5, "file_hash": "known" })).await;
    assert_eq!(slots[0], json!({ "picture_id": null, "presigned_url": null, "rejected": true }));

    for (stored, expected) in [
        (6, StatusCode::PAYLOAD_TOO_LARGE),
        (4, StatusCode::BAD_REQUEST),
        (0, StatusCode::BAD_REQUEST),
        (5, StatusCode::OK),
    ] {
        let (status, slots) = begin(json!({ "filename": "a.jpg", "size": 5 })).await;
        assert_eq!(status, StatusCode::OK, "{slots}");
        assert!(slots[0]["presigned_url"].as_str().unwrap().ends_with("size=5"));
        let id: Uuid = slots[0]["picture_id"].as_str().unwrap().parse().unwrap();
        let bucket = s.get(keys::S3_BUCKET_STAGING);
        let key = format!("staging/{owner}/{id}");
        state.storage.put_object(&bucket, &key, vec![0; stored], None).await.unwrap();
        let body = json!({ "contributor_name": "Dan", "mime_type": "image/jpeg" });
        let (status, _) = post_json(&app, &format!("{base}/{id}/complete"), None, body).await;
        assert_eq!(status, expected, "{stored} bytes");
        assert!(state.storage.object_size(&bucket, &key).await.is_err(), "the bytes leave staging");
        let row = PictureRepository::find_by_id(&db, id).await.unwrap();
        assert_eq!(row.is_some(), expected == StatusCode::OK);
    }
}
