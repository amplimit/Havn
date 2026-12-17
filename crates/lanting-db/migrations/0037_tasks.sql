-- havn — tasks one hands to people of one's team (issue #465).
--
-- One row for each person a task is for; those sent together share
-- `batch_id`. A list of one's own has `from_user_id` = `to_user_id`.
-- Times are UTC, as 2026-12-15T09:30:00.000Z, so that they compare as text.
--   draft         only who wrote it sees it, until they send it
--   open          sent, and no answer yet
--   acknowledged  "on it": not done, and no more reminders but at the due time
--   done, stuck   answered; stuck says why in its event
--   withdrawn     by who sent it
-- `remind_minutes`: NULL, no reminders. `remind_most`: how many at most.
-- `due_told`: the one reminder at the due time went.
CREATE TABLE tasks (
    id             TEXT    NOT NULL PRIMARY KEY,
    batch_id       TEXT    NOT NULL,
    from_user_id   TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    to_user_id     TEXT    NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    drafted_by     TEXT    NOT NULL CHECK (drafted_by IN ('person', 'agent')),
    agent_id       TEXT    REFERENCES agents(id) ON DELETE SET NULL,
    text           TEXT    NOT NULL,
    due_at         TEXT,
    remind_minutes INTEGER CHECK (remind_minutes IS NULL OR remind_minutes >= 5),
    remind_most    INTEGER NOT NULL DEFAULT 8 CHECK (remind_most BETWEEN 1 AND 20),
    reminded       INTEGER NOT NULL DEFAULT 0,
    due_told       INTEGER NOT NULL DEFAULT 0 CHECK (due_told IN (0, 1)),
    next_remind_at TEXT,
    state          TEXT    NOT NULL
        CHECK (state IN ('draft', 'open', 'acknowledged', 'done', 'stuck', 'withdrawn')),
    created_at     TEXT    NOT NULL,
    sent_at        TEXT,
    closed_at      TEXT
) STRICT;
CREATE INDEX idx_tasks_to   ON tasks(to_user_id, created_at DESC);
CREATE INDEX idx_tasks_from ON tasks(from_user_id, created_at DESC);
CREATE INDEX idx_tasks_due  ON tasks(next_remind_at) WHERE next_remind_at IS NOT NULL;

-- What happened to a task, never changed. `by_user`: NULL for the gateway.
-- `reached`: of a reminder, whether a chat app of theirs took it.
CREATE TABLE task_events (
    id      TEXT    NOT NULL PRIMARY KEY,
    task_id TEXT    NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    at      TEXT    NOT NULL,
    by_user TEXT    REFERENCES users(id) ON DELETE SET NULL,
    kind    TEXT    NOT NULL,
    reached INTEGER CHECK (reached IS NULL OR reached IN (0, 1)),
    text    TEXT
) STRICT;
CREATE INDEX idx_task_events_task ON task_events(task_id, at);
