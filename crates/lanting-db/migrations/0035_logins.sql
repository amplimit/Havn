-- havn — accounts that sign in to the dashboard (issue #453).
--
-- `operator`: changes what is the whole gateway's on the dashboard, as the
-- one person of a single-user gateway does. The first user, whose gateway it
-- was until now. Nothing is an operator's with `trust_header`.
--
-- The name someone signs in with is their `external_id`, which a proxy would
-- send for them. `password_hash` is NULL until they chose one. `disabled_at`:
-- they left; they cannot sign in and their agents do not run.
ALTER TABLE users ADD COLUMN operator INTEGER NOT NULL DEFAULT 0 CHECK (operator IN (0, 1));
ALTER TABLE users ADD COLUMN password_hash TEXT;
ALTER TABLE users ADD COLUMN disabled_at TEXT;
UPDATE users SET operator = 1 WHERE id = (SELECT id FROM users ORDER BY created_at, id LIMIT 1);

-- One row while the dashboard asks for a login; none when it does not.
CREATE TABLE login_on (
    id    INTEGER NOT NULL PRIMARY KEY CHECK (id = 1),
    since TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;

-- Browsers signed in, by the SHA-256 of what their cookie holds. Times are
-- Unix seconds.
CREATE TABLE login_sessions (
    id           TEXT    NOT NULL PRIMARY KEY,
    token_hash   TEXT    NOT NULL UNIQUE,
    user_id      TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    browser      TEXT    NOT NULL,
    created_at   INTEGER NOT NULL,
    last_used_at INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_login_sessions_user ON login_sessions(user_id);

-- Browsers someone signed in on, also after they signed out, by the SHA-256
-- of a cookie of its own: who tries wrong passwords for their name elsewhere
-- does not keep them waiting there.
CREATE TABLE login_browsers (
    token_hash   TEXT    NOT NULL PRIMARY KEY,
    user_id      TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    last_used_at INTEGER NOT NULL
) STRICT;
CREATE INDEX idx_login_browsers_user ON login_browsers(user_id);

-- The link a person chooses their password by: one each, good once.
CREATE TABLE login_links (
    user_id    TEXT    NOT NULL PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    token_hash TEXT    NOT NULL UNIQUE,
    expires_at INTEGER NOT NULL
) STRICT;
