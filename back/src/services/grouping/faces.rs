//! The face API (feature 40 §10.5): a picture's faces with their people, and face-level edits
//! (pin, new person, *not a person*, unpin) written through pins, flags and the tag services.

use super::board::{find_people_model, people_model};
use super::corrections::reject_under;
use super::{LoadedModel, PictureInput, Solution, load_model, model_groups, primary_tree, trees};
use crate::domain::grouping::people::{Face, Pin};
use crate::domain::grouping::{How, parse_slug};
use crate::domain::tag::{TagPath, TagSource};
use crate::repository::grouping::GroupingRepository;
use crate::repository::ml::MlRepository;
use crate::repository::picture::PictureRepository;
use crate::repository::pipeline::PipelineRepository;
use crate::repository::tag::TagRepository;
use crate::services::ml::text::TextEncoder;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_ml::MODEL_SET;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct PinView {
    pub person_id: Option<Uuid>,
    pub state: &'static str,
}

/// The person a face carries, as the solver placed it.
#[derive(Debug, Serialize)]
pub struct Placed {
    pub person_id: Uuid,
    pub slug: String,
    /// In the primary tree, when there is one.
    pub path: Option<String>,
    pub how: How,
    /// Cosine to the person's nearest prototype.
    pub score: Option<f32>,
}

#[derive(Debug, Serialize)]
pub struct FaceView {
    pub id: Uuid,
    pub index: i16,
    /// `[x, y, w, h]`, normalised in the raw-pixel frame.
    pub bbox: [f32; 4],
    pub score: f32,
    pub eligible: bool,
    pub not_a_person: bool,
    pub pin: Option<PinView>,
    pub person: Option<Placed>,
}

#[derive(Debug, Serialize)]
pub struct PersonRef {
    pub person_id: Uuid,
    pub slug: String,
    pub path: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PictureFaces {
    /// `None` until the people model exists.
    pub model_id: Option<Uuid>,
    pub analysed: bool,
    /// In the people model's scope (stored tags).
    pub in_scope: bool,
    pub faces: Vec<FaceView>,
    /// Asserted people placed on no face.
    pub face_unknown: Vec<PersonRef>,
}

/// `PUT /pictures/{id}/faces/{face_id}`'s `person`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum PersonChoice {
    Id(Uuid),
    New {
        new: String,
    },
    /// `"not_a_person"`.
    Keyword(String),
}

#[derive(Debug, Deserialize)]
pub struct FaceEdit {
    /// `null` unpins and unflags.
    pub person: Option<PersonChoice>,
}

struct Context {
    picture_id: Uuid,
    faces: Vec<Face>,
    embedding: Option<Vec<f32>>,
    manual: Vec<TagPath>,
    all_tags: Vec<TagPath>,
    trashed: bool,
}

async fn context(db: &PgPool, user_id: Uuid, picture_id: Uuid) -> Result<Context, AppError> {
    let picture = PictureRepository::find_by_id(db, picture_id)
        .await?
        .filter(|p| p.local_user_id == user_id)
        .ok_or(AppError::NotFound)?;
    let ids = [picture_id];
    let embedding = MlRepository::embeddings(db, &ids, MODEL_SET, None)
        .await?
        .remove(&picture_id);
    let faces = MlRepository::faces(db, &ids, MODEL_SET)
        .await?
        .remove(&picture_id)
        .unwrap_or_default();
    let tags = TagRepository::list_for_picture(db, user_id, picture_id).await?;
    let path = |t: &crate::domain::tag::Tag| TagPath::from_ltree(t.tag_path.as_str());
    Ok(Context {
        picture_id,
        faces,
        embedding,
        manual: tags
            .iter()
            .filter(|t| t.source == TagSource::Manual)
            .map(path)
            .collect(),
        all_tags: tags.iter().map(path).collect(),
        trashed: picture.deleted_at.is_some(),
    })
}

/// The live solve of the picture (§9.2), empty outside the scope.
async fn solve(
    db: &PgPool,
    loaded: &LoadedModel,
    cx: &Context,
) -> Result<(bool, Solution), AppError> {
    if !loaded.in_scope(&cx.all_tags) {
        return Ok((false, Solution::default()));
    }
    let rejected = GroupingRepository::rejections(db, loaded.model.id, Some(&[cx.picture_id]))
        .await?
        .remove(&cx.picture_id)
        .unwrap_or_default();
    let d = loaded.decisions(&cx.manual, rejected);
    let ids = [cx.picture_id];
    let prior = GroupingRepository::derived(db, loaded.model.id, Some(&ids))
        .await?
        .remove(&cx.picture_id)
        .unwrap_or_default();
    let input = PictureInput {
        embedding: cx.embedding.as_deref(),
        faces: cx.embedding.as_ref().map(|_| cx.faces.as_slice()),
        prior: &prior,
    };
    Ok((true, loaded.solve(input, &d)))
}

async fn load_people(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
) -> Result<Option<LoadedModel>, AppError> {
    let Some(model) = find_people_model(db, user_id).await? else {
        return Ok(None);
    };
    let trees = trees(db, user_id).await?;
    Ok(Some(load_model(db, text, model, &trees).await?))
}

/// `GET /pictures/{id}/faces` (§10.5).
pub async fn picture_faces(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
    picture_id: Uuid,
) -> Result<PictureFaces, AppError> {
    let cx = context(db, user_id, picture_id).await?;
    let loaded = load_people(db, text, user_id).await?;
    let flags = GroupingRepository::flags(db, user_id).await?;
    let (in_scope, solution) = match &loaded {
        Some(l) => solve(db, l, &cx).await?,
        None => (true, Solution::default()),
    };
    let person = |id: Uuid| -> (String, Option<String>) {
        let Some(l) = &loaded else {
            return (String::new(), None);
        };
        let slug = l
            .groups()
            .get(id)
            .map(|n| n.slug.clone())
            .unwrap_or_default();
        let path = l
            .primary
            .as_ref()
            .and_then(|c| c.group_path(l.groups(), id))
            .map(|p| p.as_ltree().to_string());
        (slug, path)
    };
    let pins = loaded.as_ref().and_then(|l| l.people()).map(|p| &p.pins);
    let faces = cx
        .faces
        .iter()
        .map(|f| FaceView {
            id: f.id,
            index: f.index,
            bbox: f.bbox,
            score: f.score,
            eligible: f.eligible,
            not_a_person: flags.contains(&f.id),
            pin: pins.and_then(|p| p.get(&f.id)).map(|p| match p {
                Pin::Person(id) => PinView {
                    person_id: Some(*id),
                    state: "pinned",
                },
                Pin::Hold => PinView {
                    person_id: None,
                    state: "hold",
                },
            }),
            person: solution
                .members
                .iter()
                .find(|m| m.face_id == Some(f.id))
                .map(|m| {
                    let (slug, path) = person(m.group_id);
                    Placed {
                        person_id: m.group_id,
                        slug,
                        path,
                        how: m.how,
                        score: m.score,
                    }
                }),
        })
        .collect();
    let face_unknown = solution
        .members
        .iter()
        .filter(|m| m.face_id.is_none())
        .map(|m| {
            let (slug, path) = person(m.group_id);
            PersonRef {
                person_id: m.group_id,
                slug,
                path,
            }
        })
        .collect();
    Ok(PictureFaces {
        model_id: loaded.as_ref().map(|l| l.model.id),
        analysed: cx.embedding.is_some(),
        in_scope,
        faces,
        face_unknown,
    })
}

/// `PUT /pictures/{id}/faces/{face_id}` (§10.5), in one transaction. Returns the people model id
/// (for the caller's wakes) and the re-solved faces. A face replaced meanwhile by a re-analysis
/// (§5.3) is a `409`.
pub async fn edit_face(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
    picture_id: Uuid,
    face_id: Uuid,
    edit: FaceEdit,
) -> Result<(Uuid, PictureFaces), AppError> {
    apply_edit(db, text, user_id, picture_id, face_id, edit)
        .await
        .map_err(|e| match e {
            AppError::DatabaseError(code, _) if code == "23503" => {
                AppError::Conflict("the picture was re-analysed; reload its faces".into())
            }
            e => e,
        })
}

async fn apply_edit(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
    picture_id: Uuid,
    face_id: Uuid,
    edit: FaceEdit,
) -> Result<(Uuid, PictureFaces), AppError> {
    let cx = context(db, user_id, picture_id).await?;
    if !cx.faces.iter().any(|f| f.id == face_id) {
        return Err(AppError::NotFound);
    }
    if cx.trashed {
        return Err(AppError::Conflict("the picture is in the trash".into()));
    }
    let model = people_model(db, user_id).await?;
    let model_id = model.id;
    let trees = trees(db, user_id).await?;
    let loaded = load_model(db, text, model, &trees).await?;
    let primary = primary_tree(&trees, model_id).map(|t| t.config.clone());
    let (_, before) = solve(db, &loaded, &cx).await?;
    let previous = before
        .members
        .iter()
        .find(|m| m.face_id == Some(face_id))
        .map(|m| m.group_id);

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    match edit.person {
        Some(PersonChoice::Keyword(k)) if k == "not_a_person" => {
            GroupingRepository::set_flag(&mut *tx, user_id, face_id, true).await?;
            GroupingRepository::delete_pins(&mut *tx, model_id, &[face_id]).await?;
        }
        Some(PersonChoice::Keyword(k)) => {
            return Err(AppError::BadRequest(format!(
                "person must be an id, {{\"new\": label}}, \"not_a_person\" or null, not {k:?}"
            )));
        }
        None => {
            GroupingRepository::set_flag(&mut *tx, user_id, face_id, false).await?;
            GroupingRepository::delete_pins(&mut *tx, model_id, &[face_id]).await?;
        }
        Some(choice) => {
            let person = match choice {
                PersonChoice::Id(id) => loaded
                    .groups()
                    .get(id)
                    .map(|n| n.id)
                    .ok_or(AppError::NotFound)?,
                PersonChoice::New { new } => {
                    let slug = parse_slug(&new).map_err(AppError::BadRequest)?;
                    let bucket = primary.as_ref().and_then(|c| c.unmatched.as_deref());
                    if loaded.groups().is_level(&slug) || bucket == Some(slug.as_str()) {
                        return Err(AppError::Conflict(format!(
                            "{slug} is a category or the unmatched bucket, not a person"
                        )));
                    }
                    match loaded.groups().child(None, &slug) {
                        Some(n) => n.id,
                        None => {
                            GroupingRepository::create_group(
                                &mut *tx,
                                model_id,
                                &slug,
                                None,
                                &serde_json::json!({}),
                            )
                            .await?
                            .id
                        }
                    }
                }
                PersonChoice::Keyword(_) => unreachable!("matched above"),
            };
            GroupingRepository::set_flag(&mut *tx, user_id, face_id, false).await?;
            // A person sits on one face per picture.
            let others: Vec<Uuid> = loaded
                .people()
                .map(|p| {
                    cx.faces
                        .iter()
                        .filter(|f| {
                            f.id != face_id && p.pins.get(&f.id) == Some(&Pin::Person(person))
                        })
                        .map(|f| f.id)
                        .collect()
                })
                .unwrap_or_default();
            GroupingRepository::delete_pins(&mut *tx, model_id, &others).await?;
            GroupingRepository::set_pin(&mut *tx, model_id, face_id, Pin::Person(person)).await?;
            if let Some(cfg) = &primary {
                let (_, _, groups) = model_groups(&mut tx, model_id).await?;
                if let Some(path) = cfg.group_path(&groups, person) {
                    let path = path.as_ltree().to_string();
                    TagRepository::batch_assign(&mut *tx, user_id, &[picture_id], &[path]).await?;
                }
                // On a one-face picture the previous person's manual tag goes, as a rejection.
                let one_face = cx
                    .faces
                    .iter()
                    .filter(|f| !loaded.people().is_some_and(|p| p.flags.contains(&f.id)))
                    .count()
                    == 1;
                if let Some(prev) = previous.filter(|p| *p != person && one_face) {
                    let stale: Vec<String> = cx
                        .manual
                        .iter()
                        .filter(|t| cfg.resolve(&groups, t).and_then(|r| r.group) == Some(prev))
                        .map(|t| t.as_ltree().to_string())
                        .collect();
                    if !stale.is_empty() {
                        reject_under(&mut tx, user_id, &[picture_id], &stale).await?;
                        TagRepository::batch_remove(&mut *tx, user_id, &[picture_id], &stale)
                            .await?;
                    }
                }
            }
        }
    }
    PipelineRepository::invalidate(&mut *tx, &[picture_id]).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok((
        model_id,
        picture_faces(db, text, user_id, picture_id).await?,
    ))
}
