-- Topic pages (issue #337): what needs more room than a fact, one page a
-- topic (a project, a machine, a decision), linked to others with
-- [[slug]]. The index of their titles and summaries goes into the owner's
-- prompt; a page is read when needed. set_by_owner: last written on the
-- dashboard, which a dreaming pass leaves as it is. revision: one more
-- each write, which a writer gives back to replace what it read.
CREATE TABLE memory_pages (
    id           TEXT NOT NULL PRIMARY KEY,
    slug         TEXT NOT NULL UNIQUE,
    title        TEXT NOT NULL,
    summary      TEXT NOT NULL,
    domain       TEXT NOT NULL DEFAULT '',
    body         TEXT NOT NULL,
    set_by_owner INTEGER NOT NULL DEFAULT 0 CHECK (set_by_owner IN (0, 1)),
    revision     INTEGER NOT NULL DEFAULT 1,
    created_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    updated_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;

-- Each version a write replaced, or the last one a forget removed: a
-- page's history, and what an undo brings back.
CREATE TABLE memory_page_versions (
    id           TEXT NOT NULL PRIMARY KEY,
    page_id      TEXT NOT NULL,
    slug         TEXT NOT NULL,
    title        TEXT NOT NULL,
    summary      TEXT NOT NULL,
    domain       TEXT NOT NULL,
    body         TEXT NOT NULL,
    set_by_owner INTEGER NOT NULL CHECK (set_by_owner IN (0, 1)),
    written_at   TEXT NOT NULL,
    ended_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    ended_by     TEXT NOT NULL CHECK (ended_by IN ('replaced', 'forgotten'))
) STRICT;

CREATE INDEX idx_memory_page_versions_slug ON memory_page_versions(slug, ended_at);

-- The conversation turns a page was written in reply to, as for facts
-- (issue #336).
CREATE TABLE memory_page_sources (
    page_id  TEXT NOT NULL REFERENCES memory_pages(id) ON DELETE CASCADE,
    turn_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    noted_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (page_id, turn_id)
) STRICT;

CREATE INDEX idx_memory_page_sources_turn ON memory_page_sources(turn_id);

-- Trigrams, as conversations: a word inside Chinese text is found.
CREATE VIRTUAL TABLE memory_pages_fts USING fts5(
    title,
    summary,
    body,
    content='memory_pages',
    content_rowid='rowid',
    tokenize='trigram'
);

CREATE TRIGGER memory_pages_ai AFTER INSERT ON memory_pages BEGIN
    INSERT INTO memory_pages_fts(rowid, title, summary, body)
        VALUES (new.rowid, new.title, new.summary, new.body);
END;

CREATE TRIGGER memory_pages_ad AFTER DELETE ON memory_pages BEGIN
    INSERT INTO memory_pages_fts(memory_pages_fts, rowid, title, summary, body)
        VALUES ('delete', old.rowid, old.title, old.summary, old.body);
END;

CREATE TRIGGER memory_pages_au AFTER UPDATE ON memory_pages BEGIN
    INSERT INTO memory_pages_fts(memory_pages_fts, rowid, title, summary, body)
        VALUES ('delete', old.rowid, old.title, old.summary, old.body);
    INSERT INTO memory_pages_fts(rowid, title, summary, body)
        VALUES (new.rowid, new.title, new.summary, new.body);
END;
