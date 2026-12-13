-- Feature 38 §5: a holder's sensitive pictures (a tag at or under one of their flagged tags), as a set
-- to join for cover ordering (feature 40 §12). A single-SELECT SQL function, so the planner inlines
-- it. The root row is excluded defensively ('' @> anything). Mirrors `SENSITIVE_EXISTS` (listing).
CREATE FUNCTION sensitive_pictures(holder uuid) RETURNS TABLE (picture_id uuid)
    LANGUAGE sql STABLE PARALLEL SAFE AS
$$
SELECT DISTINCT t.picture_id
  FROM tag_metadata m
  JOIN tags t ON t.tag_path <@ m.tag_path
  JOIN pictures p ON p.id = t.picture_id AND p.local_user_id = holder
 WHERE m.user_id = holder AND m.sensitive AND nlevel(m.tag_path) > 0
$$;
