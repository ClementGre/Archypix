//! Analyses across instances (feature 40 §14): the owner serves `PicturesMlAnalyses` with identity
//! hints, and the recipient's drain asks the origin owner before analysing a received row itself.

use super::{MlOrigin, record};
use crate::clients::federation::FederationClient;
use crate::clients::federation::models::{
    FaceHint, MlAnalysisRequestItem, MlAnalysisResponseItem, MlAnswer, PicturesMlAnalysesRequest,
    RemoteMlAnalysis,
};
use crate::domain::grouping::GroupingKind;
use crate::domain::grouping::people::{HintWho, PersonData, parse_identity};
use crate::domain::ml::{self, MlStatus, PULL_BATCH, PULL_LOCAL_AFTER, PULL_RETRY};
use crate::infra::redis::Cache;
use crate::infra::settings::keys;
use crate::repository::grouping::GroupingRepository;
use crate::repository::ml::{MlPullCandidate, MlRepository};
use crate::repository::picture::PictureRepository;
use crate::repository::share_announcement::ShareAnnouncementRepository;
use crate::repository::tag::TagRepository;
use crate::repository::user_settings::UserSettingsRepository;
use crate::services::grouping::board;
use crate::services::users::find_local_user_id;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_common::settings::Settings;
use archypix_ml::MODEL_SET;
use chrono::{NaiveDateTime, Utc};
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};
use tracing::warn;
use uuid::Uuid;

// ── Owner ───────────────────────────────────────────────────────────────────────

/// Answer a `PicturesMlAnalyses` request, item by item: the analysis of an owned picture whose
/// key matches, `not_yet` while it may still come, `unavailable` otherwise.
#[tracing::instrument(skip(db, settings, items), fields(count = items.len()))]
pub async fn serve(
    db: &PgPool,
    settings: &Settings,
    items: &[MlAnalysisRequestItem],
) -> Result<Vec<MlAnalysisResponseItem>, AppError> {
    let answer = |item: &MlAnalysisRequestItem, answer| MlAnalysisResponseItem {
        picture_token: item.picture_token,
        ml_key: item.ml_key.clone(),
        answer,
    };
    if !settings.get(keys::ML_ENABLED) {
        return Ok(items
            .iter()
            .map(|i| answer(i, MlAnswer::Unavailable))
            .collect());
    }
    let tokens: Vec<Uuid> = items.iter().map(|i| i.picture_token).collect();
    let by_token = ShareAnnouncementRepository::find_pictures_by_tokens(db, &tokens).await?;
    let mut ids: Vec<Uuid> = by_token.values().copied().collect();
    ids.sort();
    ids.dedup();
    // A trashed owner picture serves nothing (`unavailable`).
    let pictures: HashMap<Uuid, (Uuid, String)> = PictureRepository::list_by_ids(db, &ids)
        .await?
        .into_iter()
        .filter(|p| p.deleted_at.is_none())
        .map(|p| (p.id, (p.local_user_id, p.ml_key)))
        .collect();
    let statuses = MlRepository::statuses(db, &ids).await?;
    let keys: Vec<String> = pictures.values().map(|(_, k)| k.clone()).collect();
    let analyses = MlRepository::analyses(db, &keys, MODEL_SET).await?;
    let analysed: Vec<(Uuid, Uuid)> = pictures
        .iter()
        .filter(|(_, (_, k))| analyses.contains_key(k))
        .map(|(id, (user, _))| (*id, *user))
        .collect();
    let hints = owner_hints(db, settings, &analysed).await?;

    Ok(items
        .iter()
        .map(|item| {
            let found = by_token
                .get(&item.picture_token)
                .and_then(|id| Some((*id, pictures.get(id)?)));
            let a = match found {
                None => MlAnswer::Unavailable,
                // The recipient's key catches up with the owner's on the next announce.
                Some((_, (_, key))) if *key != item.ml_key => MlAnswer::NotYet,
                Some((id, (_, key))) => match analyses.get(key) {
                    Some(a) => MlAnswer::Analysis(RemoteMlAnalysis {
                        analysis: a.clone(),
                        hints: hints.get(&id).cloned().unwrap_or_default(),
                    }),
                    None if matches!(
                        statuses.get(&id),
                        Some(MlStatus::Unsupported | MlStatus::Failed)
                    ) =>
                    {
                        MlAnswer::Unavailable
                    }
                    None => MlAnswer::NotYet,
                },
            };
            answer(item, a)
        })
        .collect())
}

/// Hints on `pictures` (`(picture, owner)`): the faces their owner's people model placed on a
/// person linked to an identity, or named with `share_name` on. Only for owners with faces on.
async fn owner_hints(
    db: &PgPool,
    settings: &Settings,
    pictures: &[(Uuid, Uuid)],
) -> Result<HashMap<Uuid, Vec<FaceHint>>, AppError> {
    let mut out: HashMap<Uuid, Vec<FaceHint>> = HashMap::new();
    if !settings.get(keys::ML_FACES_ENABLED) {
        return Ok(out);
    }
    let mut by_owner: BTreeMap<Uuid, Vec<Uuid>> = BTreeMap::new();
    for (picture, owner) in pictures {
        by_owner.entry(*owner).or_default().push(*picture);
    }
    for (owner, pics) in by_owner {
        if !UserSettingsRepository::faces_enabled(db, owner).await? {
            continue;
        }
        let Some(model) = GroupingRepository::list_models(db, owner)
            .await?
            .into_iter()
            .find(|m| m.kind == GroupingKind::People)
        else {
            continue;
        };
        let rows = GroupingRepository::list_groups(db, model.id).await?;
        let names = board::group_names(db, &model, &rows).await?;
        let who: HashMap<Uuid, HintWho> = rows
            .iter()
            .zip(names)
            .filter_map(|(g, (_, display))| {
                let data = PersonData::from_group(g);
                let w = match data.identity {
                    Some(i) => HintWho::Identity(i),
                    None if data.share_name && !data.unnamed => {
                        HintWho::Name(display.unwrap_or_else(|| g.slug.clone()))
                    }
                    None => return None,
                };
                Some((g.id, w))
            })
            .collect();
        if who.is_empty() {
            continue;
        }
        let faces = MlRepository::faces(db, &pics, MODEL_SET).await?;
        for (picture, members) in GroupingRepository::derived(db, model.id, Some(&pics)).await? {
            let pic_faces = faces.get(&picture).map(Vec::as_slice).unwrap_or_default();
            for m in members {
                let (Some(face), Some(w)) = (
                    m.face_id
                        .and_then(|id| pic_faces.iter().find(|f| f.id == id)),
                    who.get(&m.group_id),
                ) else {
                    continue;
                };
                out.entry(picture).or_default().push(FaceHint {
                    face_index: face.index,
                    bbox: face.bbox,
                    who: w.clone(),
                });
            }
        }
    }
    Ok(out)
}

// ── Recipient ───────────────────────────────────────────────────────────────────

/// What the owner pull did, in rows.
#[derive(Debug, Default)]
pub struct Pulled {
    pub analysed: usize,
    /// `not_yet`, or a send error: asked again later, or analysed locally once pending
    /// and unanswered for 24 h.
    pub deferred: usize,
    /// Left to a local analysis (`unavailable`, invalid, a same-instance owner, no token).
    pub local: usize,
    pub users: Vec<Uuid>,
}

/// The owner pull (§14): ask each origin owner for the analyses of the received rows due, in
/// batches of [`PULL_BATCH`]; record what comes, schedule the rest.
#[tracing::instrument(skip_all)]
pub async fn pull(
    db: &PgPool,
    cache: &dyn Cache,
    settings: &Settings,
    fed: &FederationClient,
) -> Result<Pulled, AppError> {
    let batch = settings.get(keys::ML_DRAIN_BATCH);
    let mut out = Pulled::default();
    loop {
        let now = Utc::now().naive_utc();
        let rows = MlRepository::pull_candidates(db, MODEL_SET, now, batch).await?;
        let n = rows.len() as i64;
        pull_rows(db, cache, settings, fed, now, rows, &mut out).await?;
        // Every row asked leaves the candidates (analysed, or scheduled).
        if n < batch {
            out.users.sort();
            out.users.dedup();
            return Ok(out);
        }
    }
}

/// How the rows of one owner ended.
#[derive(Default)]
struct Outcomes {
    retry: Vec<Uuid>,
    local: Vec<Uuid>,
}

async fn pull_rows(
    db: &PgPool,
    cache: &dyn Cache,
    settings: &Settings,
    fed: &FederationClient,
    now: NaiveDateTime,
    rows: Vec<MlPullCandidate>,
    out: &mut Pulled,
) -> Result<(), AppError> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.picture_id).collect();
    let tokens = TagRepository::active_picture_tokens_for(db, &ids).await?;
    let mut by_owner: BTreeMap<(String, String), Vec<MlPullCandidate>> = BTreeMap::new();
    for r in rows {
        by_owner
            .entry((r.owner_username.clone(), r.owner_instance.clone()))
            .or_default()
            .push(r);
    }
    let mut ends = Outcomes::default();
    for ((owner, instance), rows) in by_owner {
        // A same-instance owner's analysis is already shared by key: the reuse step covers it.
        if find_local_user_id(cache, db, settings, &owner, &instance)
            .await?
            .is_some()
        {
            ends.local.extend(rows.iter().map(|r| r.picture_id));
            continue;
        }
        // One ask per key, with any of its rows' tokens; rows without one cannot be asked.
        let mut keys: BTreeMap<String, (Uuid, Vec<Uuid>)> = BTreeMap::new();
        for r in &rows {
            match tokens.get(&r.picture_id) {
                Some(t) => {
                    keys.entry(r.ml_key.clone())
                        .or_insert_with(|| (*t, Vec::new()))
                        .1
                        .push(r.picture_id);
                }
                None => ends.local.push(r.picture_id),
            }
        }
        let subject = &rows[0].username;
        let keys: Vec<(String, (Uuid, Vec<Uuid>))> = keys.into_iter().collect();
        let rows_of = |c: &[(String, (Uuid, Vec<Uuid>))]| -> Vec<Uuid> {
            c.iter().flat_map(|(_, (_, r))| r.clone()).collect()
        };
        let mut chunks = keys.chunks(PULL_BATCH);
        while let Some(chunk) = chunks.next() {
            let req = PicturesMlAnalysesRequest {
                items: chunk
                    .iter()
                    .map(|(ml_key, (picture_token, _))| MlAnalysisRequestItem {
                        picture_token: *picture_token,
                        ml_key: ml_key.clone(),
                    })
                    .collect(),
            };
            let failed = match fed.send(subject, &owner, &instance, req).await {
                Ok(resp) => {
                    let mut answers: HashMap<(Uuid, String), MlAnswer> = resp
                        .items
                        .into_iter()
                        .map(|i| ((i.picture_token, i.ml_key), i.answer))
                        .collect();
                    for (ml_key, (token, pics)) in chunk {
                        match answers.remove(&(*token, ml_key.clone())) {
                            Some(MlAnswer::Analysis(a)) => {
                                if apply(db, settings, ml_key, pics, a, out).await? {
                                    out.analysed += pics.len();
                                } else {
                                    ends.local.extend(pics);
                                }
                            }
                            Some(MlAnswer::Unavailable) => ends.local.extend(pics),
                            Some(MlAnswer::NotYet) | None => ends.retry.extend(pics),
                        }
                    }
                    continue;
                }
                // An incompatible owner (feature 28 §5.4): analyse locally.
                Err(e @ AppError::Custom(426, _)) => {
                    warn!(error = %e, %owner, %instance, "ml pull: incompatible owner");
                    &mut ends.local
                }
                // Anything else (offline, starting, a routing blip): retry later; the 24 h
                // fallback bounds it.
                Err(e) => {
                    warn!(error = %e, %owner, %instance, "ml pull: owner unreachable");
                    &mut ends.retry
                }
            };
            // Not asked again this pass: the rest of this owner's rows end the same way.
            failed.extend(rows_of(chunk));
            chunks.by_ref().for_each(|c| failed.extend(rows_of(c)));
        }
    }
    out.deferred += ends.retry.len();
    out.local += ends.local.len();
    for (ids, local) in [(&ends.retry, false), (&ends.local, true)] {
        if !ids.is_empty() {
            MlRepository::schedule_pull(db, ids, now, local, PULL_RETRY, PULL_LOCAL_AFTER).await?;
        }
    }
    Ok(())
}

/// Record an owner's analysis for `ml_key` on `pictures`, with its hints. `false` when it is
/// invalid (the rows are then analysed locally).
async fn apply(
    db: &PgPool,
    settings: &Settings,
    ml_key: &str,
    pictures: &[Uuid],
    remote: RemoteMlAnalysis,
    out: &mut Pulled,
) -> Result<bool, AppError> {
    let RemoteMlAnalysis {
        mut analysis,
        mut hints,
    } = remote;
    if let Err(e) = ml::validate_remote(&analysis) {
        warn!(error = %e, ml_key, "ml pull: invalid remote analysis");
        return Ok(false);
    }
    // Faces off on this instance: no faces are kept, whoever computed them.
    if !settings.get(keys::ML_FACES_ENABLED) {
        analysis.faces.clear();
        hints.clear();
    }
    let faces = analysis.faces.len();
    let hints: Vec<([f32; 4], HintWho)> = hints
        .into_iter()
        .filter(|h| {
            usize::try_from(h.face_index).is_ok_and(|i| i < faces) && ml::valid_box(&h.bbox)
        })
        .filter_map(|h| Some((h.bbox, valid_hint(h.who)?)))
        .take(faces)
        .collect();
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    let faces = settings.get(keys::ML_FACES_ENABLED);
    let users = record(&mut tx, ml_key, MlOrigin::Remote, &analysis, faces).await?;
    MlRepository::insert_hints(&mut *tx, pictures, ml_key, MODEL_SET, &hints).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    out.users.extend(users);
    Ok(true)
}

/// Hints are untrusted: a well-formed identity, or a non-blank name of tag-label length.
fn valid_hint(who: HintWho) -> Option<HintWho> {
    match who {
        HintWho::Identity(i) => parse_identity(&i).ok().map(HintWho::Identity),
        HintWho::Name(n) => {
            let n = n.trim();
            (!n.is_empty() && n.len() <= 255).then(|| HintWho::Name(n.to_string()))
        }
    }
}
