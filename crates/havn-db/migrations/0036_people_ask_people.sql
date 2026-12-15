-- havn — two people's agents reach each other (issue #463).
--
-- The agent others reach someone through. NULL: their oldest one.
ALTER TABLE users ADD COLUMN main_agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL;

-- What one person's agent asked another person. `from_channel` and
-- `from_chat`: the conversation it was asked in, which the answer is brought
-- to; NULL when it was asked in none (a scheduled task). An agent deleted
-- since is NULL: the record stays both people's. `answer`: what the other's
-- agent wrote, and from when it is `sent` what went out.
--   working    the other's agent prepares the answer
--   waiting    the other person has yet to say whether it goes
--   sent, refused, withdrawn (by who asked), failed
CREATE TABLE person_requests (
    id            TEXT NOT NULL PRIMARY KEY,
    from_user_id  TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    from_agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL,
    from_channel  TEXT,
    from_chat     TEXT,
    to_user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    to_agent_id   TEXT REFERENCES agents(id) ON DELETE SET NULL,
    question      TEXT NOT NULL,
    answer        TEXT,
    state         TEXT NOT NULL DEFAULT 'working'
        CHECK (state IN ('working', 'waiting', 'sent', 'refused', 'withdrawn', 'failed')),
    asked_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    closed_at     TEXT
) STRICT;
CREATE INDEX idx_person_requests_from ON person_requests(from_user_id, asked_at DESC);
CREATE INDEX idx_person_requests_to   ON person_requests(to_user_id, asked_at DESC);

-- Whose questions `user_id`'s agent answers without asking them each time.
CREATE TABLE person_allows (
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    asker_id   TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    allowed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (user_id, asker_id)
) STRICT;
