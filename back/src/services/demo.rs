//! Demo mode (feature 42 §5): seeding the demo accounts from the fixture, and the demo status.

use crate::domain::demo::{Manifest, NON_PICTURES, RemoteDirection, parse_identity};
use crate::domain::grouping::GroupingKind;
use crate::domain::share::ShareStatus;
use crate::domain::tag_metadata::TagMetadataPatch;
use crate::domain::user_settings::{Hemisphere, UserSettingsPatch};
use crate::infra::s3;
use crate::infra::settings::keys;
use crate::repository::demo::{DemoRepository, DemoSeedRow};
use crate::repository::grouping::GroupingRepository;
use crate::repository::job::JobRepository;
use crate::repository::ml::MlRepository;
use crate::repository::picture::PictureRepository;
use crate::repository::pipeline::PipelineRepository;
use crate::repository::share::{IncomingShareRepository, OutgoingShareRepository};
use crate::repository::user::UserRepository;
use crate::services::grouping::board::{self, GroupEdit};
use crate::services::grouping::faces::{self, FaceEdit, PersonChoice};
use crate::services::pictures::UploadMetadata;
use crate::services::shares::public::PublicShareInput;
use crate::services::users::NewUser;
use crate::services::{self, starter, user_settings};
use crate::state::AppState;
use archypix_common::error::AppError;
use archypix_ml::MODEL_SET;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DemoStatus {
    Seeding,
    Processing,
    Ready,
    Failed,
}

/// What `/archypix-resolver/info` exposes under `demo` (§7).
#[derive(Debug, Clone, Serialize)]
pub struct DemoInfo {
    pub username: String,
    pub password: String,
    pub status: DemoStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

pub type DemoHandle = Arc<RwLock<DemoInfo>>;

pub fn new_handle() -> DemoHandle {
    Arc::new(RwLock::new(DemoInfo {
        username: String::new(),
        password: String::new(),
        status: DemoStatus::Seeding,
        error: None,
        warnings: vec![],
    }))
}

/// The fixture folder, read and hashed once.
pub struct Fixture {
    pub dir: PathBuf,
    pub manifest: Manifest,
    /// Picture file name → SHA-256 (hex).
    pub hashes: HashMap<String, String>,
    /// `sha256(version ‖ manifest ‖ name and hash of every picture)`: a change reseeds (§5).
    pub key: String,
}

pub enum Loaded {
    Ok(Box<Fixture>),
    /// The folder is unusable; `key` still identifies it so the failure is not retried in a loop.
    Invalid { key: String, problems: Vec<String> },
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub async fn load_fixture(dir: &Path, version: &str) -> Loaded {
    let manifest_text = tokio::fs::read_to_string(dir.join("manifest.toml"))
        .await
        .map_err(|e| format!("manifest.toml: {e}"));
    let mut hashes = HashMap::new();
    let mut problems = Vec::new();
    match std::fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') || NON_PICTURES.contains(&name.as_str()) {
                    continue;
                }
                match tokio::fs::read(entry.path()).await {
                    Ok(bytes) => {
                        hashes.insert(name, sha256_hex(&bytes));
                    }
                    Err(e) => problems.push(format!("{name}: {e}")),
                }
            }
        }
        Err(e) => problems.push(format!("{}: {e}", dir.display())),
    }

    let mut hasher = Sha256::new();
    hasher.update(version.as_bytes());
    hasher.update(manifest_text.as_deref().unwrap_or_default().as_bytes());
    for (name, hash) in hashes.iter().collect::<BTreeMap<_, _>>() {
        hasher.update(name.as_bytes());
        hasher.update(hash.as_bytes());
    }
    let key = hex::encode(hasher.finalize());

    match manifest_text.and_then(|t| Manifest::parse(&t)) {
        Ok(manifest) => {
            problems.extend(manifest.problems(&hashes));
            if problems.is_empty() {
                return Loaded::Ok(Box::new(Fixture {
                    dir: dir.to_path_buf(),
                    manifest,
                    hashes,
                    key,
                }));
            }
        }
        Err(e) => problems.push(e),
    }
    Loaded::Invalid { key, problems }
}

/// Record a failed run, keeping the demo accounts it knows of.
pub async fn fail(state: &AppState, key: &str, user_ids: Vec<Uuid>, error: String) -> Result<(), AppError> {
    tracing::error!(error, "demo seed failed");
    DemoRepository::put(
        &state.db,
        &DemoSeedRow {
            seed_key: key.to_string(),
            phase: "failed".into(),
            user_ids,
            error: Some(error),
            warnings: vec![],
            updated_at: Default::default(),
        },
    )
    .await
}

/// Steps 3–5 (§5): reset, create the accounts, upload, credits, sensitive tags, shares. Ends in
/// phase `naming`; an error leaves the row `failed`.
#[tracing::instrument(skip(state, fixture), fields(files = fixture.manifest.files.len()))]
pub async fn seed(state: &AppState, fixture: &Fixture, previous: Vec<Uuid>) -> Result<(), AppError> {
    match seed_steps(state, fixture, previous).await {
        Ok(()) => Ok(()),
        Err((ids, e)) => fail(state, &fixture.key, ids, e.to_string()).await,
    }
}

async fn seed_steps(
    state: &AppState,
    fixture: &Fixture,
    previous: Vec<Uuid>,
) -> Result<(), (Vec<Uuid>, AppError)> {
    let m = &fixture.manifest;
    let keep = |ids: &Vec<Uuid>| {
        let ids = ids.clone();
        move |e: AppError| (ids, e)
    };

    // ── Reset ──
    for id in &previous {
        match services::users::delete_user(&state.db, state.cache.as_ref(), state.storage.as_ref(), &state.settings, *id).await {
            Ok(()) | Err(AppError::NotFound) => {}
            Err(e) => return Err((previous.clone(), e)),
        }
    }
    for u in m.users.values() {
        if UserRepository::find_by_username(&state.db, &u.username).await.map_err(keep(&vec![]))?.is_some() {
            let e = AppError::Conflict(format!("`{}` exists and is not a demo account", u.username));
            return Err((vec![], e));
        }
    }

    // ── Accounts ── each id is recorded as soon as it exists, so a crash never strands an account
    // that a later run would refuse to reset.
    let mut ids: HashMap<&str, (Uuid, &str)> = HashMap::new();
    let mut all = Vec::new();
    let row = |phase: &str, user_ids: &[Uuid]| DemoSeedRow {
        seed_key: fixture.key.clone(),
        phase: phase.into(),
        user_ids: user_ids.to_vec(),
        error: None,
        warnings: vec![],
        updated_at: Default::default(),
    };
    DemoRepository::put(&state.db, &row("seeding", &all)).await.map_err(keep(&all))?;
    let hemisphere = match m.hemisphere.as_deref() {
        Some("south") => Hemisphere::South,
        _ => Hemisphere::North,
    };
    for (role, u) in &m.users {
        let password = u.password.clone().unwrap_or_else(|| Uuid::new_v4().simple().to_string());
        let email = format!("{}@{}", u.username, state.settings.get(keys::GLOBAL_DOMAIN));
        let new = NewUser {
            username: &u.username,
            email: &email,
            display_name: &u.display_name,
            password: &password,
            ..Default::default()
        };
        let user = services::users::create_user(&state.db, new)
            .await
            .map_err(keep(&all))?;
        all.push(user.id);
        DemoRepository::put(&state.db, &row("seeding", &all)).await.map_err(keep(&all))?;
        let patch = UserSettingsPatch {
            hemisphere: Some(hemisphere),
            faces_enabled: Some(true),
            onboarded: Some(true),
            advanced_ui: Some(false),
            ..Default::default()
        };
        user_settings::update(&state.db, user.id, &patch).await.map_err(keep(&all))?;
        starter::seed_new_user(state, user.id).await;
        ids.insert(role.as_str(), (user.id, u.username.as_str()));
    }

    // ── Pictures ──
    for (name, file) in &m.files {
        let (user_id, _) = ids[file.owner.as_str()];
        upload(state, fixture, user_id, name, &file.tags, &file.credit).await.map_err(keep(&all))?;
    }
    for (role, tags) in &m.sensitive {
        let patches = tags
            .iter()
            .map(|t| TagMetadataPatch { tag_path: t.clone(), sensitive: Some(true), ..Default::default() })
            .collect();
        services::tag_metadata::upsert(&state.db, state.cache.as_ref(), ids[role.as_str()].0, patches)
            .await
            .map_err(keep(&all))?;
    }

    // ── Shares (§5.1) ──
    let domain = state.settings.get(keys::GLOBAL_DOMAIN);
    for s in &m.shares {
        let ((from, from_name), (to, to_name)) = (ids[s.from.as_str()], ids[s.to.as_str()]);
        let out = services::shares::lifecycle::create_outgoing_share(
            &state.db, state.cache.as_ref(), &state.federation, &state.settings, &state.routines.pipeline,
            from, from_name, &s.tag, &s.name, None, to_name, &domain, false, false, true, None,
        )
        .await
        .map_err(keep(&all))?;
        let incoming = IncomingShareRepository::find_by_outgoing_share(&state.db, out.id, &domain)
            .await
            .map_err(keep(&all))?
            .ok_or_else(|| (all.clone(), AppError::InternalServerError("local share has no incoming side".into())))?;
        services::shares::lifecycle::accept_incoming_share(
            &state.db, state.cache.as_ref(), &state.federation, &state.settings, &state.routines.pipeline,
            to, to_name, incoming.id,
        )
        .await
        .map_err(keep(&all))?;
    }
    for p in &m.public_shares {
        let input = PublicShareInput {
            tag_path: p.tag.clone(),
            name: p.name.clone(),
            message: None,
            password: None,
            expires_at: None,
            allow_originals: true,
            allow_upload: false,
            allow_share_back: false,
            conv_allow_exif_edit: false,
            conv_future: true,
            token: Some(p.token.clone()),
        };
        services::shares::public::create_public_share(&state.db, &state.settings, ids[p.owner.as_str()].0, input)
            .await
            .map_err(keep(&all))?;
    }
    for r in &m.remote_shares {
        let (user, _) = ids[r.user.as_str()];
        let (peer, peer_domain) = parse_identity(&r.peer).expect("validated");
        match r.direction {
            RemoteDirection::Outgoing => {
                let tag = r.tag.as_deref().expect("validated");
                let out = OutgoingShareRepository::create(&state.db, user, tag, &r.name, None, peer, peer_domain, false, false, true, None)
                    .await
                    .map_err(keep(&all))?;
                OutgoingShareRepository::set_status(&state.db, out.id, ShareStatus::Active).await.map_err(keep(&all))?;
            }
            RemoteDirection::Incoming => {
                IncomingShareRepository::create(&state.db, user, peer, peer_domain, &r.name, None, Uuid::new_v4(), false, false, true, None, None)
                    .await
                    .map_err(keep(&all))?;
            }
        }
    }

    for id in &all {
        state.routines.pipeline.trigger(*id);
    }
    state.routines.ml_drain.trigger(());
    DemoRepository::put(&state.db, &row("naming", &all)).await.map_err(keep(&all))?;
    tracing::info!(users = all.len(), "demo seed: uploaded, waiting to name people");
    Ok(())
}

/// One picture through the real upload path, then its credit.
async fn upload(
    state: &AppState,
    fixture: &Fixture,
    user_id: Uuid,
    name: &str,
    tags: &[String],
    credit: &str,
) -> Result<(), AppError> {
    let path = fixture.dir.join(name);
    let size = tokio::fs::metadata(&path).await.map_err(|e| AppError::InternalServerError(format!("{name}: {e}")))?.len() as i64;
    let mime = archypix_common::mime::infer_mime_from_filename(name);
    let (picture_id, _) =
        services::pictures::begin_upload(&state.db, state.cache.as_ref(), state.storage.as_ref(), &state.settings, user_id, name, Some(size)).await?;
    state
        .storage
        .put_object_file(&state.settings.get(keys::S3_BUCKET_STAGING), &s3::staging_key(user_id, picture_id), &path, mime.as_deref())
        .await?;
    let meta = UploadMetadata {
        mime_type: mime,
        file_size: Some(size),
        file_hash: fixture.hashes.get(name).cloned(),
        width: None,
        height: None,
        exif_data: None,
        captured_at: None,
        original_file_created_at: None,
        initial_tags: (!tags.is_empty()).then(|| tags.to_vec()),
        upload_label: None,
        defer_pipeline: true,
    };
    services::pictures::complete_upload(&state.db, state.cache.as_ref(), state.storage.as_ref(), &state.settings, user_id, picture_id, meta).await?;
    services::pictures::set_picture_creator(&state.db, &state.routines.pipeline, user_id, picture_id, Some(credit.to_string()), false).await?;
    Ok(())
}

/// Whether nothing is left to process for `user_ids`: no live job, no picture waiting for ML, no
/// dirty picture.
pub async fn idle(state: &AppState, user_ids: &[Uuid]) -> Result<bool, AppError> {
    if JobRepository::count_live(&state.db, user_ids).await? > 0 {
        return Ok(false);
    }
    for id in user_ids {
        if MlRepository::status_counts(&state.db, Some(*id)).await?.pending > 0 {
            return Ok(false);
        }
    }
    let dirty = PipelineRepository::find_users_with_dirty_pictures(&state.db).await?;
    Ok(!dirty.iter().any(|u| user_ids.contains(u)))
}

/// Step 6 (§5): name each person's and trip's group from its anchor, then apply the face pins and
/// the tag display options.
/// `None` while waiting; otherwise the warnings for the groups left unnamed and the pins skipped
/// (`timed_out` gives up on the missing anchors).
#[tracing::instrument(skip(state, fixture, user_ids))]
pub async fn name_groups(
    state: &AppState,
    fixture: &Fixture,
    user_ids: &[Uuid],
    timed_out: bool,
) -> Result<Option<Vec<String>>, AppError> {
    let m = &fixture.manifest;
    if m.people.is_empty() && m.trips.is_empty() {
        apply_tag_display(state, m).await?;
        return Ok(Some(vec![]));
    }
    if !timed_out && !idle(state, user_ids).await? {
        return Ok(None);
    }
    let people = anchors(state, user_ids, &m.people, GroupingKind::People).await?;
    let trips = anchors(state, user_ids, &m.trips, GroupingKind::Timeline).await?;
    if !timed_out && people.iter().chain(&trips).any(|a| a.group.is_none()) {
        return Ok(None);
    }
    let mut warnings = Vec::new();
    let groups = rename(state, people, "face", &mut warnings).await?;
    rename(state, trips, "timeline", &mut warnings).await?;
    warnings.extend(pin_faces(state, m, &groups).await?);
    apply_tag_display(state, m).await?;
    for w in &warnings {
        tracing::warn!(warning = w, "demo seed");
    }
    Ok(Some(warnings))
}

/// A manifest name, in one library holding its anchor file, with the group of the `kind` model
/// holding the anchor there (`(model, group)`, once placed).
struct Anchor<'a> {
    name: &'a str,
    user_id: Uuid,
    group: Option<(Uuid, Uuid)>,
}

/// The anchors of `names` (name → file) in every demo library holding the file: the owner's, and
/// a recipient's for a shared picture.
async fn anchors<'a>(
    state: &AppState,
    user_ids: &[Uuid],
    names: &'a BTreeMap<String, String>,
    kind: GroupingKind,
) -> Result<Vec<Anchor<'a>>, AppError> {
    let mut out = Vec::new();
    for &user_id in user_ids {
        let model = board::find_model(&state.db, user_id, kind).await?;
        for (name, file) in names {
            let Some(pic) = PictureRepository::find_id_by_filename(&state.db, user_id, file).await? else {
                continue;
            };
            let group = match &model {
                Some(model) => GroupingRepository::derived(&state.db, model.id, Some(&[pic]))
                    .await?
                    .remove(&pic)
                    .and_then(|members| members.into_iter().next())
                    .map(|member| (model.id, member.group_id)),
                None => None,
            };
            out.push(Anchor { name, user_id, group });
        }
    }
    Ok(out)
}

/// Renames each anchor's group through the board's rename (40 §10.4). Returns `(user, name) →
/// (model, group)` for the groups named.
async fn rename<'a>(
    state: &AppState,
    anchors: Vec<Anchor<'a>>,
    what: &str,
    warnings: &mut Vec<String>,
) -> Result<HashMap<(Uuid, &'a str), (Uuid, Uuid)>, AppError> {
    let mut named: HashMap<Uuid, &str> = HashMap::new();
    let mut out = HashMap::new();
    for Anchor { name, user_id, group } in anchors {
        let Some((model_id, group_id)) = group else {
            warnings.push(format!("{name}: no {what} group found for the anchor; left unnamed"));
            continue;
        };
        if let Some(other) = named.insert(group_id, name) {
            warnings.push(format!("{name}: same {what} group as {other}; left unnamed"));
            continue;
        }
        let edit = GroupEdit { name: Some(name.to_string()), ..Default::default() };
        let edited = board::update_group(&state.db, user_id, model_id, group_id, edit).await?;
        services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
        edited.wake(&state.routines, user_id, model_id);
        out.insert((user_id, name), (model_id, group_id));
    }
    Ok(out)
}

/// A manifest file's owner and its picture, once uploaded.
async fn owner_and_picture(state: &AppState, m: &Manifest, file: &str) -> Result<(Uuid, Option<Uuid>), AppError> {
    let username = &m.users[&m.files[file].owner].username;
    let user = UserRepository::find_by_username(&state.db, username).await?.ok_or(AppError::NotFound)?;
    let picture = PictureRepository::find_id_by_filename(&state.db, user.id, file).await?;
    Ok((user.id, picture))
}

/// `[pins]` (§6.1): pins each listed file's detected faces, ordered by their centre from left to
/// right, to the named people through the face API. Returns the pins it skipped.
async fn pin_faces(state: &AppState, m: &Manifest, groups: &HashMap<(Uuid, &str), (Uuid, Uuid)>) -> Result<Vec<String>, AppError> {
    let mut warnings = Vec::new();
    for (file, people) in &m.pins {
        let (user_id, Some(picture)) = owner_and_picture(state, m, file).await? else {
            warnings.push(format!("pins.{file}: picture not found; not pinned"));
            continue;
        };
        let mut detected = MlRepository::faces(&state.db, &[picture], MODEL_SET).await?.remove(&picture).unwrap_or_default();
        if detected.len() != people.len() {
            warnings.push(format!("pins.{file}: {} faces detected, {} listed; not pinned", detected.len(), people.len()));
            continue;
        }
        detected.sort_by(|a, b| (a.bbox[0] + a.bbox[2] / 2.0).total_cmp(&(b.bbox[0] + b.bbox[2] / 2.0)));
        for (face, person) in detected.iter().zip(people).filter(|(_, p)| !p.is_empty()) {
            let Some(&(model_id, group_id)) = groups.get(&(user_id, person.as_str())) else {
                warnings.push(format!("pins.{file}: {person} is unnamed; face not pinned"));
                continue;
            };
            let edit = FaceEdit { person: Some(PersonChoice::Id(group_id)) };
            faces::edit_face(&state.db, &state.text, user_id, picture, face.id, edit).await?;
            faces::after_write(state, user_id, Some(model_id), picture).await;
        }
    }
    Ok(warnings)
}

/// `[tag_display]` (§6.1), through the metadata service the view menus use. After naming: a trip's
/// path only exists once its group is named.
async fn apply_tag_display(state: &AppState, m: &Manifest) -> Result<(), AppError> {
    for (role, tags) in &m.tag_display {
        let user = UserRepository::find_by_username(&state.db, &m.users[role].username).await?.ok_or(AppError::NotFound)?;
        let patches = tags.iter().map(|(path, display)| display.patch(path)).collect();
        services::tag_metadata::upsert(&state.db, state.cache.as_ref(), user.id, patches).await?;
    }
    Ok(())
}

/// The status of a recorded run (§7).
pub async fn status_of(state: &AppState, row: &DemoSeedRow) -> Result<DemoStatus, AppError> {
    Ok(match row.phase.as_str() {
        "failed" => DemoStatus::Failed,
        "done" if idle(state, &row.user_ids).await? => DemoStatus::Ready,
        "done" => DemoStatus::Processing,
        _ => DemoStatus::Seeding,
    })
}
