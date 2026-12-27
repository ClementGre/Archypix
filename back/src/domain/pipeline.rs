//! The picture projection the tagging pipeline evaluates against.
//!
//! Service evaluation (gating + the per-type evaluators) lives in [`crate::domain::tagging`]; the
//! rule predicate engine in [`crate::domain::predicate`]; calendar segmentation in
//! [`crate::domain::segmentation`].

pub mod prune;

use chrono::NaiveDateTime;
use std::collections::HashMap;
use uuid::Uuid;

/// Input fed to the pipeline evaluator for a single picture.
#[derive(Debug, Clone)]
pub struct PipelineInput {
    pub picture_id: Uuid,
    pub captured_at: Option<NaiveDateTime>,
    pub ingested_at: Option<NaiveDateTime>,
    pub updated_at: Option<NaiveDateTime>,
    pub gps_lat: Option<f64>,
    pub gps_lng: Option<f64>,
    pub gps_alt: Option<i32>,
    pub filename: Option<String>,
    // ── Better-rules (feature 13) fields — all Option except the derived `is_owned`. ──
    pub camera_brand: Option<String>,
    pub camera_model: Option<String>,
    pub focal_length_mm: Option<f64>,
    pub f_number: Option<f64>,
    pub iso_speed: Option<i32>,
    /// `exposure_time_num / exposure_time_den` in seconds; `None` if either column is NULL.
    pub exposure_time: Option<f64>,
    pub orientation: Option<i16>,
    pub mime_type: Option<String>,
    pub file_size: Option<i64>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    /// Derived: `remote_picture_id IS NULL` (the picture is owned by this user). Queryable as the
    /// `is_owned` rule field.
    pub is_owned: bool,
    /// Resolved **owner** identity `@username:domain` — the local holder for an owned picture, the
    /// stored origin owner for a received one (`"Unknown"` if unresolvable). Never empty. Queryable as
    /// the (non-nullable) `owner` rule field — a string comparison alongside the `is_owned` boolean.
    pub owner: String,
    /// Resolved **displayed** creator credit (feature 26): `coalesce(creator_override, creator,
    /// owner_default)`. Effectively always `Some` (the owner default backstops it); `None` only when
    /// the owner is unresolvable. Queryable as the (non-nullable) `creator` rule field.
    pub creator: Option<String>,
    /// Zero-shot score of the picture's analysis per rule prompt (feature 40 §11); empty without
    /// an analysis.
    pub concept_scores: HashMap<String, f32>,
    /// Similarity to each rule `similar_to` reference picture (feature 40 §11); empty without an
    /// analysis.
    pub similarities: HashMap<Uuid, f32>,
    /// The people model's solution (feature 40 §11); `None` outside its scope or without one.
    pub people: Option<PeopleFacts>,
    /// The reverse-geocoded GPS position (feature 40 §11), when a rule reads it.
    pub place: Option<crate::domain::geo::Place>,
}

/// A member of the people model on a picture.
#[derive(Debug, Clone, PartialEq)]
pub struct PersonFact {
    pub id: Uuid,
    pub category: Option<String>,
    /// Size of the face; `None` when it is not known which: they always count (feature 44 §3).
    pub size: Option<f64>,
}

impl PersonFact {
    /// Whether a leaf with this `min_face_size` counts them.
    pub fn counts(&self, min: Option<f64>) -> bool {
        min.is_none_or(|min| self.size.is_none_or(|s| s >= min))
    }
}

/// What the people rule leaves read of a picture (feature 40 §11).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PeopleFacts {
    /// Eligible, unflagged faces; `None` before the picture is analysed.
    pub faces: Option<i64>,
    /// Pool faces (eligible, nobody placed).
    pub unknown_faces: Option<i64>,
    pub persons: Vec<PersonFact>,
    /// Merged-away person ids → the live person (rules may name either).
    pub aliases: HashMap<Uuid, Uuid>,
}

impl PeopleFacts {
    /// `id`, through merges.
    pub fn resolve(&self, id: Uuid) -> Uuid {
        self.aliases.get(&id).copied().unwrap_or(id)
    }
}
