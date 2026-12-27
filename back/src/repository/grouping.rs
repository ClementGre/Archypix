//! Grouping models, groups, rejections and the derived-member cache (feature 40 §6).

use crate::domain::grouping::people::{HintWho, Pin, bbox_size};
use crate::domain::grouping::{GroupingKind, GroupingModel, How, Member, ModelGroup};
use archypix_common::error::{AppError, map_sqlx_error};
use pgvector::Vector;
use serde_json::Value;
use sqlx::{Executor, PgConnection, Postgres, QueryBuilder, Row};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// A cached member row.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedRow {
    pub picture_id: Uuid,
    pub member: Member,
}

/// One in-scope picture as the model routine reads it.
#[derive(Debug, Clone)]
pub struct ScopedPicture {
    pub id: Uuid,
    pub analysed: bool,
    /// Only when [`ScopeQuery::embeddings`].
    pub embedding: Option<Vec<f32>>,
    /// Manual tags at or under the primary root, oldest first.
    pub manual: Vec<String>,
    pub captured_at: Option<chrono::NaiveDateTime>,
    pub gps: Option<(f64, f64)>,
}

/// What [`GroupingRepository::scoped_page`] reads.
#[derive(Debug, Clone, Copy)]
pub struct ScopeQuery<'a> {
    /// The primary root (manual tags under it are the decisions).
    pub root: Option<&'a str>,
    pub model_set: &'a str,
    pub filter: PageFilter<'a>,
    pub embeddings: bool,
}

/// Which in-scope pictures [`GroupingRepository::scoped_page`] reads.
#[derive(Debug, Clone, Copy)]
pub enum PageFilter<'a> {
    All,
    Ids(&'a [Uuid]),
    /// With a manual tag under the root or a rejection: the model's examples.
    Decided,
    Analysed,
    /// Analysed, with a cached member of this group.
    MembersOf(Uuid),
}

/// Fields a model update changes; `None` leaves one unchanged.
#[derive(Debug, Default)]
pub struct ModelPatch<'a> {
    pub name: Option<&'a str>,
    pub requires: Option<&'a [String]>,
    pub excludes: Option<&'a [String]>,
    pub settings: Option<&'a Value>,
}

/// Fields a group update changes; `None` leaves one unchanged.
#[derive(Debug, Default)]
pub struct GroupPatch<'a> {
    pub slug: Option<&'a str>,
    pub parent_id: Option<Option<Uuid>>,
    pub hidden: Option<bool>,
    /// Replaces `data`, except the routine-owned `probe` / `prototypes` keys (`set_group_data_key`).
    pub data: Option<&'a Value>,
    pub merged_into: Option<Uuid>,
}

/// The scope gates over **stored** tags of `pictures p` (§7): every `requires` arm has a tag at or
/// under it, no tag lies under an `excludes` arm.
pub fn push_scope(q: &mut QueryBuilder<Postgres>, requires: &[String], excludes: &[String]) {
    if !requires.is_empty() {
        q.push(" AND NOT EXISTS (SELECT 1 FROM unnest(")
            .push_bind(requires.to_vec())
            .push(
                "::ltree[]) r WHERE NOT EXISTS (SELECT 1 FROM tags s \
                 WHERE s.picture_id = p.id AND s.tag_path <@ r))",
            );
    }
    if !excludes.is_empty() {
        q.push(" AND NOT EXISTS (SELECT 1 FROM tags s WHERE s.picture_id = p.id AND s.tag_path <@ ANY(")
            .push_bind(excludes.to_vec())
            .push("::ltree[]))");
    }
}

/// A pool face `f` of `pictures p` for the people model (§7.1): eligible, not flagged by the
/// picture's user, not pinned, and no member of the picture placed on it.
pub fn push_pool_face(q: &mut QueryBuilder<Postgres>, model_id: Uuid) {
    q.push(
        " AND f.eligible AND NOT EXISTS (SELECT 1 FROM face_flags ff WHERE ff.face_id = f.id \
         AND ff.user_id = p.local_user_id AND ff.not_a_person) \
         AND NOT EXISTS (SELECT 1 FROM face_pins fp WHERE fp.face_id = f.id AND fp.model_id = ",
    )
    .push_bind(model_id)
    .push(
        ") AND NOT EXISTS (SELECT 1 FROM derived_members dm WHERE dm.face_id = f.id \
         AND dm.picture_id = p.id AND dm.model_id = ",
    )
    .push_bind(model_id)
    .push(")");
}

/// A user-drawn face (§10.5): `[x, y, w, h]` in the raw-pixel frame, always on a person.
#[derive(Debug, Clone)]
pub struct DrawnFace {
    pub id: Uuid,
    pub person_id: Uuid,
    pub bbox: [f32; 4],
}

pub struct GroupingRepository;

impl GroupingRepository {
    // ── Models ───────────────────────────────────────────────────────────────

    #[tracing::instrument(skip(ex, settings))]
    pub async fn create_model<'e, E>(
        ex: E,
        user_id: Uuid,
        kind: GroupingKind,
        name: &str,
        requires: &[String],
        excludes: &[String],
        settings: &Value,
    ) -> Result<GroupingModel, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            GroupingModel,
            r#"INSERT INTO grouping_models (user_id, kind, name, requires, excludes, settings)
               VALUES ($1, $2, $3, $4::text[]::ltree[], $5::text[]::ltree[], $6)
               RETURNING id, user_id, kind AS "kind: GroupingKind", name,
                         requires::text[] AS "requires!", excludes::text[] AS "excludes!",
                         settings, state, created_at, updated_at"#,
            user_id,
            kind as GroupingKind,
            name,
            requires,
            excludes,
            settings,
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }

    #[tracing::instrument(skip(ex))]
    pub async fn list_models<'e, E>(ex: E, user_id: Uuid) -> Result<Vec<GroupingModel>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            GroupingModel,
            r#"SELECT id, user_id, kind AS "kind: GroupingKind", name,
                      requires::text[] AS "requires!", excludes::text[] AS "excludes!",
                      settings, state, created_at, updated_at
               FROM grouping_models WHERE user_id = $1 ORDER BY created_at"#,
            user_id,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// A model by id, whoever owns it (the routine's read).
    #[tracing::instrument(skip(ex))]
    pub async fn get_model<'e, E>(ex: E, model_id: Uuid) -> Result<Option<GroupingModel>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            GroupingModel,
            r#"SELECT id, user_id, kind AS "kind: GroupingKind", name,
                      requires::text[] AS "requires!", excludes::text[] AS "excludes!",
                      settings, state, created_at, updated_at
               FROM grouping_models WHERE id = $1"#,
            model_id,
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)
    }

    #[tracing::instrument(skip(ex, patch))]
    pub async fn update_model<'e, E>(
        ex: E,
        user_id: Uuid,
        model_id: Uuid,
        patch: &ModelPatch<'_>,
    ) -> Result<Option<GroupingModel>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            GroupingModel,
            r#"UPDATE grouping_models SET
                   name = coalesce($3, name),
                   requires = coalesce($4::text[]::ltree[], requires),
                   excludes = coalesce($5::text[]::ltree[], excludes),
                   settings = coalesce($6, settings)
               WHERE id = $1 AND user_id = $2
               RETURNING id, user_id, kind AS "kind: GroupingKind", name,
                         requires::text[] AS "requires!", excludes::text[] AS "excludes!",
                         settings, state, created_at, updated_at"#,
            model_id,
            user_id,
            patch.name,
            patch.requires,
            patch.excludes,
            patch.settings,
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)
    }

    #[tracing::instrument(skip(ex))]
    pub async fn delete_model<'e, E>(ex: E, user_id: Uuid, model_id: Uuid) -> Result<bool, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "DELETE FROM grouping_models WHERE id = $1 AND user_id = $2",
            model_id,
            user_id
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected() > 0)
    }

    /// Users with at least one model (the routine's startup sweep).
    #[tracing::instrument(skip(ex))]
    pub async fn users_with_models<'e, E>(ex: E) -> Result<Vec<Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar!("SELECT DISTINCT user_id FROM grouping_models")
            .fetch_all(ex)
            .await
            .map_err(map_sqlx_error)
    }

    // ── Groups ───────────────────────────────────────────────────────────────

    /// Live groups (not merged away), parents first.
    #[tracing::instrument(skip(ex))]
    pub async fn list_groups<'e, E>(ex: E, model_id: Uuid) -> Result<Vec<ModelGroup>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            ModelGroup,
            r#"SELECT id, model_id, slug, parent_id, hidden, merged_into, member_count,
                      cover_picture_id, cover_focus, data, created_at, updated_at
               FROM model_groups WHERE model_id = $1 AND merged_into IS NULL
               ORDER BY created_at, slug"#,
            model_id,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    #[tracing::instrument(skip(ex, data))]
    pub async fn create_group<'e, E>(
        ex: E,
        model_id: Uuid,
        slug: &str,
        parent_id: Option<Uuid>,
        data: &Value,
    ) -> Result<ModelGroup, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_as!(
            ModelGroup,
            r#"INSERT INTO model_groups (model_id, slug, parent_id, data) VALUES ($1, $2, $3, $4)
               RETURNING id, model_id, slug, parent_id, hidden, merged_into, member_count,
                         cover_picture_id, cover_focus, data, created_at, updated_at"#,
            model_id,
            slug,
            parent_id,
            data,
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Create top-level groups `(slug, data)`, keeping any that already exist (seeding, §7).
    #[tracing::instrument(skip(ex, groups))]
    pub async fn seed_top_groups<'e, E>(
        ex: E,
        model_id: Uuid,
        groups: &[(String, Value)],
    ) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let (slugs, data): (Vec<String>, Vec<Value>) = groups.iter().cloned().unzip();
        let r = sqlx::query!(
            "INSERT INTO model_groups (model_id, slug, data)
             SELECT $1, s, d FROM unnest($2::text[], $3::jsonb[]) AS t(s, d)
             ON CONFLICT (model_id, parent_id, slug) DO NOTHING",
            model_id,
            &slugs,
            &data,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected())
    }

    #[tracing::instrument(skip(ex, patch))]
    pub async fn update_group<'e, E>(
        ex: E,
        model_id: Uuid,
        group_id: Uuid,
        patch: &GroupPatch<'_>,
    ) -> Result<Option<ModelGroup>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let (set_parent, parent) = match patch.parent_id {
            Some(p) => (true, p),
            None => (false, None),
        };
        sqlx::query_as!(
            ModelGroup,
            r#"UPDATE model_groups SET
                   slug = coalesce($3, slug),
                   parent_id = CASE WHEN $4 THEN $5 ELSE parent_id END,
                   hidden = coalesce($6, hidden),
                   data = CASE WHEN $7::jsonb IS NULL THEN data
                               ELSE ($7::jsonb - '{probe,prototypes}'::text[])
                                    || jsonb_strip_nulls(jsonb_build_object(
                                           'probe', data -> 'probe', 'prototypes', data -> 'prototypes'))
                               END,
                   merged_into = coalesce($8, merged_into)
               WHERE id = $1 AND model_id = $2
               RETURNING id, model_id, slug, parent_id, hidden, merged_into, member_count,
                         cover_picture_id, cover_focus, data, created_at, updated_at"#,
            group_id,
            model_id,
            patch.slug,
            set_parent,
            parent,
            patch.hidden,
            patch.data,
            patch.merged_into,
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)
    }

    #[tracing::instrument(skip(ex))]
    pub async fn delete_group<'e, E>(
        ex: E,
        model_id: Uuid,
        group_id: Uuid,
    ) -> Result<bool, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "DELETE FROM model_groups WHERE id = $1 AND model_id = $2",
            group_id,
            model_id
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(r.rows_affected() > 0)
    }

    /// Set every group's `member_count` from the derived cache.
    #[tracing::instrument(skip(ex))]
    pub async fn refresh_member_counts<'e, E>(ex: E, model_id: Uuid) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE model_groups g
                SET member_count = (SELECT count(*) FROM derived_members d WHERE d.group_id = g.id)::int
              WHERE g.model_id = $1",
            model_id,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    // ── Rejections ─────────────────────────────────────────────────────────────

    #[tracing::instrument(skip(ex, pairs))]
    pub async fn insert_rejections<'e, E>(
        ex: E,
        model_id: Uuid,
        pairs: &[(Uuid, Uuid)],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let (pictures, groups): (Vec<Uuid>, Vec<Uuid>) = pairs.iter().copied().unzip();
        sqlx::query!(
            "INSERT INTO rejections (model_id, picture_id, group_id)
             SELECT $1, p, g FROM unnest($2::uuid[], $3::uuid[]) AS t(p, g)
             ON CONFLICT DO NOTHING",
            model_id,
            &pictures,
            &groups,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    #[tracing::instrument(skip(ex, pairs))]
    pub async fn delete_rejections<'e, E>(
        ex: E,
        model_id: Uuid,
        pairs: &[(Uuid, Uuid)],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        if pairs.is_empty() {
            return Ok(());
        }
        let (pictures, groups): (Vec<Uuid>, Vec<Uuid>) = pairs.iter().copied().unzip();
        sqlx::query!(
            "DELETE FROM rejections r USING unnest($2::uuid[], $3::uuid[]) AS t(p, g)
              WHERE r.model_id = $1 AND r.picture_id = t.p AND r.group_id = t.g",
            model_id,
            &pictures,
            &groups,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Rejections per picture; `None` loads the whole model.
    #[tracing::instrument(skip(ex, picture_ids))]
    pub async fn rejections<'e, E>(
        ex: E,
        model_id: Uuid,
        picture_ids: Option<&[Uuid]>,
    ) -> Result<HashMap<Uuid, HashSet<Uuid>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT picture_id, group_id FROM rejections
              WHERE model_id = $1 AND ($2::uuid[] IS NULL OR picture_id = ANY($2))",
            model_id,
            picture_ids as Option<&[Uuid]>,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
        for r in rows {
            out.entry(r.picture_id).or_default().insert(r.group_id);
        }
        Ok(out)
    }

    // ── Derived members ────────────────────────────────────────────────────────

    /// Cached members per picture; `None` loads the whole model.
    #[tracing::instrument(skip(ex, picture_ids))]
    pub async fn derived<'e, E>(
        ex: E,
        model_id: Uuid,
        picture_ids: Option<&[Uuid]>,
    ) -> Result<HashMap<Uuid, Vec<Member>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT picture_id, group_id, how, score, face_id, anchored FROM derived_members
              WHERE model_id = $1 AND ($2::uuid[] IS NULL OR picture_id = ANY($2))",
            model_id,
            picture_ids as Option<&[Uuid]>,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<Uuid, Vec<Member>> = HashMap::new();
        for r in rows {
            out.entry(r.picture_id).or_default().push(Member {
                group_id: r.group_id,
                how: How::parse(&r.how).unwrap_or(How::Auto),
                score: r.score,
                face_id: r.face_id,
                anchored: r.anchored,
            });
        }
        Ok(out)
    }

    /// Replace the cached members of `picture_ids` with `rows`.
    #[tracing::instrument(skip(ex, picture_ids, rows), fields(pictures = picture_ids.len()))]
    pub async fn replace_derived<'e, E>(
        ex: E,
        model_id: Uuid,
        picture_ids: &[Uuid],
        rows: &[DerivedRow],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let pics: Vec<Uuid> = rows.iter().map(|r| r.picture_id).collect();
        let groups: Vec<Uuid> = rows.iter().map(|r| r.member.group_id).collect();
        let hows: Vec<&str> = rows.iter().map(|r| r.member.how.as_str()).collect();
        let scores: Vec<Option<f32>> = rows.iter().map(|r| r.member.score).collect();
        let faces: Vec<Option<Uuid>> = rows.iter().map(|r| r.member.face_id).collect();
        let anchored: Vec<bool> = rows.iter().map(|r| r.member.anchored).collect();
        sqlx::query!(
            r#"WITH gone AS (
                   DELETE FROM derived_members WHERE model_id = $1 AND picture_id = ANY($2))
               INSERT INTO derived_members (model_id, picture_id, group_id, how, score, face_id, anchored)
               SELECT $1, t.p, t.g, t.h, t.s, t.f, t.a
                 FROM unnest($3::uuid[], $4::uuid[], $5::text[], $6::real[], $7::uuid[], $8::bool[])
                      AS t(p, g, h, s, f, a)
               ON CONFLICT (model_id, picture_id, group_id)
               DO UPDATE SET how = EXCLUDED.how, score = EXCLUDED.score, face_id = EXCLUDED.face_id,
                             anchored = EXCLUDED.anchored"#,
            model_id,
            picture_ids,
            &pics,
            &groups,
            &hows as &[&str],
            &scores as &[Option<f32>],
            &faces as &[Option<Uuid>],
            &anchored,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Move a merged group's decisions (rejections, pins) and cache onto its target (§10.4).
    #[tracing::instrument(skip(ex))]
    pub async fn move_group_rows<'e, E>(
        ex: E,
        model_id: Uuid,
        from: Uuid,
        into: Uuid,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            r#"WITH r AS (
                   INSERT INTO rejections (model_id, picture_id, group_id, created_at)
                   SELECT model_id, picture_id, $3, created_at FROM rejections
                    WHERE model_id = $1 AND group_id = $2
                   ON CONFLICT DO NOTHING),
               rd AS (DELETE FROM rejections WHERE model_id = $1 AND group_id = $2),
               -- One pin per person and picture: a `from` pin next to an `into` pin goes.
               dup AS (
                   DELETE FROM face_pins fp USING ml_faces f
                    WHERE fp.model_id = $1 AND fp.person_id = $2 AND f.id = fp.face_id
                      AND EXISTS (SELECT 1 FROM face_pins q JOIN ml_faces g ON g.id = q.face_id
                                   WHERE q.model_id = $1 AND q.person_id = $3
                                     AND g.analysis_id = f.analysis_id)),
               pins AS (
                   UPDATE face_pins fp SET person_id = $3 FROM ml_faces f
                    WHERE fp.model_id = $1 AND fp.person_id = $2 AND f.id = fp.face_id
                      AND NOT EXISTS (SELECT 1 FROM face_pins q JOIN ml_faces g ON g.id = q.face_id
                                       WHERE q.model_id = $1 AND q.person_id = $3
                                         AND g.analysis_id = f.analysis_id)),
               -- A drawn face of `from` goes where `into` already has a drawn or pinned face.
               uf_dup AS (
                   SELECT u.id FROM user_faces u
                    WHERE u.person_id = $2
                      AND (EXISTS (SELECT 1 FROM user_faces v
                                    WHERE v.person_id = $3 AND v.picture_id = u.picture_id)
                        OR EXISTS (SELECT 1 FROM face_pins q
                                     JOIN ml_faces g ON g.id = q.face_id
                                     JOIN ml_analyses a ON a.id = g.analysis_id
                                     JOIN pictures p ON p.ml_key = a.ml_key
                                    WHERE q.model_id = $1 AND q.person_id IN ($2, $3)
                                      AND p.id = u.picture_id))),
               ufd AS (DELETE FROM user_faces WHERE id IN (SELECT id FROM uf_dup)),
               uf AS (UPDATE user_faces SET person_id = $3
                       WHERE person_id = $2 AND id NOT IN (SELECT id FROM uf_dup)),
               d AS (
                   INSERT INTO derived_members (model_id, picture_id, group_id, face_id, how, score, anchored)
                   SELECT model_id, picture_id, $3, face_id, how, score, anchored FROM derived_members
                    WHERE model_id = $1 AND group_id = $2
                   ON CONFLICT DO NOTHING)
               DELETE FROM derived_members WHERE model_id = $1 AND group_id = $2"#,
            model_id,
            from,
            into,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// The face box of a cached member placed on a face (people), else `None`.
    #[tracing::instrument(skip(ex))]
    pub async fn member_face_box<'e, E>(
        ex: E,
        model_id: Uuid,
        picture_id: Uuid,
        group_id: Uuid,
    ) -> Result<Option<Vec<f32>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar!(
            "SELECT f.bbox FROM derived_members d JOIN ml_faces f ON f.id = d.face_id
              WHERE d.model_id = $1 AND d.picture_id = $2 AND d.group_id = $3",
            model_id,
            picture_id,
            group_id,
        )
        .fetch_optional(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// Pictures holding a cached member of `group_ids` (any, when empty).
    #[tracing::instrument(skip(ex, group_ids))]
    pub async fn member_pictures<'e, E>(
        ex: E,
        model_id: Uuid,
        group_ids: &[Uuid],
    ) -> Result<Vec<Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar!(
            "SELECT DISTINCT picture_id FROM derived_members
              WHERE model_id = $1 AND (cardinality($2::uuid[]) = 0 OR group_id = ANY($2))",
            model_id,
            group_ids,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)
    }

    /// The owner hints (§14) on the faces `group_ids`' cached members sit on: `(group, who)` per face.
    #[tracing::instrument(skip(ex, group_ids))]
    pub async fn member_hints<'e, E>(
        ex: E,
        model_id: Uuid,
        group_ids: &[Uuid],
    ) -> Result<Vec<(Uuid, HintWho)>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT dm.group_id, h.identity, h.name FROM derived_members dm
               JOIN ml_face_hints h ON h.picture_id = dm.picture_id AND h.face_id = dm.face_id
              WHERE dm.model_id = $1 AND dm.group_id = ANY($2)",
            model_id,
            group_ids,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let who = r.identity.map(HintWho::Identity).or(r.name.map(HintWho::Name))?;
                Some((r.group_id, who))
            })
            .collect())
    }

    /// Set (`Some`) or remove (`None`) one key of a group's `data`, leaving the others alone.
    #[tracing::instrument(skip(ex, value))]
    pub async fn set_group_data_key<'e, E>(
        ex: E,
        model_id: Uuid,
        group_id: Uuid,
        key: &str,
        value: Option<&Value>,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE model_groups
                SET data = CASE WHEN $4::jsonb IS NULL THEN data - $3
                                ELSE jsonb_set(data, ARRAY[$3], $4::jsonb) END
              WHERE id = $1 AND model_id = $2",
            group_id,
            model_id,
            key,
            value,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Set every group's derived cover (§12) to its best-scored live member, focused on its face
    /// when it has one; a person's is its main prototype's face, else its best eligible face.
    /// Non-sensitive members first (feature 38), here and in the timeline covers.
    #[tracing::instrument(skip(ex))]
    pub async fn refresh_covers<'e, E>(ex: E, model_id: Uuid) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            r#"WITH sens AS MATERIALIZED (
                 SELECT picture_id FROM sensitive_pictures(
                     (SELECT user_id FROM grouping_models WHERE id = $1)))
               UPDATE model_groups g SET cover_picture_id = c.picture_id, cover_focus = c.bbox
                 FROM model_groups g2
                 LEFT JOIN LATERAL (
                     SELECT d.picture_id, f.bbox FROM derived_members d
                       JOIN pictures p ON p.id = d.picture_id AND p.deleted_at IS NULL
                       LEFT JOIN ml_faces f ON f.id = d.face_id
                       LEFT JOIN sens s ON s.picture_id = d.picture_id
                      WHERE d.group_id = g2.id
                      ORDER BY s.picture_id IS NOT NULL,
                               coalesce(f.id::text = g2.data -> 'prototypes' -> 0 ->> 'face', false) DESC,
                               f.eligible DESC NULLS LAST, d.score DESC NULLS LAST, d.picture_id
                      LIMIT 1) c ON true
                WHERE g.id = g2.id AND g2.model_id = $1
                  AND (g.cover_picture_id IS DISTINCT FROM c.picture_id
                       OR g.cover_focus IS DISTINCT FROM c.bbox)"#,
            model_id,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Timeline covers (§12): an event's temporal middle, a zone's spatial centre, then a series
    /// takes its latest event's non-sensitive cover.
    #[tracing::instrument(skip(conn))]
    pub async fn refresh_timeline_covers(
        conn: &mut PgConnection,
        model_id: Uuid,
    ) -> Result<(), AppError> {
        sqlx::query!(
            r#"WITH sens AS MATERIALIZED (
                 SELECT picture_id FROM sensitive_pictures(
                     (SELECT user_id FROM grouping_models WHERE id = $1)))
               UPDATE model_groups g SET cover_picture_id = c.picture_id, cover_focus = NULL
                 FROM model_groups g2
                 LEFT JOIN LATERAL (
                     SELECT d.picture_id FROM derived_members d
                       JOIN pictures p ON p.id = d.picture_id AND p.deleted_at IS NULL
                       LEFT JOIN sens s ON s.picture_id = d.picture_id
                      WHERE d.group_id = g2.id
                      ORDER BY s.picture_id IS NOT NULL,
                               CASE WHEN g2.data ->> 'kind' = 'zone' THEN
                                   (p.gps_lat - (g2.data -> 'place' ->> 'lat')::float8) ^ 2
                                   + ((mod((p.gps_lng - (g2.data -> 'place' ->> 'lng')::float8
                                            + 540)::numeric, 360)::float8 - 180)
                                      * cos(radians(p.gps_lat))) ^ 2
                               ELSE abs(extract(epoch FROM p.captured_at - (
                                   (g2.data ->> 'starts_at')::timestamp
                                   + ((g2.data ->> 'ends_at')::timestamp
                                      - (g2.data ->> 'starts_at')::timestamp) / 2)))
                               END NULLS LAST, d.picture_id
                      LIMIT 1) c ON true
                WHERE g.id = g2.id AND g2.model_id = $1 AND g2.data ->> 'kind' <> 'series'
                  AND (g.cover_picture_id IS DISTINCT FROM c.picture_id OR g.cover_focus IS NOT NULL)"#,
            model_id,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        sqlx::query!(
            r#"WITH sens AS MATERIALIZED (
                 SELECT picture_id FROM sensitive_pictures(
                     (SELECT user_id FROM grouping_models WHERE id = $1)))
               UPDATE model_groups s SET cover_picture_id = c.cover
                 FROM model_groups s2
                 LEFT JOIN LATERAL (
                     SELECT e.cover_picture_id AS cover FROM model_groups e
                       LEFT JOIN sens x ON x.picture_id = e.cover_picture_id
                      WHERE e.parent_id = s2.id AND e.merged_into IS NULL
                      ORDER BY e.cover_picture_id IS NULL, x.picture_id IS NOT NULL,
                               e.data ->> 'starts_at' DESC NULLS LAST, e.id LIMIT 1) c ON true
                WHERE s.id = s2.id AND s2.model_id = $1 AND s2.data ->> 'kind' = 'series'
                  AND s.cover_picture_id IS DISTINCT FROM c.cover"#,
            model_id,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Merge `state`'s top-level keys into a model's `state` (keys it lacks are kept).
    #[tracing::instrument(skip(ex, state))]
    pub async fn set_model_state<'e, E>(
        ex: E,
        model_id: Uuid,
        state: &Value,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE grouping_models SET state = state || $2 WHERE id = $1",
            model_id,
            state
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Remove `items` from the array `state->field` of a model (one statement: concurrent appends
    /// are kept).
    #[tracing::instrument(skip(ex, items), fields(items = items.len()))]
    pub async fn remove_model_state_items<'e, E>(
        ex: E,
        model_id: Uuid,
        field: &str,
        items: &[String],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE grouping_models
             SET state = jsonb_set(state, ARRAY[$2::text], COALESCE(
                 (SELECT jsonb_agg(k) FROM jsonb_array_elements_text(state -> $2) k
                  WHERE k <> ALL($3)), '[]'::jsonb))
             WHERE id = $1 AND state ? $2",
            model_id,
            field,
            items
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Append `item` to the array `state->field` of a model, once.
    #[tracing::instrument(skip(ex))]
    pub async fn add_model_state_item<'e, E>(
        ex: E,
        model_id: Uuid,
        field: &str,
        item: &str,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE grouping_models
             SET state = jsonb_set(state, ARRAY[$2::text],
                                   COALESCE(state -> $2, '[]'::jsonb) || to_jsonb($3::text))
             WHERE id = $1 AND NOT COALESCE(state -> $2, '[]'::jsonb) ? $3",
            model_id,
            field,
            item
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    // ── People decisions: pins and flags (§6, §7.1) ──────────────────────────────

    /// The model's pins, by face.
    #[tracing::instrument(skip(ex))]
    pub async fn pins<'e, E>(ex: E, model_id: Uuid) -> Result<HashMap<Uuid, Pin>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT face_id, person_id FROM face_pins WHERE model_id = $1",
            model_id
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|r| (r.face_id, r.person_id.map_or(Pin::Hold, Pin::Person)))
            .collect())
    }

    #[tracing::instrument(skip(ex))]
    pub async fn set_pin<'e, E>(
        ex: E,
        model_id: Uuid,
        face_id: Uuid,
        pin: Pin,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let (person, state) = match pin {
            Pin::Person(p) => (Some(p), "pinned"),
            Pin::Hold => (None, "hold"),
        };
        sqlx::query!(
            "INSERT INTO face_pins (model_id, face_id, person_id, state) VALUES ($1, $2, $3, $4)
             ON CONFLICT (model_id, face_id)
             DO UPDATE SET person_id = EXCLUDED.person_id, state = EXCLUDED.state",
            model_id,
            face_id,
            person,
            state,
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    #[tracing::instrument(skip(ex, face_ids))]
    pub async fn delete_pins<'e, E>(
        ex: E,
        model_id: Uuid,
        face_ids: &[Uuid],
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "DELETE FROM face_pins WHERE model_id = $1 AND face_id = ANY($2)",
            model_id,
            face_ids
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Drop the pins and drawn faces of `(picture, person)` pairs (pins on the pictures' current
    /// faces); with `hold`,
    /// the faces those people were placed on get a hold pin instead (§7.1 `after_removal`).
    #[tracing::instrument(skip(conn, pairs))]
    pub async fn unpin_removed(
        conn: &mut PgConnection,
        model_id: Uuid,
        model_set: &str,
        pairs: &[(Uuid, Uuid)],
        hold: bool,
    ) -> Result<(), AppError> {
        let (pictures, groups): (Vec<Uuid>, Vec<Uuid>) = pairs.iter().copied().unzip();
        sqlx::query!(
            "DELETE FROM face_pins fp
              USING unnest($3::uuid[], $4::uuid[]) AS t(pic, grp), pictures p, ml_analyses a, ml_faces f
              WHERE fp.model_id = $1 AND fp.person_id = t.grp AND p.id = t.pic
                AND a.ml_key = p.ml_key AND a.model_set = $2
                AND f.analysis_id = a.id AND fp.face_id = f.id",
            model_id,
            model_set,
            &pictures,
            &groups,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        sqlx::query!(
            "DELETE FROM user_faces uf USING unnest($1::uuid[], $2::uuid[]) AS t(pic, grp)
              WHERE uf.picture_id = t.pic AND uf.person_id = t.grp",
            &pictures,
            &groups,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_sqlx_error)?;
        if hold {
            sqlx::query!(
                "INSERT INTO face_pins (model_id, face_id, state)
                 SELECT DISTINCT $1::uuid, d.face_id, 'hold' FROM derived_members d
                   JOIN unnest($2::uuid[], $3::uuid[]) AS t(pic, grp)
                     ON d.picture_id = t.pic AND d.group_id = t.grp
                  WHERE d.model_id = $1 AND d.face_id IS NOT NULL
                 ON CONFLICT (model_id, face_id) DO NOTHING",
                model_id,
                &pictures,
                &groups,
            )
            .execute(&mut *conn)
            .await
            .map_err(map_sqlx_error)?;
        }
        Ok(())
    }

    /// The user's *not a person* faces.
    #[tracing::instrument(skip(ex))]
    pub async fn flags<'e, E>(ex: E, user_id: Uuid) -> Result<HashSet<Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let ids = sqlx::query_scalar!(
            "SELECT face_id FROM face_flags WHERE user_id = $1 AND not_a_person",
            user_id
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(ids.into_iter().collect())
    }

    /// Flag (`true`) or unflag faces as *not a person*.
    #[tracing::instrument(skip(ex, face_ids))]
    pub async fn set_flags<'e, E>(
        ex: E,
        user_id: Uuid,
        face_ids: &[Uuid],
        flagged: bool,
    ) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        if flagged {
            sqlx::query!(
                "INSERT INTO face_flags (user_id, face_id) SELECT $1, unnest($2::uuid[])
                 ON CONFLICT (user_id, face_id) DO UPDATE SET not_a_person = true",
                user_id,
                face_ids
            )
            .execute(ex)
            .await
        } else {
            sqlx::query!(
                "DELETE FROM face_flags WHERE user_id = $1 AND face_id = ANY($2)",
                user_id,
                face_ids
            )
            .execute(ex)
            .await
        }
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// The persons on the model's drawn faces with the face sizes, by picture (§10.5).
    #[tracing::instrument(skip(ex))]
    pub async fn drawn_people<'e, E>(
        ex: E,
        model_id: Uuid,
    ) -> Result<HashMap<Uuid, Vec<(Uuid, f64)>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT uf.picture_id, uf.person_id, uf.bbox FROM user_faces uf
               JOIN model_groups g ON g.id = uf.person_id
              WHERE g.model_id = $1 ORDER BY uf.created_at",
            model_id
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<Uuid, Vec<(Uuid, f64)>> = HashMap::new();
        for r in rows {
            let size = bbox_size(r.bbox.try_into().unwrap_or_default());
            out.entry(r.picture_id).or_default().push((r.person_id, size));
        }
        Ok(out)
    }

    /// A picture's drawn faces, oldest first.
    #[tracing::instrument(skip(ex))]
    pub async fn drawn_faces<'e, E>(ex: E, picture_id: Uuid) -> Result<Vec<DrawnFace>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT id, person_id, bbox FROM user_faces WHERE picture_id = $1 ORDER BY created_at",
            picture_id
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows
            .into_iter()
            .map(|r| DrawnFace {
                id: r.id,
                person_id: r.person_id,
                bbox: r.bbox.try_into().unwrap_or_default(),
            })
            .collect())
    }

    #[tracing::instrument(skip(ex, bbox))]
    pub async fn insert_drawn<'e, E>(
        ex: E,
        picture_id: Uuid,
        person_id: Uuid,
        bbox: &[f32],
    ) -> Result<Uuid, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query_scalar!(
            "INSERT INTO user_faces (picture_id, person_id, bbox) VALUES ($1, $2, $3) RETURNING id",
            picture_id,
            person_id,
            bbox,
        )
        .fetch_one(ex)
        .await
        .map_err(map_sqlx_error)
    }

    #[tracing::instrument(skip(ex))]
    pub async fn set_drawn_person<'e, E>(ex: E, id: Uuid, person_id: Uuid) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            "UPDATE user_faces SET person_id = $2 WHERE id = $1",
            id,
            person_id
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    #[tracing::instrument(skip(ex, ids))]
    pub async fn delete_drawn<'e, E>(ex: E, ids: &[Uuid]) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!("DELETE FROM user_faces WHERE id = ANY($1)", ids)
            .execute(ex)
            .await
            .map_err(map_sqlx_error)?;
        Ok(())
    }

    #[tracing::instrument(skip(ex))]
    pub async fn delete_flags<'e, E>(ex: E, user_id: Uuid) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!("DELETE FROM face_flags WHERE user_id = $1", user_id)
            .execute(ex)
            .await
            .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// The anchored faces (prototype material, §7.1) of `persons` on live pictures.
    #[tracing::instrument(skip(ex, persons), fields(persons = persons.len()))]
    pub async fn anchored_faces<'e, E>(
        ex: E,
        model_id: Uuid,
        persons: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<(Uuid, Vec<f32>)>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows: Vec<(Uuid, Uuid, Vector)> = sqlx::query_as(
            "SELECT DISTINCT d.group_id, f.id, f.embedding::vector FROM derived_members d
               JOIN ml_faces f ON f.id = d.face_id
               JOIN pictures p ON p.id = d.picture_id AND p.deleted_at IS NULL
              WHERE d.model_id = $1 AND d.anchored AND d.group_id = ANY($2)",
        )
        .bind(model_id)
        .bind(persons)
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<Uuid, Vec<(Uuid, Vec<f32>)>> = HashMap::new();
        for (g, f, v) in rows {
            out.entry(g).or_default().push((f, v.to_vec()));
        }
        Ok(out)
    }

    /// The model's live in-scope pictures with a face within `min_sim` (cosine) of any of
    /// `vectors`: one exact scan over the user's faces.
    #[tracing::instrument(skip(ex, model, vectors), fields(vectors = vectors.len()))]
    pub async fn pictures_near<'e, E>(
        ex: E,
        model: &GroupingModel,
        model_set: &str,
        vectors: &[Vec<f32>],
        min_sim: f32,
    ) -> Result<Vec<Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        if vectors.is_empty() {
            return Ok(Vec::new());
        }
        let texts: Vec<String> = vectors
            .iter()
            .map(|v| {
                format!(
                    "[{}]",
                    v.iter().map(f32::to_string).collect::<Vec<_>>().join(",")
                )
            })
            .collect();
        let mut q = QueryBuilder::<Postgres>::new(
            "SELECT DISTINCT p.id FROM pictures p \
             JOIN ml_analyses a ON a.ml_key = p.ml_key AND a.model_set = ",
        );
        q.push_bind(model_set.to_string())
            .push(" JOIN ml_faces f ON f.analysis_id = a.id WHERE p.local_user_id = ")
            .push_bind(model.user_id)
            .push(" AND p.deleted_at IS NULL AND EXISTS (SELECT 1 FROM unnest(")
            .push_bind(texts)
            .push("::text[]) t(v) WHERE f.embedding <=> t.v::halfvec <= ")
            .push_bind(1.0 - f64::from(min_sim))
            .push(")");
        push_scope(&mut q, &model.requires, &model.excludes);
        q.build_query_scalar()
            .fetch_all(ex)
            .await
            .map_err(map_sqlx_error)
    }

    /// Merged-away groups → the live group their `merged_into` chain ends in.
    #[tracing::instrument(skip(ex))]
    pub async fn merged_into<'e, E>(ex: E, model_id: Uuid) -> Result<HashMap<Uuid, Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            r#"WITH RECURSIVE c(id, target) AS (
                   SELECT id, merged_into FROM model_groups
                    WHERE model_id = $1 AND merged_into IS NOT NULL
                   UNION
                   SELECT c.id, g.merged_into FROM c JOIN model_groups g ON g.id = c.target
                    WHERE g.merged_into IS NOT NULL)
               SELECT c.id AS "id!", c.target AS "target!" FROM c
                 JOIN model_groups g ON g.id = c.target AND g.merged_into IS NULL"#,
            model_id
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(rows.into_iter().map(|r| (r.id, r.target)).collect())
    }

    /// The current faces of the pictures where `persons` are rejected, per person.
    #[tracing::instrument(skip(ex, persons))]
    pub async fn rejected_faces<'e, E>(
        ex: E,
        model_id: Uuid,
        model_set: &str,
        persons: &[Uuid],
    ) -> Result<HashMap<Uuid, HashSet<Uuid>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT r.group_id, f.id FROM rejections r
               JOIN pictures p ON p.id = r.picture_id
               JOIN ml_analyses a ON a.ml_key = p.ml_key AND a.model_set = $2
               JOIN ml_faces f ON f.analysis_id = a.id
              WHERE r.model_id = $1 AND r.group_id = ANY($3)",
            model_id,
            model_set,
            persons,
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
        for r in rows {
            out.entry(r.group_id).or_default().insert(r.id);
        }
        Ok(out)
    }

    /// Pool face ids (§7.1) of the model's live in-scope pictures, the most recently ingested
    /// first: eligible, unflagged, unpinned, and no member placed on them.
    #[tracing::instrument(skip(ex, model))]
    pub async fn pool_faces<'e, E>(
        ex: E,
        model: &GroupingModel,
        model_set: &str,
        limit: i64,
    ) -> Result<Vec<Uuid>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let mut q = QueryBuilder::<Postgres>::new(
            "SELECT f.id FROM pictures p \
             JOIN ml_analyses a ON a.ml_key = p.ml_key AND a.model_set = ",
        );
        q.push_bind(model_set.to_string())
            .push(" JOIN ml_faces f ON f.analysis_id = a.id WHERE p.local_user_id = ")
            .push_bind(model.user_id)
            .push(" AND p.deleted_at IS NULL");
        push_pool_face(&mut q, model.id);
        push_scope(&mut q, &model.requires, &model.excludes);
        q.push(" ORDER BY p.ingested_at DESC, f.id LIMIT ")
            .push_bind(limit);
        q.build_query_scalar()
            .fetch_all(ex)
            .await
            .map_err(map_sqlx_error)
    }

    /// Face-unknown members (asserted, no face): person → pictures.
    #[tracing::instrument(skip(ex))]
    pub async fn face_unknown<'e, E>(
        ex: E,
        model_id: Uuid,
    ) -> Result<HashMap<Uuid, Vec<Uuid>>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let rows = sqlx::query!(
            "SELECT d.group_id, d.picture_id FROM derived_members d
               JOIN pictures p ON p.id = d.picture_id AND p.deleted_at IS NULL
              WHERE d.model_id = $1 AND d.face_id IS NULL AND d.how = 'manual'",
            model_id
        )
        .fetch_all(ex)
        .await
        .map_err(map_sqlx_error)?;
        let mut out: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        for r in rows {
            out.entry(r.group_id).or_default().push(r.picture_id);
        }
        Ok(out)
    }

    /// One page of the user's live in-scope pictures matching `q.filter`, after `after` (by id),
    /// with the manual tags under `q.root`. Ids are random (v4): a page is a sample.
    #[tracing::instrument(skip(ex, model, sq))]
    pub async fn scoped_page<'e, E>(
        ex: E,
        model: &GroupingModel,
        sq: &ScopeQuery<'_>,
        after: Uuid,
        limit: i64,
    ) -> Result<Vec<ScopedPicture>, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let root = sq.root.map(str::to_string);
        let mut q = QueryBuilder::<Postgres>::new(
            "SELECT p.id, p.captured_at, p.gps_lat, p.gps_lng, a.id IS NOT NULL AS analysed, ",
        );
        q.push(if sq.embeddings {
            "a.embedding::vector"
        } else {
            "NULL::vector"
        })
        .push(
            " AS embedding, coalesce((SELECT array_agg(t.tag_path::text ORDER BY t.assigned_at) FROM tags t \
             WHERE t.picture_id = p.id AND t.source = 'manual' AND t.tag_path <@ ",
        )
        .push_bind(root.clone())
        .push(
            "::ltree), '{}') AS manual FROM pictures p \
             LEFT JOIN ml_analyses a ON a.ml_key = p.ml_key AND a.model_set = ",
        )
        .push_bind(sq.model_set.to_string())
        .push(" WHERE p.local_user_id = ")
        .push_bind(model.user_id)
        .push(" AND p.deleted_at IS NULL AND p.id > ")
        .push_bind(after);
        match sq.filter {
            PageFilter::All => {}
            PageFilter::Ids(ids) => {
                q.push(" AND p.id = ANY(").push_bind(ids.to_vec()).push(")");
            }
            PageFilter::Decided => {
                q.push(
                    " AND (EXISTS (SELECT 1 FROM tags t WHERE t.picture_id = p.id \
                     AND t.source = 'manual' AND t.tag_path <@ ",
                )
                .push_bind(root)
                .push(
                    "::ltree) OR EXISTS (SELECT 1 FROM rejections r WHERE r.picture_id = p.id \
                     AND r.model_id = ",
                )
                .push_bind(model.id)
                .push("))");
            }
            PageFilter::Analysed => {
                q.push(" AND a.id IS NOT NULL");
            }
            PageFilter::MembersOf(group) => {
                q.push(
                    " AND a.id IS NOT NULL AND EXISTS (SELECT 1 FROM derived_members d \
                     WHERE d.picture_id = p.id AND d.group_id = ",
                )
                .push_bind(group)
                .push(")");
            }
        }
        push_scope(&mut q, &model.requires, &model.excludes);
        q.push(" ORDER BY p.id LIMIT ").push_bind(limit);
        let rows = q.build().fetch_all(ex).await.map_err(map_sqlx_error)?;
        rows.into_iter()
            .map(|r| {
                let embedding: Option<Vector> = r.try_get("embedding")?;
                let lat: Option<f64> = r.try_get("gps_lat")?;
                let lng: Option<f64> = r.try_get("gps_lng")?;
                Ok(ScopedPicture {
                    captured_at: r.try_get("captured_at")?,
                    gps: lat.zip(lng),
                    id: r.try_get("id")?,
                    analysed: r.try_get("analysed")?,
                    embedding: embedding.map(|v| v.to_vec()),
                    manual: r.try_get("manual")?,
                })
            })
            .collect::<Result<_, sqlx::Error>>()
            .map_err(map_sqlx_error)
    }
}
