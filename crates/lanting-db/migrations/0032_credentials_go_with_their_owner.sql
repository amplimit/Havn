-- A credential goes with the user or team it belongs to (issue #366).
--
-- `credentials.scope_id` names a user or a team without a foreign key, so
-- deleting either left its encrypted keys behind, unused and out of reach of
-- every API. These triggers delete them with their owner, and the deletes
-- below remove those already left.
--
-- A later migration that rebuilds `users`, `teams` or `credentials` drops
-- these triggers with the old table (and dropping `credentials` under them
-- fails), so it must drop them first and create them again after.
CREATE TRIGGER credentials_go_with_their_user AFTER DELETE ON users
BEGIN
    DELETE FROM credentials WHERE scope = 'user' AND scope_id = OLD.id;
END;

CREATE TRIGGER credentials_go_with_their_team AFTER DELETE ON teams
BEGIN
    DELETE FROM credentials WHERE scope = 'team' AND scope_id = OLD.id;
END;

DELETE FROM credentials
WHERE scope = 'user' AND scope_id NOT IN (SELECT id FROM users);

DELETE FROM credentials
WHERE scope = 'team' AND scope_id NOT IN (SELECT id FROM teams);
