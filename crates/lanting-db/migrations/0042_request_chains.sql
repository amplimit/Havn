-- havn — what someone's agent asks on, preparing an answer (issue #459):
-- `parent_id` is the request it was asked in, `root_id` the first of the
-- chain (NULL for a first), `depth` how far down it is (0 for a first).
ALTER TABLE person_requests ADD COLUMN parent_id TEXT REFERENCES person_requests(id) ON DELETE SET NULL;
ALTER TABLE person_requests ADD COLUMN root_id TEXT;
ALTER TABLE person_requests ADD COLUMN depth INTEGER NOT NULL DEFAULT 0;
CREATE INDEX idx_person_requests_parent ON person_requests(parent_id);
CREATE INDEX idx_person_requests_root ON person_requests(root_id);
-- `held`: asked on by an agent, it waits for its owner to send it (what an
-- agent writes to another person goes as its owner looked at it).
-- `handed`: what came of it was given to the agent that asked on.
ALTER TABLE person_requests ADD COLUMN held INTEGER NOT NULL DEFAULT 0 CHECK (held IN (0, 1));
ALTER TABLE person_requests ADD COLUMN handed INTEGER NOT NULL DEFAULT 0 CHECK (handed IN (0, 1));
