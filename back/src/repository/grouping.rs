//! Grouping models, groups, rejections and the derived-member cache (feature 40 §6).

use crate::domain::grouping::{GroupingKind, GroupingModel, How, Member, ModelGroup};
use archypix_common::error::{AppError, map_sqlx_error};
use pgvector::Vector;
use serde_json::Value;
use sqlx::{Executor, Postgres, QueryBuilder, Row};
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
    /// Manual tags at or under the primary root.
    pub manual: Vec<String>,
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
    /// Replaces `data`, except the routine-owned `probe` key (see `set_group_data_key`).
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
                         settings, created_at, updated_at"#,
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
                      settings, created_at, updated_at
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
                      settings, created_at, updated_at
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
                         settings, created_at, updated_at"#,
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

    /// Create groups for `slugs` at the top level, keeping any that already exist (seeding, §7).
    #[tracing::instrument(skip(ex))]
    pub async fn seed_top_groups<'e, E>(
        ex: E,
        model_id: Uuid,
        slugs: &[String],
    ) -> Result<u64, AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        let r = sqlx::query!(
            "INSERT INTO model_groups (model_id, slug) SELECT $1, s FROM unnest($2::text[]) s
             ON CONFLICT (model_id, parent_id, slug) DO NOTHING",
            model_id,
            slugs,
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
                               WHEN data ? 'probe'
                               THEN ($7::jsonb - 'probe') || jsonb_build_object('probe', data -> 'probe')
                               ELSE $7::jsonb - 'probe' END,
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
            "SELECT picture_id, group_id, how, score FROM derived_members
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
        sqlx::query!(
            r#"WITH gone AS (
                   DELETE FROM derived_members WHERE model_id = $1 AND picture_id = ANY($2))
               INSERT INTO derived_members (model_id, picture_id, group_id, how, score)
               SELECT $1, t.p, t.g, t.h, t.s
                 FROM unnest($3::uuid[], $4::uuid[], $5::text[], $6::real[]) AS t(p, g, h, s)
               ON CONFLICT (model_id, picture_id, group_id)
               DO UPDATE SET how = EXCLUDED.how, score = EXCLUDED.score"#,
            model_id,
            picture_ids,
            &pics,
            &groups,
            &hows as &[&str],
            &scores as &[Option<f32>],
        )
        .execute(ex)
        .await
        .map_err(map_sqlx_error)?;
        Ok(())
    }

    /// Move a merged group's decisions and cache onto its target (§10.4).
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
               d AS (
                   INSERT INTO derived_members (model_id, picture_id, group_id, face_id, how, score)
                   SELECT model_id, picture_id, $3, face_id, how, score FROM derived_members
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
    /// when it has one.
    #[tracing::instrument(skip(ex))]
    pub async fn refresh_covers<'e, E>(ex: E, model_id: Uuid) -> Result<(), AppError>
    where
        E: Executor<'e, Database = Postgres>,
    {
        sqlx::query!(
            r#"UPDATE model_groups g SET cover_picture_id = c.picture_id, cover_focus = c.bbox
                 FROM model_groups g2
                 LEFT JOIN LATERAL (
                     SELECT d.picture_id, f.bbox FROM derived_members d
                       JOIN pictures p ON p.id = d.picture_id AND p.deleted_at IS NULL
                       LEFT JOIN ml_faces f ON f.id = d.face_id
                      WHERE d.group_id = g2.id
                      ORDER BY d.score DESC NULLS LAST, d.picture_id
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
        let mut q = QueryBuilder::<Postgres>::new("SELECT p.id, a.id IS NOT NULL AS analysed, ");
        q.push(if sq.embeddings {
            "a.embedding::vector"
        } else {
            "NULL::vector"
        })
        .push(
            " AS embedding, coalesce((SELECT array_agg(t.tag_path::text) FROM tags t \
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
                Ok(ScopedPicture {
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
