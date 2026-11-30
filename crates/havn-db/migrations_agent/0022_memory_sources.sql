-- Where a fact came from (issue #336): the conversation turns it was saved
-- in reply to, so a pass can check it against what was said. A fact saved
-- again from another turn gains that turn too; one superseded keeps its
-- own. A turn deleted with its chat takes its rows here with it, and the
-- fact stays, its source unknown, as for every fact saved before this
-- table. A later migration that rebuilds `memory` or `conversations`
-- (create, copy, drop, rename) must carry these rows over: dropping either
-- table deletes them, as migrations run with foreign keys on.
CREATE TABLE memory_sources (
    memory_id TEXT NOT NULL REFERENCES memory(id) ON DELETE CASCADE,
    turn_id   TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    noted_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (memory_id, turn_id)
) STRICT;

CREATE INDEX idx_memory_sources_turn ON memory_sources(turn_id);
