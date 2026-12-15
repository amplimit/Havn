-- havn — notices (issue #468): one-way messages to people, kept as tasks of
-- kind 'notice'. One is delivered once, at once, with one answer, "got it",
-- which is the state 'done'; it has no due time and no reminders.
ALTER TABLE tasks ADD COLUMN kind TEXT NOT NULL DEFAULT 'task' CHECK (kind IN ('task', 'notice'));
