-- What replies changed in the workspace, to put back (issue #441).
--
-- A file's state is text: `absent`, `kept:<mode>:<sha256>` with its content
-- in `file_contents`, or `unkept:<stamp>` for one seen and not kept (too
-- large, or past what is kept in all).

-- Contents by their hash: a byte that says how, then the bytes (0) or the
-- bytes deflated (1).
CREATE TABLE file_contents (
    hash TEXT NOT NULL PRIMARY KEY,
    data BLOB NOT NULL
) STRICT;

-- The workspace as it was last looked at. `stamp` tells a file from the one
-- read then, without reading it; `size` is what its content takes here.
CREATE TABLE file_states (
    path  TEXT NOT NULL PRIMARY KEY,
    stamp TEXT NOT NULL,
    state TEXT NOT NULL,
    size  INTEGER NOT NULL,
    hash  TEXT GENERATED ALWAYS AS (iif(state GLOB 'kept:*', substr(state, -64), NULL)) VIRTUAL
) STRICT;

-- What changed while the turn of reply `turn` used its tools, a path once a
-- turn. `doubt` says why it may not be that turn's: `others` were at work,
-- or it was `moved` here from a place not followed. A restore is recorded
-- the same way before it is made, as turn `restore:<id>`.
CREATE TABLE file_changes (
    id          INTEGER PRIMARY KEY,
    turn        TEXT NOT NULL,
    chat        TEXT NOT NULL,
    path        TEXT NOT NULL,
    before      TEXT NOT NULL,
    after       TEXT NOT NULL,
    doubt       TEXT CHECK (doubt IN ('others', 'moved')),
    at          TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    before_hash TEXT GENERATED ALWAYS AS (iif(before GLOB 'kept:*', substr(before, -64), NULL)) VIRTUAL,
    after_hash  TEXT GENERATED ALWAYS AS (iif(after GLOB 'kept:*', substr(after, -64), NULL)) VIRTUAL
) STRICT;

-- What replies from before this changed is not known, or not any more.
CREATE TABLE file_history (
    since TEXT NOT NULL
) STRICT;

INSERT INTO file_history (since) VALUES (strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-1 seconds'));

CREATE INDEX idx_file_changes_turn ON file_changes(turn);
CREATE INDEX idx_file_changes_chat ON file_changes(chat);
CREATE INDEX idx_file_changes_at ON file_changes(at);
