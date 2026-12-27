//! The face API (feature 40 §10.5): a picture's faces with their people, and face-level edits
//! (pin, new person, *not a person*, unpin, drawn faces) written through pins, flags, drawn faces
//! and the tag services.

use super::board::{find_people_model, label_taken, people_model};
use super::corrections::reject_under;
use super::{
    LoadedModel, PictureInput, Solution, Tree, load_model, model_groups, primary_tree, trees,
};
use crate::domain::grouping::people::{Face, FaceSuggestion, Pin};
use crate::domain::grouping::{Decisions, How, name_label};
use crate::domain::tag::{TagPath, TagSource};
use crate::repository::grouping::{DrawnFace, GroupingRepository};
use crate::repository::ml::MlRepository;
use crate::repository::picture::PictureRepository;
use crate::repository::pipeline::PipelineRepository;
use crate::repository::tag::TagRepository;
use crate::services::ml::text::TextEncoder;
use crate::services::tag_metadata::set_display_name;
use crate::state::AppState;
use archypix_common::error::{AppError, map_sqlx_error};
use archypix_ml::MODEL_SET;
use serde::{Deserialize, Serialize};
use sqlx::{Connection, PgConnection, PgPool};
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
    /// Drawn by the user: always on a person, no embedding.
    pub drawn: bool,
    /// The nearest other people, best first: none on a drawn or *not a person* face, nor anyone
    /// rejected on the picture.
    pub suggestions: Vec<FaceSuggestion>,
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

/// A face edit's `person`.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum PersonChoice {
    Id(Uuid),
    /// A free name: the label is derived from it, the name kept as the display name.
    New {
        new: String,
    },
    /// `"not_a_person"`.
    Keyword(String),
}

#[derive(Debug, Deserialize)]
pub struct FaceEdit {
    /// `null` unpins and unflags (a drawn face is removed).
    pub person: Option<PersonChoice>,
}

/// `POST /pictures/{id}/faces`: a face the detector missed, on a person.
#[derive(Debug, Deserialize)]
pub struct NewFace {
    pub bbox: [f32; 4],
    pub person: PersonChoice,
}

/// What an edit applies to.
enum Target {
    Detected(Uuid),
    Drawn(Uuid),
    New([f32; 4]),
}

struct Context {
    picture_id: Uuid,
    faces: Vec<Face>,
    drawn: Vec<DrawnFace>,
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
        drawn: GroupingRepository::drawn_faces(db, picture_id).await?,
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

/// The live solve of the picture (§9.2), empty outside the scope: whether it is in scope, the
/// decisions read from its tags, the solution.
async fn solve(
    db: &PgPool,
    loaded: &LoadedModel,
    cx: &Context,
) -> Result<(bool, Decisions, Solution), AppError> {
    let rejected = GroupingRepository::rejections(db, loaded.model.id, Some(&[cx.picture_id]))
        .await?
        .remove(&cx.picture_id)
        .unwrap_or_default();
    let d = loaded.decisions(cx.picture_id, &cx.manual, rejected);
    if !loaded.in_scope(&cx.all_tags) {
        return Ok((false, d, Solution::default()));
    }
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
    let solution = loaded.solve(input, &d);
    Ok((true, d, solution))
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
    let (in_scope, decisions, solution) = match &loaded {
        Some(l) => solve(db, l, &cx).await?,
        None => (true, Decisions::default(), Solution::default()),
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
    let people = loaded.as_ref().and_then(|l| Some((l.groups(), l.people()?)));
    let suggest = |f: &Face, placed: Option<Uuid>| -> Vec<FaceSuggestion> {
        let Some((groups, p)) = people.filter(|_| !flags.contains(&f.id)) else {
            return Vec::new();
        };
        p.suggest(&f.embedding, |id| {
            Some(id) != placed
                && p.pins.get(&f.id) != Some(&Pin::Person(id))
                && !decisions.rejected.contains(&id)
                && groups.get(id).is_some_and(|g| !g.hidden)
        })
    };
    let detected = cx.faces.iter().map(|f| {
        let placed = solution.members.iter().find(|m| m.face_id == Some(f.id));
        FaceView {
            id: f.id,
            index: f.index,
            bbox: f.bbox,
            score: f.score,
            eligible: f.eligible,
            not_a_person: flags.contains(&f.id),
            pin: people.and_then(|(_, p)| p.pins.get(&f.id)).map(|p| match p {
                Pin::Person(id) => PinView {
                    person_id: Some(*id),
                    state: "pinned",
                },
                Pin::Hold => PinView {
                    person_id: None,
                    state: "hold",
                },
            }),
            person: placed.map(|m| {
                let (slug, path) = person(m.group_id);
                Placed {
                    person_id: m.group_id,
                    slug,
                    path,
                    how: m.how,
                    score: m.score,
                }
            }),
            drawn: false,
            suggestions: suggest(f, placed.map(|m| m.group_id)),
        }
    });
    let drawn = cx.drawn.iter().map(|d| {
        let (slug, path) = person(d.person_id);
        FaceView {
            id: d.id,
            index: -1,
            bbox: d.bbox,
            score: 1.0,
            eligible: false,
            not_a_person: false,
            pin: Some(PinView {
                person_id: Some(d.person_id),
                state: "pinned",
            }),
            person: Some(Placed {
                person_id: d.person_id,
                slug,
                path,
                how: How::Pin,
                score: None,
            }),
            drawn: true,
            suggestions: Vec::new(),
        }
    });
    let face_unknown = solution
        .members
        .iter()
        .filter(|m| m.face_id.is_none() && m.how != How::Pin)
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
        faces: detected.chain(drawn).collect(),
        face_unknown,
    })
}

/// `PUT /pictures/{id}/faces/{face_id}` (§10.5) on a detected or a drawn face, in one
/// transaction. Returns the people model id (for the caller's wakes) and the re-solved faces.
pub async fn edit_face(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
    picture_id: Uuid,
    face_id: Uuid,
    edit: FaceEdit,
) -> Result<(Uuid, PictureFaces), AppError> {
    let cx = context(db, user_id, picture_id).await?;
    let target = if cx.faces.iter().any(|f| f.id == face_id) {
        Target::Detected(face_id)
    } else if cx.drawn.iter().any(|d| d.id == face_id) {
        Target::Drawn(face_id)
    } else {
        return Err(AppError::NotFound);
    };
    apply_edit(db, text, user_id, cx, target, edit.person)
        .await
        .map_err(reanalysed)
}

/// After a face write: it may name a person (metadata) and changes the picture's decisions.
pub async fn after_write(state: &AppState, user_id: Uuid, model_id: Option<Uuid>, picture_id: Uuid) {
    crate::services::tag_metadata::bust_cache(state.cache.as_ref(), user_id).await;
    if let Some(model_id) = model_id {
        state.routines.models.wake_pictures(model_id, &[picture_id]);
    }
    state.routines.pipeline.trigger(user_id);
}

/// `POST /pictures/{id}/faces` (§10.5): draw a face on a person.
pub async fn draw_face(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
    picture_id: Uuid,
    face: NewFace,
) -> Result<(Uuid, PictureFaces), AppError> {
    let [x, y, w, h] = face.bbox;
    let unit = |v: f32| (0.0..=1.0).contains(&v);
    if !(unit(x) && unit(y) && w > 0.0 && h > 0.0 && unit(x + w) && unit(y + h)) {
        return Err(AppError::BadRequest(
            "bbox must be [x, y, w, h] within the picture".into(),
        ));
    }
    if matches!(face.person, PersonChoice::Keyword(_)) {
        return Err(AppError::BadRequest(
            "a drawn face is on a person: an id or {\"new\": name}".into(),
        ));
    }
    let cx = context(db, user_id, picture_id).await?;
    apply_edit(
        db,
        text,
        user_id,
        cx,
        Target::New(face.bbox),
        Some(face.person),
    )
    .await
    .map_err(reanalysed)
}

/// `POST /pictures/{id}/faces/not-a-person` (§10.5): every detected face nobody is on and no one
/// is pinned to becomes *not a person*.
pub async fn flag_unknown(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
    picture_id: Uuid,
) -> Result<(Option<Uuid>, PictureFaces), AppError> {
    let cx = context(db, user_id, picture_id).await?;
    if cx.trashed {
        return Err(AppError::Conflict("the picture is in the trash".into()));
    }
    let loaded = load_people(db, text, user_id).await?;
    let solution = match &loaded {
        Some(l) => solve(db, l, &cx).await?.2,
        None => Solution::default(),
    };
    let flags = GroupingRepository::flags(db, user_id).await?;
    let pins = loaded.as_ref().and_then(|l| l.people()).map(|p| &p.pins);
    let unknown: Vec<Uuid> = cx
        .faces
        .iter()
        .map(|f| f.id)
        .filter(|id| !flags.contains(id) && !pins.is_some_and(|p| p.contains_key(id)))
        .filter(|id| !solution.members.iter().any(|m| m.face_id == Some(*id)))
        .collect();
    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    GroupingRepository::set_flags(&mut *tx, user_id, &unknown, true)
        .await
        .map_err(reanalysed)?;
    PipelineRepository::invalidate(&mut *tx, &[picture_id]).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok((
        loaded.map(|l| l.model.id),
        picture_faces(db, text, user_id, picture_id).await?,
    ))
}

async fn apply_edit(
    db: &PgPool,
    text: &Arc<TextEncoder>,
    user_id: Uuid,
    cx: Context,
    target: Target,
    choice: Option<PersonChoice>,
) -> Result<(Uuid, PictureFaces), AppError> {
    let picture_id = cx.picture_id;
    if cx.trashed {
        return Err(AppError::Conflict("the picture is in the trash".into()));
    }
    let model = people_model(db, user_id).await?;
    let model_id = model.id;
    let trees = trees(db, user_id).await?;
    let loaded = load_model(db, text, model, &trees).await?;
    let (_, _, before) = solve(db, &loaded, &cx).await?;
    let previous = match target {
        Target::Detected(id) => before
            .members
            .iter()
            .find(|m| m.face_id == Some(id))
            .map(|m| m.group_id),
        Target::Drawn(id) => cx.drawn.iter().find(|d| d.id == id).map(|d| d.person_id),
        Target::New(_) => None,
    };

    let mut tx = db.begin().await.map_err(map_sqlx_error)?;
    match (choice, &target) {
        (Some(PersonChoice::Keyword(k)), _) if k != "not_a_person" => {
            return Err(AppError::BadRequest(format!(
                "person must be an id, {{\"new\": name}}, \"not_a_person\" or null, not {k:?}"
            )));
        }
        (Some(PersonChoice::Keyword(_)), Target::Detected(id)) => {
            GroupingRepository::set_flags(&mut *tx, user_id, &[*id], true).await?;
            GroupingRepository::delete_pins(&mut *tx, model_id, &[*id]).await?;
        }
        (None, Target::Detected(id)) => {
            GroupingRepository::set_flags(&mut *tx, user_id, &[*id], false).await?;
            GroupingRepository::delete_pins(&mut *tx, model_id, &[*id]).await?;
        }
        // A drawn face without its person is nothing: it goes.
        (Some(PersonChoice::Keyword(_)) | None, Target::Drawn(id)) => {
            GroupingRepository::delete_drawn(&mut *tx, &[*id]).await?;
        }
        (Some(PersonChoice::Keyword(_)) | None, Target::New(_)) => unreachable!("checked"),
        (Some(choice), _) => {
            let person = match choice {
                PersonChoice::Id(id) => loaded
                    .groups()
                    .get(id)
                    .map(|n| n.id)
                    .ok_or(AppError::NotFound)?,
                PersonChoice::New { new } => {
                    create_person(&mut tx, &loaded, &trees, user_id, &new).await?
                }
                PersonChoice::Keyword(_) => unreachable!("matched above"),
            };
            place(&mut tx, &loaded, &cx, &target, person).await?;
            if let Some(cfg) = primary_tree(&trees, model_id).map(|t| &t.config) {
                let (_, _, groups) = model_groups(&mut tx, model_id).await?;
                if let Some(path) = cfg.group_path(&groups, person) {
                    let path = path.as_ltree().to_string();
                    TagRepository::batch_assign(&mut *tx, user_id, &[picture_id], &[path]).await?;
                }
                // On a one-face picture the previous person's manual tag goes, as a rejection.
                let flags = loaded.people().map(|p| &p.flags);
                let faces = cx
                    .faces
                    .iter()
                    .filter(|f| !flags.is_some_and(|fl| fl.contains(&f.id)))
                    .count()
                    + cx.drawn.len()
                    + usize::from(matches!(target, Target::New(_)));
                if let Some(prev) = previous.filter(|p| *p != person && faces == 1) {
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

/// A face replaced meanwhile by a re-analysis (§5.3) is a `409`.
fn reanalysed(e: AppError) -> AppError {
    match e {
        AppError::DatabaseError(code, m) if code == "23503" && m.contains("person_id_fkey") => {
            AppError::Conflict("the person was deleted meanwhile; reload".into())
        }
        AppError::DatabaseError(code, _) if code == "23503" => {
            AppError::Conflict("the picture was re-analysed; reload its faces".into())
        }
        e => e,
    }
}

/// A new top-level person named `name` (§10.4): a free label, the name as its display name at its
/// primary path.
async fn create_person(
    tx: &mut PgConnection,
    loaded: &LoadedModel,
    trees: &[Tree],
    user_id: Uuid,
    name: &str,
) -> Result<Uuid, AppError> {
    let model_id = loaded.model.id;
    // A concurrent create may take the label first: retry past it, in a savepoint.
    let mut lost: Vec<String> = Vec::new();
    let (id, display) = loop {
        let (label, display) = name_label(name, |l| {
            lost.iter().any(|x| x == l) || label_taken(loaded.groups(), trees, model_id, None, l)
        })
        .map_err(AppError::BadRequest)?;
        let mut sp = tx.begin().await.map_err(map_sqlx_error)?;
        let data = serde_json::json!({});
        match GroupingRepository::create_group(&mut *sp, model_id, &label, None, &data).await {
            Ok(g) => {
                sp.commit().await.map_err(map_sqlx_error)?;
                break (g.id, display);
            }
            Err(AppError::Conflict(_)) if lost.len() < 5 => {
                sp.rollback().await.map_err(map_sqlx_error)?;
                lost.push(label);
            }
            Err(e) => return Err(e),
        }
    };
    if let (Some(display), Some(cfg)) = (display, primary_tree(trees, model_id)) {
        let (_, _, groups) = model_groups(&mut *tx, model_id).await?;
        if let Some(path) = cfg.config.group_path(&groups, id) {
            set_display_name(&mut *tx, user_id, path.as_ltree(), Some(display)).await?;
        }
    }
    Ok(id)
}

/// Put `person` on the target face, the one face it holds on the picture.
async fn place(
    tx: &mut PgConnection,
    loaded: &LoadedModel,
    cx: &Context,
    target: &Target,
    person: Uuid,
) -> Result<(), AppError> {
    let model_id = loaded.model.id;
    let pinned: Vec<Uuid> = loaded
        .people()
        .map(|p| {
            cx.faces
                .iter()
                .filter(|f| p.pins.get(&f.id) == Some(&Pin::Person(person)))
                .filter(|f| !matches!(target, Target::Detected(id) if *id == f.id))
                .map(|f| f.id)
                .collect()
        })
        .unwrap_or_default();
    let drawn: Vec<Uuid> = cx
        .drawn
        .iter()
        .filter(|d| d.person_id == person)
        .filter(|d| !matches!(target, Target::Drawn(id) if *id == d.id))
        .map(|d| d.id)
        .collect();
    GroupingRepository::delete_pins(&mut *tx, model_id, &pinned).await?;
    GroupingRepository::delete_drawn(&mut *tx, &drawn).await?;
    match target {
        Target::Detected(id) => {
            GroupingRepository::set_flags(&mut *tx, loaded.model.user_id, &[*id], false).await?;
            GroupingRepository::set_pin(&mut *tx, model_id, *id, Pin::Person(person)).await?;
        }
        Target::Drawn(id) => GroupingRepository::set_drawn_person(&mut *tx, *id, person).await?,
        Target::New(b) => {
            GroupingRepository::insert_drawn(&mut *tx, cx.picture_id, person, b).await?;
        }
    }
    Ok(())
}
