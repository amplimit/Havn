-- Entries the owner saved or edited on the dashboard (issue #336): what the
-- owner set is settled, and the dreaming pass never changes it, though the
-- chats say otherwise. An entry the agent writes later under the same key
-- is a new row, not in here.
CREATE TABLE memory_owner_set (
    memory_id TEXT NOT NULL PRIMARY KEY REFERENCES memory(id) ON DELETE CASCADE,
    set_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;
