-- havn — where in a request an agent's secret goes (issue #403).
--
-- With its secrets protected the agent holds a placeholder, and the
-- gateway's egress proxy puts the value in place of it in requests to the
-- secret's hosts. These are the places it goes in, as the owner named
-- them: a JSON array of `authorization`, `header <name>`, `query <name>`
-- or `path <pattern>`. Empty: where a credential goes, as before.
ALTER TABLE agent_secrets ADD COLUMN places TEXT NOT NULL DEFAULT '[]';
