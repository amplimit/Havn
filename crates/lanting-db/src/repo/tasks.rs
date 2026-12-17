//! Tasks one hands to people of one's team (issue #465): one row for each
//! person, and what happened to it, which is never changed.

use chrono::{DateTime, Duration, SecondsFormat, Utc};
use lanting_core::{AgentId, UserId};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::Result;

/// How a time is kept, so that two compare as text.
#[must_use]
pub fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Tasks shown to someone, sent and received each, at most.
const SHOWN: i64 = 300;
/// Events of one task shown, at most: the latest.
const EVENTS_SHOWN: i64 = 100;
/// A task closed this long ago goes.
const KEPT_CLOSED_DAYS: i64 = 365;
/// Days a draft waits to be sent.
const KEPT_DRAFT_DAYS: i64 = 7;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Task {
    pub id: String,
    pub batch_id: String,
    pub from_user_id: String,
    pub to_user_id: String,
    pub drafted_by: String,
    /// `task`, or `notice` (issue #468).
    pub kind: String,
    pub agent_id: Option<String>,
    pub text: String,
    pub due_at: Option<String>,
    pub remind_minutes: Option<i64>,
    pub remind_most: i64,
    pub reminded: i64,
    pub due_told: bool,
    pub next_remind_at: Option<String>,
    pub state: String,
    pub created_at: String,
    pub sent_at: Option<String>,
    pub closed_at: Option<String>,
    /// How each is called now.
    pub from_name: String,
    pub to_name: String,
}

impl Task {
    #[must_use]
    pub fn is_notice(&self) -> bool {
        self.kind == "notice"
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(self.state.as_str(), "open" | "acknowledged")
    }

    /// When it is next due a reminder after `now`, as it stands: every
    /// `remind_minutes` while open and below `remind_most`, and once at the
    /// due time while not done.
    #[must_use]
    pub fn next_after(&self, now: DateTime<Utc>) -> Option<String> {
        if !self.is_open() {
            return None;
        }
        // A notice is delivered once, at once.
        if self.is_notice() {
            return (self.state == "open" && self.reminded == 0).then(|| stamp(now));
        }
        let every = self
            .remind_minutes
            .filter(|_| self.state == "open" && self.reminded < self.remind_most)
            .map(|minutes| stamp(now + Duration::minutes(minutes)));
        let due = self.due_at.clone().filter(|_| !self.due_told);
        [every, due].into_iter().flatten().min()
    }
}

const SELECT: &str = "SELECT t.id, t.batch_id, t.from_user_id, t.to_user_id, t.drafted_by, t.kind, \
     t.agent_id, t.text, t.due_at, t.remind_minutes, t.remind_most, t.reminded, t.due_told, \
     t.next_remind_at, t.state, t.created_at, t.sent_at, t.closed_at, \
     f.display_name AS from_name, o.display_name AS to_name \
     FROM tasks t JOIN users f ON f.id = t.from_user_id JOIN users o ON o.id = t.to_user_id";

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Event {
    pub task_id: String,
    pub at: String,
    /// Who; `None` for the gateway.
    pub by_name: Option<String>,
    pub kind: String,
    pub reached: Option<bool>,
    pub text: Option<String>,
}

/// What a task is sent with.
#[derive(Debug, Clone)]
pub struct NewTask<'a> {
    pub from_user: UserId,
    pub to_users: &'a [UserId],
    pub agent: Option<AgentId>,
    pub text: &'a str,
    pub due_at: Option<DateTime<Utc>>,
    pub remind_minutes: Option<i64>,
    pub remind_most: i64,
    /// A notice: no due time, no reminders.
    pub notice: bool,
}

impl NewTask<'_> {
    fn kind(&self) -> &'static str {
        if self.notice { "notice" } else { "task" }
    }
}

/// Send `new` as `from_user` wrote it, one task for each person: their ids,
/// those sent together sharing a batch.
pub async fn send(pool: &SqlitePool, new: NewTask<'_>, now: DateTime<Utc>) -> Result<Vec<String>> {
    let batch = Uuid::now_v7().to_string();
    let at = stamp(now);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut ids = Vec::with_capacity(new.to_users.len());
    for to in new.to_users {
        let id = Uuid::now_v7().to_string();
        let mut task = Task {
            id: id.clone(),
            batch_id: batch.clone(),
            from_user_id: new.from_user.to_string(),
            to_user_id: to.to_string(),
            drafted_by: if new.agent.is_some() {
                "agent"
            } else {
                "person"
            }
            .into(),
            kind: new.kind().into(),
            agent_id: new.agent.map(|a| a.to_string()),
            text: new.text.into(),
            due_at: new.due_at.filter(|_| !new.notice).map(stamp),
            remind_minutes: new.remind_minutes.filter(|_| !new.notice),
            remind_most: if new.notice { 1 } else { new.remind_most },
            reminded: 0,
            due_told: false,
            next_remind_at: None,
            state: "open".into(),
            created_at: at.clone(),
            sent_at: Some(at.clone()),
            closed_at: None,
            from_name: String::new(),
            to_name: String::new(),
        };
        task.next_remind_at = task.next_after(now);
        sqlx::query(
            "INSERT INTO tasks (id, batch_id, from_user_id, to_user_id, drafted_by, agent_id, \
             text, due_at, remind_minutes, remind_most, next_remind_at, state, created_at, \
             sent_at, kind) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'open', ?12, ?12, ?13)",
        )
        .bind(&task.id)
        .bind(&task.batch_id)
        .bind(&task.from_user_id)
        .bind(&task.to_user_id)
        .bind(&task.drafted_by)
        .bind(&task.agent_id)
        .bind(&task.text)
        .bind(&task.due_at)
        .bind(task.remind_minutes)
        .bind(task.remind_most)
        .bind(&task.next_remind_at)
        .bind(&at)
        .bind(&task.kind)
        .execute(&mut *tx)
        .await?;
        add_event(&mut tx, &id, &at, Some(new.from_user), "sent", None, None).await?;
        ids.push(id);
    }
    tx.commit().await?;
    Ok(ids)
}

/// Let go of the tasks closed long enough ago, and of drafts not sent
/// within a week.
pub async fn forget_closed(pool: &SqlitePool, now: DateTime<Utc>) -> Result<u64> {
    let done = sqlx::query(
        "DELETE FROM tasks WHERE (closed_at IS NOT NULL AND closed_at < ?1) \
         OR (state = 'draft' AND created_at < ?2)",
    )
    .bind(stamp(now - Duration::days(KEPT_CLOSED_DAYS)))
    .bind(stamp(now - Duration::days(KEPT_DRAFT_DAYS)))
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

async fn add_event(
    tx: &mut sqlx::SqliteConnection,
    task: &str,
    at: &str,
    by: Option<UserId>,
    kind: &str,
    reached: Option<bool>,
    text: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO task_events (id, task_id, at, by_user, kind, reached, text) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(task)
    .bind(at)
    .bind(by.map(|u| u.to_string()))
    .bind(kind)
    .bind(reached)
    .bind(text)
    .execute(tx)
    .await?;
    Ok(())
}

pub async fn find(pool: &SqlitePool, id: &str) -> Result<Option<Task>> {
    Ok(
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE t.id = ?1")))
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

/// The tasks `user` sent or was sent, drafts of others aside, the open first
/// and then the latest.
pub async fn of_user(pool: &SqlitePool, user: UserId) -> Result<Vec<Task>> {
    // Tasks and notices each up to their own number: notices nobody
    // confirmed do not push tasks out.
    let mut found = Vec::new();
    for (kind, most) in [("task", SHOWN * 2), ("notice", SHOWN)] {
        let some: Vec<Task> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE (t.from_user_id = ?1 OR (t.to_user_id = ?1 AND t.state <> 'draft')) \
             AND t.kind = ?3 \
             ORDER BY t.state IN ('open', 'acknowledged') DESC, t.created_at DESC, t.id DESC \
             LIMIT ?2"
        )))
        .bind(user.to_string())
        .bind(most)
        .bind(kind)
        .fetch_all(pool)
        .await?;
        found.extend(some);
    }
    Ok(found)
}

/// What happened to `tasks`, each its latest, the oldest first.
pub async fn events(pool: &SqlitePool, tasks: &[String]) -> Result<Vec<Event>> {
    let ids = serde_json::to_string(tasks).map_err(|e| crate::DbError::InvalidValue {
        column: "task_events.task_id",
        message: e.to_string(),
    })?;
    Ok(sqlx::query_as(
        "SELECT task_id, at, by_name, kind, reached, text FROM ( \
           SELECT e.task_id, e.at, e.id, u.display_name AS by_name, e.kind, e.reached, e.text, \
                  ROW_NUMBER() OVER (PARTITION BY e.task_id ORDER BY e.at DESC, e.id DESC) AS n \
           FROM task_events e LEFT JOIN users u ON u.id = e.by_user \
           WHERE e.task_id IN (SELECT value FROM json_each(?1))) \
         WHERE n <= ?2 ORDER BY task_id, at, id",
    )
    .bind(ids)
    .bind(EVENTS_SHOWN)
    .fetch_all(pool)
    .await?)
}

/// How many things wait for `user`: tasks sent to them and not answered
/// done or stuck (an answer their agent drafted is on one of those), and
/// batches their agent drafted.
pub async fn waiting_for(pool: &SqlitePool, user: UserId) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM tasks WHERE to_user_id = ?1 \
                 AND state IN ('open', 'acknowledged')) \
              + (SELECT COUNT(DISTINCT batch_id) FROM tasks WHERE from_user_id = ?1 \
                 AND state = 'draft')",
    )
    .bind(user.to_string())
    .fetch_one(pool)
    .await?)
}

/// Keep what an agent drafted for its owner `new.from_user`, in conversation
/// unsent: one row for each person, as one batch. Its draft `replaces`, of
/// theirs, goes.
pub async fn draft(
    pool: &SqlitePool,
    new: NewTask<'_>,
    replaces: Option<&str>,
    now: DateTime<Utc>,
) -> Result<String> {
    let batch = Uuid::now_v7().to_string();
    let at = stamp(now);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if let Some(batch) = replaces {
        sqlx::query(
            "DELETE FROM tasks WHERE from_user_id = ?1 AND state = 'draft' AND batch_id = ?2",
        )
        .bind(new.from_user.to_string())
        .bind(batch)
        .execute(&mut *tx)
        .await?;
    }
    for to in new.to_users {
        sqlx::query(
            "INSERT INTO tasks (id, batch_id, from_user_id, to_user_id, drafted_by, agent_id, \
             text, due_at, remind_minutes, remind_most, state, created_at, kind) \
             VALUES (?1, ?2, ?3, ?4, 'agent', ?5, ?6, ?7, ?8, ?9, 'draft', ?10, ?11)",
        )
        .bind(Uuid::now_v7().to_string())
        .bind(&batch)
        .bind(new.from_user.to_string())
        .bind(to.to_string())
        .bind(new.agent.map(|a| a.to_string()))
        .bind(new.text)
        .bind(new.due_at.filter(|_| !new.notice).map(stamp))
        .bind(new.remind_minutes.filter(|_| !new.notice))
        .bind(if new.notice { 1 } else { new.remind_most })
        .bind(&at)
        .bind(new.kind())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(batch)
}

/// The drafts of batch `batch` that `user` drafted, as they are.
pub async fn drafts(pool: &SqlitePool, batch: &str, user: UserId) -> Result<Vec<Task>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE t.batch_id = ?1 AND t.from_user_id = ?2 AND t.state = 'draft' \
         ORDER BY o.display_name, t.id"
    )))
    .bind(batch)
    .bind(user.to_string())
    .fetch_all(pool)
    .await?)
}

/// Whether a draft wants confirming again: written more than a day before
/// `now`, or due by then.
#[must_use]
pub fn stale(task: &Task, now: DateTime<Utc>) -> bool {
    task.created_at < stamp(now - Duration::days(1))
        || task
            .due_at
            .as_deref()
            .is_some_and(|due| due <= stamp(now).as_str())
}

/// Send the drafts of batch `batch`, as `user` confirmed them: their ids;
/// none when there were none, or they changed meanwhile.
pub async fn confirm(
    pool: &SqlitePool,
    batch: &str,
    user: UserId,
    now: DateTime<Utc>,
) -> Result<Vec<String>> {
    let at = stamp(now);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let rows: Vec<Task> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE t.batch_id = ?1 AND t.from_user_id = ?2 AND t.state = 'draft'"
    )))
    .bind(batch)
    .bind(user.to_string())
    .fetch_all(&mut *tx)
    .await?;
    let mut ids = Vec::with_capacity(rows.len());
    for mut task in rows {
        task.state = "open".into();
        // Sent past its due time, as its owner confirmed: no "it is due".
        task.due_told = task.due_at.as_deref().is_some_and(|due| due <= at.as_str());
        let next = task.next_after(now);
        sqlx::query(
            "UPDATE tasks SET state = 'open', sent_at = ?2, next_remind_at = ?3, due_told = ?4 \
             WHERE id = ?1 AND state = 'draft'",
        )
        .bind(&task.id)
        .bind(&at)
        .bind(&next)
        .bind(task.due_told)
        .execute(&mut *tx)
        .await?;
        add_event(&mut tx, &task.id, &at, Some(user), "sent", None, None).await?;
        ids.push(task.id);
    }
    tx.commit().await?;
    Ok(ids)
}

/// Let go of the drafts of batch `batch` of `user`'s; whether there were.
pub async fn drop_drafts(pool: &SqlitePool, batch: &str, user: UserId) -> Result<bool> {
    let done = sqlx::query(
        "DELETE FROM tasks WHERE batch_id = ?1 AND from_user_id = ?2 AND state = 'draft'",
    )
    .bind(batch)
    .bind(user.to_string())
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// An answer with words an agent drafted for its owner.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct AnswerDraft {
    pub id: String,
    pub task_id: String,
    pub answer: String,
    pub text: String,
}

/// Keep what `user`'s agent would answer to task `task` with `text`, in
/// place of one drafted before for it.
pub async fn draft_answer(
    pool: &SqlitePool,
    task: &str,
    user: UserId,
    answer: Answer,
    text: &str,
    now: DateTime<Utc>,
) -> Result<String> {
    let id = Uuid::now_v7().to_string();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM task_answer_drafts WHERE task_id = ?1 AND user_id = ?2")
        .bind(task)
        .bind(user.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO task_answer_drafts (id, task_id, user_id, answer, text, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )
    .bind(&id)
    .bind(task)
    .bind(user.to_string())
    .bind(answer.as_str())
    .bind(text)
    .bind(stamp(now))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// The task answer draft `id` of `user`'s is for, while it waits.
pub async fn answer_draft_task(pool: &SqlitePool, id: &str, user: UserId) -> Result<Option<Task>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} JOIN task_answer_drafts d ON d.task_id = t.id WHERE d.id = ?1 AND d.user_id = ?2"
    )))
    .bind(id)
    .bind(user.to_string())
    .fetch_optional(pool)
    .await?)
}

/// The answers `user`'s agent drafted, waiting for them.
pub async fn answer_drafts(pool: &SqlitePool, user: UserId) -> Result<Vec<AnswerDraft>> {
    Ok(sqlx::query_as(
        "SELECT id, task_id, answer, text FROM task_answer_drafts WHERE user_id = ?1",
    )
    .bind(user.to_string())
    .fetch_all(pool)
    .await?)
}

/// Take answer draft `id` of `user`'s out: send it with `send`. Whether it
/// went; false when it is not theirs, or the task was answered meanwhile.
pub async fn decide_answer(
    pool: &SqlitePool,
    id: &str,
    user: UserId,
    send: bool,
    now: DateTime<Utc>,
) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let draft: Option<AnswerDraft> = sqlx::query_as(
        "DELETE FROM task_answer_drafts WHERE id = ?1 AND user_id = ?2 \
         RETURNING id, task_id, answer, text",
    )
    .bind(id)
    .bind(user.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(draft) = draft else {
        return Ok(false);
    };
    let sent = if send {
        let answer = match draft.answer.as_str() {
            "acknowledged" => Answer::Acknowledged,
            "done" => Answer::Done,
            _ => Answer::Stuck,
        };
        // The words are theirs: they confirmed them.
        let text = Some(draft.text.as_str()).filter(|text| !text.is_empty());
        answer_in(&mut tx, &draft.task_id, user, answer, text, false, now).await?
    } else {
        true
    };
    // Kept or not, the draft is done with: the task was answered meanwhile.
    tx.commit().await?;
    Ok(sent)
}

/// What the person a task is for says of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// "On it".
    Acknowledged,
    Done,
    Stuck,
}

impl Answer {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acknowledged => "acknowledged",
            Self::Done => "done",
            Self::Stuck => "stuck",
        }
    }
}

/// `user`, whom task `id` is for, answers it, by an agent of theirs when
/// `by_agent`; false when it is not theirs or not open.
pub async fn answer(
    pool: &SqlitePool,
    id: &str,
    user: UserId,
    answer: Answer,
    text: Option<&str>,
    by_agent: bool,
    now: DateTime<Utc>,
) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let answered = answer_in(&mut tx, id, user, answer, text, by_agent, now).await?;
    if answered {
        tx.commit().await?;
    }
    Ok(answered)
}

async fn answer_in(
    tx: &mut sqlx::SqliteConnection,
    id: &str,
    user: UserId,
    answer: Answer,
    text: Option<&str>,
    by_agent: bool,
    now: DateTime<Utc>,
) -> Result<bool> {
    let Some(task) = in_tx(&mut *tx, id).await? else {
        return Ok(false);
    };
    let to_them = task.to_user_id == user.to_string();
    // A notice is answered "got it", and only that.
    if task.is_notice() && answer != Answer::Done {
        return Ok(false);
    }
    // "On it" again changes nothing.
    let open =
        task.state == "open" || (task.state == "acknowledged" && answer != Answer::Acknowledged);
    if !to_them || !open {
        return Ok(false);
    }
    let mut after = task.clone();
    after.state = answer.as_str().into();
    let next = after.next_after(now);
    let closed = (answer != Answer::Acknowledged).then(|| stamp(now));
    sqlx::query(
        "UPDATE tasks SET state = ?2, next_remind_at = ?3, closed_at = ?4 \
         WHERE id = ?1 AND state = ?5",
    )
    .bind(id)
    .bind(answer.as_str())
    .bind(&next)
    .bind(&closed)
    .bind(&task.state)
    .execute(&mut *tx)
    .await?;
    let said = if task.is_notice() {
        "received"
    } else {
        answer.as_str()
    };
    let kind = if by_agent {
        format!("{said}_by_agent")
    } else {
        said.to_string()
    };
    add_event(&mut *tx, id, &stamp(now), Some(user), &kind, None, text).await?;
    if closed.is_some() {
        // Answered: what their agent drafted for it no longer applies.
        sqlx::query("DELETE FROM task_answer_drafts WHERE task_id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    Ok(true)
}

async fn in_tx(tx: &mut sqlx::SqliteConnection, id: &str) -> Result<Option<Task>> {
    Ok(
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE t.id = ?1")))
            .bind(id)
            .fetch_optional(tx)
            .await?,
    )
}

/// What who sent a task does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// It is no longer for them.
    Withdraw,
    /// Stuck, or done, back to open, with its reminders from the start.
    Reopen,
    /// Its reminders from the start, now.
    RemindAgain,
}

/// `user`, who sent task `id`, changes it; false when it is not theirs or
/// that does not apply to it now.
pub async fn change(
    pool: &SqlitePool,
    id: &str,
    user: UserId,
    change: Change,
    now: DateTime<Utc>,
) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(task) = in_tx(&mut tx, id).await? else {
        return Ok(false);
    };
    // Sent, a notice stays as it is.
    if task.from_user_id != user.to_string() || task.is_notice() {
        return Ok(false);
    }
    let at = stamp(now);
    let (kind, done) = match change {
        Change::Withdraw if task.is_open() => (
            "withdrawn",
            sqlx::query(
                "UPDATE tasks SET state = 'withdrawn', next_remind_at = NULL, closed_at = ?2 \
                 WHERE id = ?1 AND state IN ('open', 'acknowledged')",
            )
            .bind(id)
            .bind(&at)
            .execute(&mut *tx)
            .await?,
        ),
        Change::Reopen if matches!(task.state.as_str(), "stuck" | "done") => (
            "reopened",
            sqlx::query(
                "UPDATE tasks SET state = 'open', reminded = 0, \
                 due_told = (due_at IS NOT NULL AND due_at <= ?2), \
                 next_remind_at = ?2, closed_at = NULL WHERE id = ?1 AND state = ?3",
            )
            .bind(id)
            .bind(&at)
            .bind(&task.state)
            .execute(&mut *tx)
            .await?,
        ),
        // "On it" stays: one reminder then, as for its due time.
        Change::RemindAgain if task.is_open() => (
            "remind_again",
            sqlx::query(
                "UPDATE tasks SET reminded = 0, next_remind_at = ?2 \
                 WHERE id = ?1 AND state IN ('open', 'acknowledged')",
            )
            .bind(id)
            .bind(&at)
            .execute(&mut *tx)
            .await?,
        ),
        _ => return Ok(false),
    };
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    if change == Change::Withdraw {
        sqlx::query("DELETE FROM task_answer_drafts WHERE task_id = ?1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    add_event(&mut tx, id, &at, Some(user), kind, None, None).await?;
    tx.commit().await?;
    Ok(true)
}

/// The tasks due a reminder at `now`, the earliest first.
pub async fn due(pool: &SqlitePool, now: DateTime<Utc>, most: i64) -> Result<Vec<Task>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE t.next_remind_at IS NOT NULL AND t.next_remind_at <= ?1 \
         AND t.state IN ('open', 'acknowledged') ORDER BY t.next_remind_at LIMIT ?2"
    )))
    .bind(stamp(now))
    .bind(most)
    .fetch_all(pool)
    .await?)
}

/// What a reminder that is due is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// One of every `remind_minutes`, the `n`th.
    Every { n: i64, last: bool },
    /// The one at the due time.
    AtDue,
    /// The one of reminding again what is "on it": not counted.
    Again,
    /// A notice's one delivery.
    Notice,
}

/// Take the reminder `task` is due, as it was read: its next one is moved
/// on before it is sent, so that two who look at once do not both send it.
/// `None` when someone else took it, or it changed.
pub async fn take_due(pool: &SqlitePool, task: &Task, now: DateTime<Utc>) -> Result<Option<Due>> {
    let at_due = task
        .due_at
        .as_deref()
        .is_some_and(|due| !task.due_told && due <= stamp(now).as_str());
    let mut after = task.clone();
    let due = if task.is_notice() {
        after.reminded = 1;
        Due::Notice
    } else if at_due {
        after.due_told = true;
        Due::AtDue
    } else if task.state == "acknowledged" {
        Due::Again
    } else {
        after.reminded += 1;
        Due::Every {
            n: after.reminded,
            last: after.reminded >= after.remind_most,
        }
    };
    let next = after.next_after(now);
    let taken = sqlx::query(
        "UPDATE tasks SET reminded = ?2, due_told = ?3, next_remind_at = ?4 \
         WHERE id = ?1 AND next_remind_at IS ?5 AND state = ?6 AND reminded = ?7",
    )
    .bind(&task.id)
    .bind(after.reminded)
    .bind(after.due_told)
    .bind(&next)
    .bind(&task.next_remind_at)
    .bind(&task.state)
    .bind(task.reminded)
    .execute(pool)
    .await?;
    Ok((taken.rows_affected() == 1).then_some(due))
}

/// Keep that the gateway did `kind` to task `id`.
pub async fn note(
    pool: &SqlitePool,
    id: &str,
    kind: &str,
    reached: Option<bool>,
    now: DateTime<Utc>,
) -> Result<()> {
    let mut conn = pool.acquire().await?;
    add_event(&mut conn, id, &stamp(now), None, kind, reached, None).await
}

/// Whether a reminder of task `id` reached a chat app since it was sent,
/// reopened or reminded again last.
pub async fn ever_reached(pool: &SqlitePool, id: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM task_events WHERE task_id = ?1 \
         AND kind IN ('reminded', 'due') AND reached = 1 \
         AND at >= (SELECT MAX(at) FROM task_events WHERE task_id = ?1 \
                    AND kind IN ('sent', 'reopened', 'remind_again')))",
    )
    .bind(id)
    .fetch_one(pool)
    .await?)
}

/// Remind no more of task `id` (the two no longer reach each other).
pub async fn stop_reminding(pool: &SqlitePool, id: &str, now: DateTime<Utc>) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE tasks SET next_remind_at = NULL WHERE id = ?1 AND next_remind_at IS NOT NULL",
    )
    .bind(id)
    .execute(pool)
    .await?;
    if done.rows_affected() == 1 {
        note(pool, id, "stopped", None, now).await?;
    }
    Ok(done.rows_affected() == 1)
}

/// The tasks are reminded again after a time they were not: each from
/// `now` on, not all it missed at once.
pub async fn reschedule(pool: &SqlitePool, now: DateTime<Utc>) -> Result<u64> {
    let mut changed = 0;
    let open: Vec<Task> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE t.state IN ('open', 'acknowledged') AND t.next_remind_at IS NOT NULL \
         AND t.next_remind_at < ?1"
    )))
    .bind(stamp(now))
    .fetch_all(pool)
    .await?;
    for task in open {
        // What fell due meanwhile goes once, in its time from now.
        let later = task.next_after(now);
        let done = sqlx::query(
            "UPDATE tasks SET next_remind_at = ?2 WHERE id = ?1 AND next_remind_at IS ?3",
        )
        .bind(&task.id)
        .bind(later.or(task.next_remind_at.clone()))
        .bind(&task.next_remind_at)
        .execute(pool)
        .await?;
        changed += done.rows_affected();
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::connect_in_memory;
    use crate::repo::users;

    async fn person(pool: &SqlitePool, name: &str) -> UserId {
        let id = UserId::new();
        users::create_with_id(pool, id, name, Some(name))
            .await
            .expect("user");
        id
    }

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-15T09:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + Duration::minutes(minutes)
    }

    async fn sent(pool: &SqlitePool, from: UserId, to: &[UserId], due: Option<i64>) -> Vec<String> {
        send(
            pool,
            NewTask {
                from_user: from,
                to_users: to,
                agent: None,
                text: "the weekly report",
                due_at: due.map(at),
                remind_minutes: Some(15),
                remind_most: 2,
                notice: false,
            },
            at(0),
        )
        .await
        .expect("sent")
    }

    #[tokio::test]
    async fn a_task_to_two_is_one_each_reminded_apart_until_its_limit() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cem) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cem").await,
        );
        let ids = sent(&pool, ada, &[bob, cem], None).await;
        assert_eq!(ids.len(), 2);
        assert!(due(&pool, at(14), 10).await.unwrap().is_empty());
        let now = due(&pool, at(15), 10).await.unwrap();
        assert_eq!(now.len(), 2);
        assert_eq!(
            take_due(&pool, &now[0], at(15)).await.unwrap(),
            Some(Due::Every { n: 1, last: false })
        );
        assert_eq!(
            take_due(&pool, &now[0], at(15)).await.unwrap(),
            None,
            "taken once"
        );
        assert!(
            answer(&pool, &ids[0], bob, Answer::Done, None, false, at(16))
                .await
                .unwrap()
        );
        assert!(
            !answer(&pool, &ids[0], cem, Answer::Done, None, false, at(16))
                .await
                .unwrap(),
            "not hers"
        );
        let cems = find(&pool, &ids[1]).await.unwrap().unwrap();
        assert_eq!(
            take_due(&pool, &cems, at(15)).await.unwrap(),
            Some(Due::Every { n: 1, last: false })
        );
        let cems = find(&pool, &ids[1]).await.unwrap().unwrap();
        assert_eq!(cems.next_remind_at.as_deref(), Some(stamp(at(30)).as_str()));
        assert_eq!(
            take_due(&pool, &cems, at(30)).await.unwrap(),
            Some(Due::Every { n: 2, last: true })
        );
        let cems = find(&pool, &ids[1]).await.unwrap().unwrap();
        assert_eq!(cems.next_remind_at, None, "the limit");
        assert!(due(&pool, at(600), 10).await.unwrap().is_empty());
        assert_eq!(waiting_for(&pool, cem).await.unwrap(), 1);
        assert_eq!(waiting_for(&pool, bob).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn on_it_stops_the_reminders_but_the_due_time_comes_once() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob) = (person(&pool, "ada").await, person(&pool, "bob").await);
        let id = sent(&pool, ada, &[bob], Some(60)).await.remove(0);
        assert!(
            answer(&pool, &id, bob, Answer::Acknowledged, None, false, at(5))
                .await
                .unwrap()
        );
        assert!(
            !answer(&pool, &id, bob, Answer::Acknowledged, None, false, at(6))
                .await
                .unwrap()
        );
        let task = find(&pool, &id).await.unwrap().unwrap();
        assert_eq!(task.next_remind_at.as_deref(), Some(stamp(at(60)).as_str()));
        // Reminded again, it is still "on it".
        assert!(
            change(&pool, &id, ada, Change::RemindAgain, at(6))
                .await
                .unwrap()
        );
        let again = due(&pool, at(6), 10).await.unwrap();
        assert_eq!(again[0].state, "acknowledged");
        assert_eq!(
            take_due(&pool, &again[0], at(6)).await.unwrap(),
            Some(Due::Again),
            "not one of its count"
        );
        let task = find(&pool, &id).await.unwrap().unwrap();
        assert_eq!(
            task.next_remind_at.as_deref(),
            Some(stamp(at(60)).as_str()),
            "then its due time"
        );
        assert!(due(&pool, at(59), 10).await.unwrap().is_empty());
        let now = due(&pool, at(61), 10).await.unwrap();
        assert_eq!(
            take_due(&pool, &now[0], at(61)).await.unwrap(),
            Some(Due::AtDue)
        );
        assert!(due(&pool, at(600), 10).await.unwrap().is_empty());
        // Stuck says why; who sent it opens it again.
        assert!(
            answer(
                &pool,
                &id,
                bob,
                Answer::Stuck,
                Some("no data"),
                true,
                at(70)
            )
            .await
            .unwrap()
        );
        assert!(
            !change(&pool, &id, bob, Change::Reopen, at(71))
                .await
                .unwrap(),
            "not his"
        );
        assert!(
            change(&pool, &id, ada, Change::Reopen, at(71))
                .await
                .unwrap()
        );
        let kinds: Vec<(String, Option<String>)> = events(&pool, std::slice::from_ref(&id))
            .await
            .unwrap()
            .into_iter()
            .map(|e| (e.kind, e.text))
            .collect();
        assert_eq!(
            kinds,
            [
                ("sent".to_string(), None),
                ("acknowledged".to_string(), None),
                ("remind_again".to_string(), None),
                ("stuck_by_agent".to_string(), Some("no data".to_string())),
                ("reopened".to_string(), None),
            ]
        );
        assert!(
            change(&pool, &id, ada, Change::Withdraw, at(72))
                .await
                .unwrap()
        );
        assert!(
            !answer(&pool, &id, bob, Answer::Done, None, false, at(73))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn a_draft_waits_unseen_until_its_writer_sends_it_or_one_replaces_it() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cem) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cem").await,
        );
        let draft_for = async |to: &[UserId], text: &str, replaces: Option<&str>| {
            draft(
                &pool,
                NewTask {
                    from_user: ada,
                    to_users: to,
                    agent: None,
                    text,
                    due_at: None,
                    remind_minutes: Some(15),
                    remind_most: 8,
                    notice: false,
                },
                replaces,
                at(0),
            )
            .await
            .expect("drafted")
        };
        let first = draft_for(&[bob, cem], "the weekly report", None).await;
        let other = draft_for(&[cem], "the price list", None).await;
        let batch = draft_for(&[bob, cem], "the weekly report, by five", Some(&first)).await;
        assert!(
            drafts(&pool, &first, ada).await.unwrap().is_empty(),
            "replaced"
        );
        assert_eq!(drafts(&pool, &batch, ada).await.unwrap().len(), 2);
        assert_eq!(
            drafts(&pool, &other, ada).await.unwrap().len(),
            1,
            "another stays"
        );
        assert!(drop_drafts(&pool, &other, ada).await.unwrap());
        assert!(!drop_drafts(&pool, &other, ada).await.unwrap());
        assert!(
            of_user(&pool, bob).await.unwrap().is_empty(),
            "he sees no draft"
        );
        assert_eq!(waiting_for(&pool, ada).await.unwrap(), 1);
        assert!(
            confirm(&pool, &batch, bob, at(1)).await.unwrap().is_empty(),
            "not his"
        );
        let draft_now = &drafts(&pool, &batch, ada).await.unwrap()[0];
        assert!(!stale(draft_now, at(60)));
        assert!(!stale(draft_now, at(24 * 60)), "a day, not more");
        assert!(stale(draft_now, at(24 * 60 + 1)));
        let sent = confirm(&pool, &batch, ada, at(1)).await.unwrap();
        assert_eq!(sent.len(), 2);
        assert!(
            confirm(&pool, &batch, ada, at(2)).await.unwrap().is_empty(),
            "once"
        );
        let his = of_user(&pool, bob).await.unwrap();
        assert_eq!(
            (his[0].state.as_str(), his[0].drafted_by.as_str()),
            ("open", "agent")
        );
        assert_eq!(
            his[0].next_remind_at.as_deref(),
            Some(stamp(at(16)).as_str())
        );

        // His agent drafts an answer with words; he sends it.
        let id = draft_answer(&pool, &sent[0], bob, Answer::Stuck, "no data", at(3))
            .await
            .unwrap();
        assert!(
            !decide_answer(&pool, &id, ada, true, at(4)).await.unwrap(),
            "not hers"
        );
        assert!(decide_answer(&pool, &id, bob, true, at(4)).await.unwrap());
        let task = find(&pool, &sent[0]).await.unwrap().unwrap();
        assert_eq!(task.state, "stuck");
        assert!(answer_drafts(&pool, bob).await.unwrap().is_empty());
        // Answered without it, what her agent drafted goes.
        draft_answer(&pool, &sent[1], cem, Answer::Stuck, "away", at(5))
            .await
            .unwrap();
        assert!(
            answer(&pool, &sent[1], cem, Answer::Done, None, false, at(6))
                .await
                .unwrap()
        );
        assert!(answer_drafts(&pool, cem).await.unwrap().is_empty());

        // Sent past its due time, as she confirmed: no "it is due" now.
        let late = draft(
            &pool,
            NewTask {
                from_user: ada,
                to_users: &[bob],
                agent: None,
                text: "the late one",
                due_at: Some(at(10)),
                remind_minutes: Some(15),
                remind_most: 8,
                notice: false,
            },
            None,
            at(0),
        )
        .await
        .unwrap();
        let late = confirm(&pool, &late, ada, at(20)).await.unwrap().remove(0);
        let task = find(&pool, &late).await.unwrap().unwrap();
        assert!(task.due_told);
        assert_eq!(task.next_remind_at.as_deref(), Some(stamp(at(35)).as_str()));
        // Withdrawn, what his agent drafted for it goes.
        draft_answer(&pool, &late, bob, Answer::Done, "later", at(21))
            .await
            .unwrap();
        assert!(
            change(&pool, &late, ada, Change::Withdraw, at(22))
                .await
                .unwrap()
        );
        assert!(answer_drafts(&pool, bob).await.unwrap().is_empty());
        // A draft not sent within a week goes.
        let old = draft_for(&[cem], "never mind", None).await;
        forget_closed(&pool, at(8 * 24 * 60)).await.unwrap();
        assert!(drafts(&pool, &old, ada).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_notice_goes_once_at_once_and_is_answered_got_it_alone() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob) = (person(&pool, "ada").await, person(&pool, "bob").await);
        let id = send(
            &pool,
            NewTask {
                from_user: ada,
                to_users: &[bob],
                agent: None,
                text: "the meeting moves to ten",
                due_at: Some(at(60)),
                remind_minutes: Some(15),
                remind_most: 8,
                notice: true,
            },
            at(0),
        )
        .await
        .unwrap()
        .remove(0);
        let notice = find(&pool, &id).await.unwrap().unwrap();
        assert_eq!(
            (
                notice.kind.as_str(),
                notice.due_at.clone(),
                notice.remind_minutes,
                notice.next_remind_at.as_deref()
            ),
            ("notice", None, None, Some(stamp(at(0)).as_str())),
            "no due time, no reminders, delivered at once"
        );
        assert_eq!(
            take_due(&pool, &notice, at(0)).await.unwrap(),
            Some(Due::Notice)
        );
        let notice = find(&pool, &id).await.unwrap().unwrap();
        assert_eq!((notice.reminded, notice.next_remind_at), (1, None), "once");
        for change_it in [Change::Withdraw, Change::Reopen, Change::RemindAgain] {
            assert!(
                !change(&pool, &id, ada, change_it, at(1)).await.unwrap(),
                "sent, it stays"
            );
        }
        for answer in [Answer::Acknowledged, Answer::Stuck] {
            assert!(
                !self::answer(&pool, &id, bob, answer, Some("x"), false, at(2))
                    .await
                    .unwrap()
            );
        }
        assert!(
            self::answer(&pool, &id, bob, Answer::Done, None, false, at(3))
                .await
                .unwrap()
        );
        let notice = find(&pool, &id).await.unwrap().unwrap();
        assert_eq!(notice.state, "done");
        assert_eq!(waiting_for(&pool, bob).await.unwrap(), 0);
        // Got before it was delivered, it is not delivered.
        let early = send(
            &pool,
            NewTask {
                from_user: ada,
                to_users: &[bob],
                agent: None,
                text: "early",
                due_at: None,
                remind_minutes: None,
                remind_most: 8,
                notice: true,
            },
            at(4),
        )
        .await
        .unwrap()
        .remove(0);
        assert!(
            self::answer(&pool, &early, bob, Answer::Done, None, false, at(4))
                .await
                .unwrap()
        );
        assert_eq!(
            find(&pool, &early).await.unwrap().unwrap().next_remind_at,
            None
        );
        assert!(due(&pool, at(5), 10).await.unwrap().is_empty());
        let kinds: Vec<String> = events(&pool, std::slice::from_ref(&id))
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(kinds, ["sent", "received"]);
    }

    #[tokio::test]
    async fn what_was_missed_while_off_goes_once_from_now() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob) = (person(&pool, "ada").await, person(&pool, "bob").await);
        let id = sent(&pool, ada, &[bob], None).await.remove(0);
        assert_eq!(reschedule(&pool, at(300)).await.unwrap(), 1);
        let task = find(&pool, &id).await.unwrap().unwrap();
        assert_eq!(
            task.next_remind_at.as_deref(),
            Some(stamp(at(315)).as_str())
        );
        assert_eq!(task.reminded, 0);
        assert!(stop_reminding(&pool, &id, at(301)).await.unwrap());
        assert!(due(&pool, at(900), 10).await.unwrap().is_empty());
        assert!(!ever_reached(&pool, &id).await.unwrap());
        note(&pool, &id, "reminded", Some(true), at(302))
            .await
            .unwrap();
        assert!(ever_reached(&pool, &id).await.unwrap());
        assert!(
            change(&pool, &id, ada, Change::RemindAgain, at(303))
                .await
                .unwrap()
        );
        assert!(!ever_reached(&pool, &id).await.unwrap(), "of this round");
        // Only the two see it.
        let cem = person(&pool, "cem").await;
        assert!(of_user(&pool, cem).await.unwrap().is_empty());
        assert_eq!(of_user(&pool, bob).await.unwrap().len(), 1);
    }
}
