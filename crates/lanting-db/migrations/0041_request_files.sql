-- havn — files with what someone's agent answers for them (issue #459).
-- Kept in that agent's outbox: shown to the person asked, and once it is
-- sent, to who asked, whose agent gets a copy in its inbox.
CREATE TABLE person_request_files (
    id         TEXT NOT NULL PRIMARY KEY,
    request_id TEXT NOT NULL REFERENCES person_requests(id) ON DELETE CASCADE,
    agent_id   TEXT NOT NULL,
    outbox_id  TEXT NOT NULL,
    name       TEXT NOT NULL,
    bytes      INTEGER NOT NULL,
    added_at   TEXT NOT NULL
) STRICT;
CREATE INDEX idx_person_request_files_request ON person_request_files(request_id);
