-- Skills take effect as their files change (issue #440).
--
-- `dir`: the skill's directory under the workspace's `skills/`, which its
-- name need not be. Rows from before are taken to be in the one of their
-- name, as `skill_manage` makes them; the runtime sets it as it reads them.
--
-- `unusable`: why the skill is not used although it is not archived: its
-- directory is gone, or what its SKILL.md lacks. Its uses and pin stay for
-- when it is back.
ALTER TABLE skills_index ADD COLUMN dir TEXT;
ALTER TABLE skills_index ADD COLUMN unusable TEXT;
UPDATE skills_index SET dir = name WHERE source = 'workspace';
