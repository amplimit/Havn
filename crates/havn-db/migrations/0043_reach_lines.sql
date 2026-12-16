-- havn — beyond the teams (issue #459, step 4). A team open to all is
-- reached by everyone (accounting, IT). A line is an exception between two
-- people, beside the teams: from one to the other, or both ways, with a
-- reason, by whom, and an end unless none was set. Taking it away leaves
-- what the teams say; someone who leaves takes their lines along.
ALTER TABLE teams ADD COLUMN open_to_all INTEGER NOT NULL DEFAULT 0 CHECK (open_to_all IN (0, 1));

CREATE TABLE reach_lines (
    id           TEXT NOT NULL PRIMARY KEY,
    from_user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    to_user_id   TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    both_ways    INTEGER NOT NULL DEFAULT 0 CHECK (both_ways IN (0, 1)),
    reason       TEXT NOT NULL,
    made_by      TEXT REFERENCES users(id) ON DELETE SET NULL,
    made_at      TEXT NOT NULL,
    ends_at      TEXT,
    reminded     INTEGER NOT NULL DEFAULT 0 CHECK (reminded IN (0, 1)),
    CHECK (from_user_id <> to_user_id)
) STRICT;
CREATE INDEX idx_reach_lines_from ON reach_lines(from_user_id);
CREATE INDEX idx_reach_lines_to ON reach_lines(to_user_id);
