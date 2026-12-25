-- The picture tokens that open something: those of a share that was not ended.
CREATE VIEW share_grants AS
SELECT sa.*
FROM share_announcements sa
         JOIN outgoing_shares os ON os.id = sa.outgoing_share_id
WHERE os.status NOT IN ('revoked', 'tombstoned');
