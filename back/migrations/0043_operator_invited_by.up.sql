-- 'operator' once meant the fleet dashboard. Unless a user of that name was there first, it cannot be the inviter.
UPDATE users SET invited_by = NULL
WHERE invited_by = 'operator'
  AND NOT EXISTS (SELECT 1 FROM users o
                  WHERE o.username = 'operator' AND o.created_at <= users.created_at);
