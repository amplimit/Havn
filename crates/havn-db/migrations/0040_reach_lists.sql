-- havn — people only those on their list reach (issue #465). The operator
-- marks someone `reached_by_list`: then only the people on their list ask
-- them, hand them tasks or send them notices. They reach others as before.
ALTER TABLE users ADD COLUMN reached_by_list INTEGER NOT NULL DEFAULT 0 CHECK (reached_by_list IN (0, 1));

CREATE TABLE reach_lists (
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    allowed_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    added_at   TEXT NOT NULL,
    PRIMARY KEY (user_id, allowed_id)
) STRICT;
CREATE INDEX idx_reach_lists_allowed ON reach_lists(allowed_id);
