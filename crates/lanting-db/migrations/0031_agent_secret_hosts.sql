-- havn — the hosts an agent's secret is sent to (issue #233, phase 2).
--
-- With its secrets protected the agent holds a placeholder, and the
-- gateway's egress proxy puts the value in place of it only in requests to
-- these hosts: a JSON array of host names, each exact or `*.` and a
-- domain. Empty: the secret reaches no host while protected.
ALTER TABLE agent_secrets ADD COLUMN hosts TEXT NOT NULL DEFAULT '[]';
