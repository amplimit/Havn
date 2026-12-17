-- A key of each MCP server that gets the owner's chats (issue #429), to
-- encrypt what it keeps of them where the agent's tools can read it.
CREATE TABLE server_keys (
    server TEXT NOT NULL PRIMARY KEY,
    key    BLOB NOT NULL
) STRICT;
