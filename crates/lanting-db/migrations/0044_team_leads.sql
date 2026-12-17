-- havn — leads and the tree of teams (issue #459, step 4). A team has a
-- lead, one of its people; a team whose lead is in another team is under
-- it, so the tree is what the teams already say. A line between two people
-- that still holds is up for review once one of them joins or leaves a team.
--
-- A later migration that rebuilds `team_memberships` must drop and create
-- these triggers again; one that rebuilds `users` clears every lead (ON
-- DELETE SET NULL), as 0032 warns for its own.
ALTER TABLE teams ADD COLUMN lead_user_id TEXT REFERENCES users(id) ON DELETE SET NULL;
ALTER TABLE reach_lines ADD COLUMN review INTEGER NOT NULL DEFAULT 0 CHECK (review IN (0, 1));

CREATE TRIGGER team_join AFTER INSERT ON team_memberships
BEGIN
    UPDATE reach_lines SET review = 1
    WHERE (from_user_id = NEW.user_id OR to_user_id = NEW.user_id)
      AND (ends_at IS NULL OR ends_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));
END;

CREATE TRIGGER team_leave AFTER DELETE ON team_memberships
BEGIN
    UPDATE reach_lines SET review = 1
    WHERE (from_user_id = OLD.user_id OR to_user_id = OLD.user_id)
      AND (ends_at IS NULL OR ends_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now'));
    UPDATE teams SET lead_user_id = NULL
    WHERE id = OLD.team_id AND lead_user_id = OLD.user_id;
END;
