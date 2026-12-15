-- havn — an agent drafts tasks and answers for its owner (issue #465). A
-- task drafted is a row of `tasks` in state 'draft' until its owner sends it.

-- What an agent would answer for its owner with words, which the owner
-- confirms before it goes to who sent the task.
CREATE TABLE task_answer_drafts (
    id         TEXT NOT NULL PRIMARY KEY,
    task_id    TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    answer     TEXT NOT NULL CHECK (answer IN ('acknowledged', 'done', 'stuck')),
    text       TEXT NOT NULL,
    created_at TEXT NOT NULL
) STRICT;
CREATE INDEX idx_task_answer_drafts_task ON task_answer_drafts(task_id);
