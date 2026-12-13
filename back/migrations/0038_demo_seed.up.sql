-- Demo mode (feature 42 §5): the single row tracking the last seed.
CREATE TABLE demo_seed
(
    id         boolean PRIMARY KEY DEFAULT true CHECK (id),
    seed_key   text      NOT NULL,
    phase      text      NOT NULL CHECK (phase IN ('seeding', 'naming', 'done', 'failed')),
    user_ids   uuid[]    NOT NULL DEFAULT '{}',
    error      text,
    warnings   text[]    NOT NULL DEFAULT '{}',
    updated_at timestamp NOT NULL DEFAULT (now() AT TIME ZONE 'utc')
);
