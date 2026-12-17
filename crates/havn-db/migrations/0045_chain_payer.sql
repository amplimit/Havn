-- havn — who pays for a chain of requests between people (issue #477).
-- What an agent spends preparing an answer is counted on the one who asked
-- first, and the agent they asked with; the row keeps who did the work
-- (`user_id`, `agent_id`) apart from who pays, and the first request.
-- No foreign keys: once the one who pays is gone, nobody else pays for it.
ALTER TABLE credential_usages ADD COLUMN paid_by_user_id TEXT;
ALTER TABLE credential_usages ADD COLUMN paid_by_agent_id TEXT;
ALTER TABLE credential_usages ADD COLUMN for_request TEXT;

CREATE INDEX idx_credusage_paid_user ON credential_usages(paid_by_user_id, created_at)
    WHERE paid_by_user_id IS NOT NULL;
CREATE INDEX idx_credusage_paid_agent ON credential_usages(paid_by_agent_id, created_at)
    WHERE paid_by_agent_id IS NOT NULL;
