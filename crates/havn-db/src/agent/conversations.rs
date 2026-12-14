//! Conversations repository — agent-local message log.
//!
//! Persists every turn of every channel in the agent's `agent.db`. Driven by
//! the runtime's inbound handler: user turn on receive, assistant turn after
//! the LLM response. `recent` retrieves the recency window for context build.
//! `search_chats` and `around` serve the `conversation_search` tool.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::{DbError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
    System,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::System => "system",
            Self::Tool => "tool",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "system" => Self::System,
            "tool" => Self::Tool,
            other => {
                return Err(DbError::InvalidValue {
                    column: "conversations.role",
                    message: format!("unknown role {other:?}"),
                });
            }
        })
    }
}

#[derive(Debug, Clone)]
pub struct Turn {
    pub role: Role,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

pub async fn record(pool: &SqlitePool, channel_id: &str, role: Role, content: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO conversations (id, channel_id, role, content) VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(channel_id)
    .bind(role.as_str())
    .bind(content)
    .execute(pool)
    .await?;
    Ok(())
}

/// Record a turn of chat `chat`, unless the chat was deleted meanwhile:
/// false then, and nothing is written. The chat moves to the top of the
/// list.
pub async fn record_in_chat(
    pool: &SqlitePool,
    chat: &str,
    role: Role,
    content: &str,
) -> Result<Option<String>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let head: Option<(Option<String>,)> = sqlx::query_as("SELECT head FROM chats WHERE id = ?1")
        .bind(chat)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((parent,)) = head else {
        return Ok(None);
    };
    let id = insert_turn(&mut tx, chat, role, content, parent.as_deref()).await?;
    set_head(&mut tx, chat, Some(&id)).await?;
    sqlx::query(
        "UPDATE chats SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?1",
    )
    .bind(chat)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}

/// The chat of `scope` that keeps heartbeat results (issue #226): made,
/// titled `title`, when it has none. It is not made the active chat.
pub async fn heartbeat_chat(pool: &SqlitePool, scope: &str, title: &str) -> Result<String> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let found: Option<(String,)> = sqlx::query_as(
        "SELECT h.chat_id FROM heartbeat_chats h JOIN chats c ON c.id = h.chat_id          AND c.scope = h.scope WHERE h.scope = ?1",
    )
    .bind(scope)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id,)) = found {
        tx.commit().await?;
        return Ok(id);
    }
    let id = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO chats (id, scope, title) VALUES (?1, ?2, ?3)")
        .bind(&id)
        .bind(scope)
        .bind(title.chars().take(MAX_TITLE_CHARS).collect::<String>())
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO heartbeat_chats (scope, chat_id) VALUES (?1, ?2)          ON CONFLICT (scope) DO UPDATE SET chat_id = excluded.chat_id",
    )
    .bind(scope)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// The chat of `scope` that keeps webhook `webhook_id`'s calls and what
/// the agent made of them (issue #236): made, titled `title`, when it has
/// none, or when the one it had was deleted or is another scope's. It is
/// not made the active chat.
pub async fn webhook_chat(
    pool: &SqlitePool,
    scope: &str,
    webhook_id: &str,
    title: &str,
) -> Result<String> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let found: Option<(String,)> = sqlx::query_as(
        "SELECT w.chat_id FROM webhook_chats w JOIN chats c ON c.id = w.chat_id          AND c.scope = w.scope WHERE w.webhook_id = ?1 AND w.scope = ?2",
    )
    .bind(webhook_id)
    .bind(scope)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id,)) = found {
        tx.commit().await?;
        return Ok(id);
    }
    let id = Uuid::now_v7().to_string();
    sqlx::query("INSERT INTO chats (id, scope, title) VALUES (?1, ?2, ?3)")
        .bind(&id)
        .bind(scope)
        .bind(title.chars().take(MAX_TITLE_CHARS).collect::<String>())
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO webhook_chats (webhook_id, scope, chat_id) VALUES (?1, ?2, ?3)          ON CONFLICT (webhook_id, scope) DO UPDATE SET chat_id = excluded.chat_id",
    )
    .bind(webhook_id)
    .bind(scope)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Whether `chat` keeps a webhook's calls (issue #236): what is in it came
/// from outside, so it is never the owner's.
pub async fn is_webhook_chat(pool: &SqlitePool, chat: &str) -> Result<bool> {
    let (found,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM webhook_chats WHERE chat_id = ?1)")
            .bind(chat)
            .fetch_one(pool)
            .await?;
    Ok(found)
}

/// Record `reply` to turn `parent` of chat `chat`. The chat continues from
/// it when its head is still `parent`, or a turn that followed it without
/// the user saying anything (a scheduled task's result), after which it is
/// recorded; when the user moved to another branch meanwhile, the reply
/// stays on its own under `parent`. `None` when the chat was deleted.
pub async fn record_reply(
    pool: &SqlitePool,
    chat: &str,
    parent: &str,
    reply: &str,
) -> Result<Option<String>> {
    record_reply_as(pool, chat, parent, reply, false).await
}

/// [`record_reply`] for a reply that tells of a failure instead of
/// answering (issue #217), marked so in the same write: later turns read it
/// as no answer.
pub async fn record_failed_reply(
    pool: &SqlitePool,
    chat: &str,
    parent: &str,
    reply: &str,
) -> Result<Option<String>> {
    record_reply_as(pool, chat, parent, reply, true).await
}

async fn record_reply_as(
    pool: &SqlitePool,
    chat: &str,
    parent: &str,
    reply: &str,
    failed: bool,
) -> Result<Option<String>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let head: Option<(Option<String>,)> = sqlx::query_as("SELECT head FROM chats WHERE id = ?1")
        .bind(chat)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((head,)) = head else {
        return Ok(None);
    };
    let mut at = head.clone();
    let mut continues = false;
    while let Some(turn) = at {
        if turn == parent {
            continues = true;
            break;
        }
        match turn_of(&mut tx, chat, &turn).await? {
            Some((Role::Assistant | Role::System | Role::Tool, above)) => at = above,
            _ => break,
        }
    }
    let after = if continues {
        head.as_deref()
    } else {
        Some(parent)
    };
    let id = insert_turn(&mut tx, chat, Role::Assistant, reply, after).await?;
    if failed {
        sqlx::query("UPDATE conversations SET failed = 1 WHERE id = ?1")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    if continues {
        set_head(&mut tx, chat, Some(&id)).await?;
    }
    tx.commit().await?;
    Ok(Some(id))
}

async fn insert_turn(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    chat: &str,
    role: Role,
    content: &str,
    parent: Option<&str>,
) -> Result<String> {
    let id = Uuid::now_v7().to_string();
    sqlx::query(
        "INSERT INTO conversations (id, channel_id, role, content, parent_id) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(&id)
    .bind(chat)
    .bind(role.as_str())
    .bind(content)
    .bind(parent)
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

async fn set_head(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    chat: &str,
    head: Option<&str>,
) -> Result<()> {
    sqlx::query("UPDATE chats SET head = ?2 WHERE id = ?1")
        .bind(chat)
        .bind(head)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A turn's role and parent, when it is one of chat `chat`'s.
async fn turn_of(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    chat: &str,
    turn: &str,
) -> Result<Option<(Role, Option<String>)>> {
    let found: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT role, parent_id FROM conversations WHERE id = ?1 AND channel_id = ?2",
    )
    .bind(turn)
    .bind(chat)
    .fetch_optional(&mut **tx)
    .await?;
    found
        .map(|(role, parent)| Ok((Role::parse(&role)?, parent)))
        .transpose()
}

/// Where a message branches off its chat (issue #129).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rewind<'a> {
    /// `text` as a new version of user turn `turn`: it follows what that
    /// one followed.
    Edit { turn: &'a str, text: &'a str },
    /// Another reply to the user turn before reply `.0`, or before the
    /// chat's head when `None`: a new version of the reply that followed
    /// that user turn.
    Regenerate(Option<&'a str>),
}

/// Branch chat `chat` off for `rewind`, in one step: its head becomes the
/// user turn to answer (the new version, for an edit). That turn's id, or
/// `None`, and nothing changed, when the turn named is not one of the
/// chat's that can be, or no user turn precedes it.
pub async fn rewind(pool: &SqlitePool, chat: &str, rewind: Rewind<'_>) -> Result<Option<String>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let head: Option<(Option<String>,)> = sqlx::query_as("SELECT head FROM chats WHERE id = ?1")
        .bind(chat)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((head,)) = head else {
        return Ok(None);
    };
    let answer = match rewind {
        Rewind::Edit { turn, text } => match turn_of(&mut tx, chat, turn).await? {
            Some((Role::User, parent)) => {
                Some(insert_turn(&mut tx, chat, Role::User, text, parent.as_deref()).await?)
            }
            _ => None,
        },
        Rewind::Regenerate(start) => {
            // The nearest user turn at or before the reply named (or the
            // head): a scheduled task's result in between is passed over.
            let mut at = match start {
                Some(turn) => match turn_of(&mut tx, chat, turn).await? {
                    Some((Role::Assistant, parent)) => parent,
                    _ => None,
                },
                None => head,
            };
            let mut user = None;
            while let Some(turn) = at {
                match turn_of(&mut tx, chat, &turn).await? {
                    Some((Role::User, _)) => {
                        user = Some(turn);
                        break;
                    }
                    Some((_, parent)) => at = parent,
                    None => break,
                }
            }
            user
        }
    };
    let Some(answer) = answer else {
        return Ok(None);
    };
    set_head(&mut tx, chat, Some(&answer)).await?;
    tx.commit().await?;
    Ok(Some(answer))
}

/// Take back chat `chat`'s last message and what answered it (`/undo`):
/// its head moves to the turn that message followed, and the message stays
/// as a version of it. The message's text, or `None`, and nothing changed,
/// when the chat has no message to take back.
pub async fn undo(pool: &SqlitePool, chat: &str) -> Result<Option<String>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let head: Option<(Option<String>,)> = sqlx::query_as("SELECT head FROM chats WHERE id = ?1")
        .bind(chat)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((mut at,)) = head else {
        return Ok(None);
    };
    while let Some(turn) = at {
        match turn_of(&mut tx, chat, &turn).await? {
            Some((Role::User, parent)) => {
                let (text,): (String,) =
                    sqlx::query_as("SELECT content FROM conversations WHERE id = ?1")
                        .bind(&turn)
                        .fetch_one(&mut *tx)
                        .await?;
                set_head(&mut tx, chat, parent.as_deref()).await?;
                tx.commit().await?;
                return Ok(Some(text));
            }
            Some((_, parent)) => at = parent,
            None => break,
        }
    }
    Ok(None)
}

/// What `/status` tells of a chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatInfo {
    pub title: String,
    /// Its own model, when it has one.
    pub model: Option<String>,
    /// Its own thinking choice, when it has one.
    pub thinking: Option<String>,
    /// Turns of its branch, up to its head.
    pub turns: i64,
}

/// Chat `chat`'s title, own model and length, or `None` when there is no
/// such chat.
pub async fn chat_info(pool: &SqlitePool, chat: &str) -> Result<Option<ChatInfo>> {
    let found: Option<(String, Option<String>, Option<String>, i64)> = sqlx::query_as(
        "WITH RECURSIVE path(id, parent_id) AS ( \
             SELECT c.id, c.parent_id FROM conversations c JOIN chats h ON h.head = c.id \
             WHERE h.id = ?1 \
             UNION ALL \
             SELECT c.id, c.parent_id FROM conversations c JOIN path p ON c.id = p.parent_id \
         ) \
         SELECT title, model, thinking, (SELECT COUNT(*) FROM path) FROM chats WHERE id = ?1",
    )
    .bind(chat)
    .fetch_optional(pool)
    .await?;
    Ok(found.map(|(title, model, thinking, turns)| ChatInfo {
        title,
        model,
        thinking,
        turns,
    }))
}

/// Title chat `chat` `title` if it is still titled `provisional`: a title
/// the user gave it meanwhile stays. Whether it was retitled.
pub async fn retitle(
    pool: &SqlitePool,
    chat: &str,
    provisional: &str,
    title: &str,
) -> Result<bool> {
    let title: String = title.trim().chars().take(MAX_TITLE_CHARS).collect();
    if title.is_empty() {
        return Ok(false);
    }
    let res = sqlx::query("UPDATE chats SET title = ?3 WHERE id = ?1 AND title = ?2")
        .bind(chat)
        .bind(provisional)
        .bind(&title)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// What reply `turn` of chat `chat` did on the way, when it was kept.
pub async fn trace_of(pool: &SqlitePool, chat: &str, turn: &str) -> Result<Option<String>> {
    let found: Option<(Option<String>,)> =
        sqlx::query_as("SELECT trace FROM conversations WHERE id = ?2 AND channel_id = ?1")
            .bind(chat)
            .bind(turn)
            .fetch_optional(pool)
            .await?;
    Ok(found.and_then(|(trace,)| trace))
}

/// Keep `steps` with reply `turn`: its turn's messages, as JSON, for the
/// model to read in later turns (issue #213).
pub async fn set_steps(pool: &SqlitePool, turn: &str, steps: &str) -> Result<()> {
    sqlx::query("UPDATE conversations SET steps = ?2 WHERE id = ?1")
        .bind(turn)
        .bind(steps)
        .execute(pool)
        .await?;
    Ok(())
}

/// Keep `trace`, what reply `turn` did on the way, with it.
pub async fn set_trace(pool: &SqlitePool, turn: &str, trace: &str) -> Result<()> {
    sqlx::query("UPDATE conversations SET trace = ?2 WHERE id = ?1")
        .bind(turn)
        .bind(trace)
        .execute(pool)
        .await?;
    Ok(())
}

/// Set chat `chat`'s own thinking choice, or clear it with `None`. False
/// when there is no such chat.
pub async fn set_chat_thinking(
    pool: &SqlitePool,
    chat: &str,
    thinking: Option<&str>,
) -> Result<bool> {
    let res = sqlx::query("UPDATE chats SET thinking = ?2 WHERE id = ?1")
        .bind(chat)
        .bind(thinking)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Chat `chat`'s own thinking choice, when it has one.
pub async fn chat_thinking(pool: &SqlitePool, chat: &str) -> Result<Option<String>> {
    let found: Option<(Option<String>,)> =
        sqlx::query_as("SELECT thinking FROM chats WHERE id = ?1")
            .bind(chat)
            .fetch_optional(pool)
            .await?;
    Ok(found.and_then(|(thinking,)| thinking))
}

/// Chat `chat`'s own model, when it has one.
pub async fn chat_model(pool: &SqlitePool, chat: &str) -> Result<Option<String>> {
    let found: Option<(Option<String>,)> = sqlx::query_as("SELECT model FROM chats WHERE id = ?1")
        .bind(chat)
        .fetch_optional(pool)
        .await?;
    Ok(found.and_then(|(model,)| model))
}

/// Set chat `chat`'s own model, or clear it with `None`. False when there
/// is no such chat.
pub async fn set_chat_model(pool: &SqlitePool, chat: &str, model: Option<&str>) -> Result<bool> {
    let res = sqlx::query("UPDATE chats SET model = ?2 WHERE id = ?1")
        .bind(chat)
        .bind(model)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Turns a branch is followed back at most, so a cycle an agent wrote into
/// its own database cannot keep a query going.
const MAX_BRANCH_DEPTH: u32 = 100_000;

/// The ids of chat `chat`'s branch: the path to its head.
pub async fn branch_ids(
    pool: &SqlitePool,
    chat: &str,
) -> Result<std::collections::HashSet<String>> {
    let ids: Vec<(String,)> = sqlx::query_as(
        "WITH RECURSIVE path(id, parent_id, depth) AS ( \
             SELECT c.id, c.parent_id, 1 FROM conversations c JOIN chats h ON h.head = c.id \
             WHERE h.id = ?1 \
             UNION \
             SELECT c.id, c.parent_id, p.depth + 1 FROM conversations c \
             JOIN path p ON c.id = p.parent_id WHERE p.depth < ?2 \
         ) \
         SELECT id FROM path",
    )
    .bind(chat)
    .bind(MAX_BRANCH_DEPTH)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().map(|(id,)| id).collect())
}

/// The last `limit` turns of chat `chat`'s branch, oldest first: the path
/// to its head. Their `versions` are left empty; see [`with_versions`].
pub async fn branch(pool: &SqlitePool, chat: &str, limit: u32) -> Result<Vec<BranchTurn>> {
    let rows: Vec<BranchRow> = sqlx::query_as::<_, BranchRow>(
        "WITH RECURSIVE path(id, parent_id, role, content, created_at, depth) AS ( \
             SELECT c.id, c.parent_id, c.role, c.content, c.created_at, 1 \
             FROM conversations c JOIN chats h ON h.head = c.id \
             WHERE h.id = ?1 \
             UNION ALL \
             SELECT c.id, c.parent_id, c.role, c.content, c.created_at, p.depth + 1 \
             FROM conversations c JOIN path p ON c.id = p.parent_id \
             WHERE p.depth < ?2 \
         ) \
         SELECT p.id, p.parent_id, p.role, p.content, p.created_at, c.trace \
         FROM path p JOIN conversations c ON c.id = p.id ORDER BY p.depth DESC",
    )
    .bind(chat)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(BranchTurn {
                id: r.id,
                parent_id: r.parent_id,
                role: Role::parse(&r.role)?,
                content: r.content,
                created_at: r.created_at,
                versions: Vec::new(),
                trace: r.trace,
                steps: None,
                failed: false,
            })
        })
        .collect()
}

/// `turns` of chat `chat` with their versions: the turns that follow the
/// same one, oldest first.
pub async fn with_versions(
    pool: &SqlitePool,
    chat: &str,
    mut turns: Vec<BranchTurn>,
) -> Result<Vec<BranchTurn>> {
    let mut parents: Vec<&str> = turns
        .iter()
        .filter_map(|t| t.parent_id.as_deref())
        .collect();
    parents.sort_unstable();
    parents.dedup();
    let marks = vec!["?"; parents.len()].join(", ");
    let sql = format!(
        "SELECT id, parent_id FROM conversations WHERE channel_id = ? \
         AND (parent_id IS NULL OR parent_id IN ({marks})) ORDER BY created_at, rowid"
    );
    let mut query =
        sqlx::query_as::<_, (String, Option<String>)>(sqlx::AssertSqlSafe(sql)).bind(chat);
    for parent in &parents {
        query = query.bind(*parent);
    }
    let children = query.fetch_all(pool).await?;
    for turn in &mut turns {
        turn.versions = children
            .iter()
            .filter(|(_, p)| *p == turn.parent_id)
            .map(|(id, _)| id.clone())
            .collect();
    }
    Ok(turns)
}

/// Continue chat `chat` from `turn`'s branch: its head becomes the newest
/// turn under `turn`. False when `turn` is not one of the chat's.
pub async fn switch_branch(pool: &SqlitePool, chat: &str, turn: &str) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if turn_of(&mut tx, chat, turn).await?.is_none() {
        return Ok(false);
    }
    let mut head = turn.to_string();
    loop {
        let child: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM conversations WHERE parent_id = ?1 \
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
        )
        .bind(&head)
        .fetch_optional(&mut *tx)
        .await?;
        match child {
            Some((id,)) => head = id,
            None => break,
        }
    }
    set_head(&mut tx, chat, Some(&head)).await?;
    tx.commit().await?;
    Ok(true)
}

/// A turn of a chat's branch, with the versions it has: the turns that
/// follow the same one, itself included, oldest first.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchTurn {
    pub id: String,
    pub parent_id: Option<String>,
    pub role: Role,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub versions: Vec<String>,
    /// For a reply: what its turn did on the way, as JSON (issue #178).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<String>,
    /// For a reply: its turn's messages, for the model only (issue #213).
    #[serde(skip)]
    pub steps: Option<String>,
    /// A reply that tells of a failure instead of answering (issue #217).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct BranchRow {
    id: String,
    parent_id: Option<String>,
    role: String,
    content: String,
    created_at: DateTime<Utc>,
    trace: Option<String>,
}

/// Fetch the most recent `limit` turns for `channel_id` in chronological order
/// (oldest first). Used to build the messages array for the next LLM call.
pub async fn recent(pool: &SqlitePool, channel_id: &str, limit: u32) -> Result<Vec<Turn>> {
    let rows: Vec<TurnRow> = sqlx::query_as::<_, TurnRow>(
        "SELECT role, content, created_at FROM conversations \
         WHERE channel_id = ?1 \
         ORDER BY created_at DESC, rowid DESC LIMIT ?2",
    )
    .bind(channel_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let mut turns: Vec<Turn> = rows
        .into_iter()
        .rev()
        .map(Turn::try_from)
        .collect::<Result<_>>()?;
    turns.shrink_to_fit();
    Ok(turns)
}

/// A user or assistant turn of a chat, as past-chat search shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTurn {
    pub id: String,
    pub chat: String,
    pub title: String,
    pub role: Role,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, sqlx::FromRow)]
struct ChatTurnRow {
    id: String,
    chat: String,
    title: String,
    role: String,
    content: String,
    created_at: DateTime<Utc>,
}

impl TryFrom<ChatTurnRow> for ChatTurn {
    type Error = DbError;
    fn try_from(r: ChatTurnRow) -> Result<Self> {
        Ok(Self {
            id: r.id,
            chat: r.chat,
            title: r.title,
            role: Role::parse(&r.role)?,
            content: r.content,
            created_at: r.created_at,
        })
    }
}

/// Characters a search term needs to use the trigram index; shorter ones
/// (most Chinese words) are matched as substrings.
pub(crate) const TRIGRAM_CHARS: usize = 3;

/// Whether chat `chat` is one of a scope the owner writes from (issue
/// #218).
pub async fn chat_of_owner(pool: &SqlitePool, chat: &str) -> Result<bool> {
    let (found,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM chats c JOIN owner_scopes o ON o.scope = c.scope \
         WHERE c.id = ?1 AND c.id NOT IN (SELECT chat_id FROM webhook_chats))",
    )
    .bind(chat)
    .fetch_one(pool)
    .await?;
    Ok(found)
}

/// Of `scopes`, the one whose chats have the latest message from the
/// person; `None` when none has any.
pub async fn last_written(pool: &SqlitePool, scopes: &[String]) -> Result<Option<String>> {
    if scopes.is_empty() {
        return Ok(None);
    }
    let scopes = serde_json::to_string(scopes).map_err(|e| DbError::InvalidValue {
        column: "chats.scope",
        message: e.to_string(),
    })?;
    let found: Option<(String,)> = sqlx::query_as(
        "SELECT c.scope FROM chats c JOIN conversations t ON t.channel_id = c.id          WHERE c.scope IN (SELECT value FROM json_each(?1)) AND t.role = 'user'          ORDER BY t.created_at DESC, t.rowid DESC LIMIT 1",
    )
    .bind(scopes)
    .fetch_optional(pool)
    .await?;
    Ok(found.map(|(scope,)| scope))
}

/// When the owner last wrote in a chat of theirs, groups and webhooks
/// aside: what a dreaming pass has new to read since (issue #336). `None`
/// before they have.
pub async fn owner_wrote_at(pool: &SqlitePool) -> Result<Option<DateTime<Utc>>> {
    let at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT MAX(t.created_at) FROM conversations t JOIN chats h ON h.id = t.channel_id \
         WHERE t.role = 'user' AND h.scope IN (SELECT scope FROM owner_scopes) \
         AND h.id NOT IN (SELECT chat_id FROM webhook_chats)",
    )
    .fetch_one(pool)
    .await?;
    Ok(at)
}

/// The turns of the owner's chats, theirs and the agent's, after turn
/// `after` (or, when `None`, written after `since`), oldest first, at most
/// `limit`: what a dreaming pass reads to learn from (issue #336). A chat
/// the owner wrote in since `settled` may go on: none of it is read, nor
/// anything after its first turn not read yet, so it is read whole next
/// time. The agent's own turns (a heartbeat's, a task's result) do not
/// hold a chat back.
/// Groups' and webhooks' chats are not read.
pub async fn owner_turns_after(
    pool: &SqlitePool,
    after: Option<&str>,
    since: DateTime<Utc>,
    settled: DateTime<Utc>,
    limit: u32,
) -> Result<Vec<ChatTurn>> {
    const OWNER: &str = "h.scope IN (SELECT scope FROM owner_scopes) \
                         AND h.id NOT IN (SELECT chat_id FROM webhook_chats)";
    const FROM: &str = "(?1 IS NOT NULL AND c.id > ?1 OR ?1 IS NULL AND c.created_at > ?2)";
    let sql = format!(
        "SELECT c.id, c.channel_id AS chat, h.title, c.role, c.content, c.created_at \
         FROM conversations c JOIN chats h ON h.id = c.channel_id \
         WHERE c.role IN ('user', 'assistant') AND {OWNER} AND {FROM} \
         AND c.id < COALESCE((SELECT MIN(c.id) FROM conversations c \
             JOIN chats h ON h.id = c.channel_id \
             WHERE c.role IN ('user', 'assistant') AND {OWNER} AND {FROM} \
             AND EXISTS (SELECT 1 FROM conversations l \
                 WHERE l.channel_id = c.channel_id AND l.role = 'user' \
                 AND l.created_at >= ?3)), '~') \
         ORDER BY c.id LIMIT ?4"
    );
    let stamp = |at: DateTime<Utc>| at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let rows: Vec<ChatTurnRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(after)
        .bind(stamp(since))
        .bind(stamp(settled))
        .bind(limit)
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(ChatTurn::try_from).collect()
}

/// The chats of the owner's that `conversation_search` searches for them,
/// groups and webhooks aside, by id (issue #429).
pub async fn owner_chats(pool: &SqlitePool) -> Result<Vec<OwnerChat>> {
    let chats: Vec<OwnerChat> = sqlx::query_as(
        "SELECT h.id, h.title, COUNT(c.id) AS turns, MAX(c.id) AS last \
         FROM chats h LEFT JOIN conversations c \
             ON c.channel_id = h.id AND c.role IN ('user', 'assistant') \
         WHERE h.scope IN (SELECT scope FROM owner_scopes) \
         AND h.id NOT IN (SELECT chat_id FROM webhook_chats) \
         GROUP BY h.id ORDER BY h.id",
    )
    .fetch_all(pool)
    .await?;
    Ok(chats)
}

/// A chat of the owner's, as [`owner_chats`] lists it.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow, serde::Serialize)]
pub struct OwnerChat {
    pub id: String,
    pub title: String,
    /// Its turns, the person's and the agent's.
    pub turns: i64,
    /// The id of the last of them.
    pub last: Option<String>,
}

/// The turns of chat `chat`, the person's and the agent's, after turn
/// `after` (from the first when `None`), oldest first, at most `limit` and
/// `max_bytes` of text, but for the first, whatever its length; none when
/// it is not one of [`owner_chats`]. Only the turns given are read whole.
pub async fn owner_chat_turns(
    pool: &SqlitePool,
    chat: &str,
    after: Option<&str>,
    limit: u32,
    max_bytes: usize,
) -> Result<Vec<ChatTurn>> {
    const OF: &str = "FROM conversations c JOIN chats h ON h.id = c.channel_id \
         WHERE h.id = ?1 AND c.role IN ('user', 'assistant') \
         AND h.scope IN (SELECT scope FROM owner_scopes) \
         AND h.id NOT IN (SELECT chat_id FROM webhook_chats) \
         AND (?2 IS NULL OR c.id > ?2)";
    let sizes: Vec<(String, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT c.id, length(CAST(c.content AS BLOB)) {OF} ORDER BY c.id LIMIT ?3"
    )))
    .bind(chat)
    .bind(after)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let mut bytes = 0_usize;
    let kept = sizes
        .iter()
        .enumerate()
        .take_while(|(i, (_, size))| {
            bytes = bytes.saturating_add(usize::try_from(*size).unwrap_or(usize::MAX));
            *i == 0 || bytes <= max_bytes
        })
        .count();
    let rows: Vec<ChatTurnRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT c.id, c.channel_id AS chat, h.title, c.role, c.content, c.created_at \
         {OF} ORDER BY c.id LIMIT ?3"
    )))
    .bind(chat)
    .bind(after)
    .bind(u32::try_from(kept).unwrap_or(u32::MAX))
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(ChatTurn::try_from).collect()
}

/// Note that the owner writes from `scope` (issue #218): their search
/// covers its chats from then on.
pub async fn note_owner_scope(pool: &SqlitePool, scope: &str) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO owner_scopes (scope) VALUES (?1)")
        .bind(scope)
        .execute(pool)
        .await?;
    Ok(())
}

/// Whether `word`, trimmed and lower-cased, says nothing of what a turn
/// is about: a word a question is phrased with, in English or Chinese.
fn little(word: &str) -> bool {
    const LITTLE: &[&str] = &[
        "a",
        "about",
        "all",
        "an",
        "and",
        "any",
        "are",
        "as",
        "at",
        "be",
        "been",
        "but",
        "by",
        "can",
        "could",
        "did",
        "do",
        "does",
        "for",
        "from",
        "had",
        "has",
        "have",
        "how",
        "i",
        "in",
        "is",
        "it",
        "its",
        "me",
        "my",
        "now",
        "of",
        "on",
        "or",
        "our",
        "should",
        "so",
        "that",
        "the",
        "their",
        "there",
        "these",
        "this",
        "those",
        "to",
        "was",
        "we",
        "were",
        "what",
        "when",
        "where",
        "which",
        "who",
        "why",
        "will",
        "with",
        "would",
        "you",
        "your",
        "的",
        "了",
        "在",
        "是",
        "我",
        "你",
        "他",
        "她",
        "它",
        "我们",
        "你们",
        "吗",
        "呢",
        "吧",
        "啊",
        "哪",
        "哪里",
        "哪儿",
        "什么",
        "怎么",
        "怎样",
        "这",
        "那",
        "和",
        "与",
        "或",
        "有",
        "没",
        "不",
        "也",
        "都",
        "就",
        "要",
        "会",
        "能",
        "请",
        "一下",
        "好",
        "嗯",
        "哦",
        "对",
        "帮我",
        "可以",
        "需要",
        "这个",
        "那个",
        "一个",
        "一些",
        "请问",
        "如何",
        "为什么",
        "我想",
        "看看",
    ];
    LITTLE.contains(&word)
}

/// `word` without the ending a contraction or possessive adds:
/// "Saltmarsh's" and "Saltmarsh’s" are "Saltmarsh", "can't" is "can".
fn stem(word: &str) -> String {
    let word = word.replace('\u{2019}', "'");
    let lower = word.to_lowercase();
    match lower.as_str() {
        "can't" => return "can".into(),
        "won't" => return "will".into(),
        _ => {}
    }
    ["'s", "'m", "'re", "'ll", "'d", "'ve", "n't"]
        .iter()
        .find_map(|end| word.strip_suffix(end))
        .unwrap_or(&word)
        .to_string()
}

/// A word with no punctuation at either end: `Saltmarsh?` is `Saltmarsh`.
fn bare(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric())
}

/// The terms a search looks for in `query`, and how: as given for every
/// term. For any, the words without their punctuation, leaving out the
/// little words a question is phrased with and Latin words under three
/// letters ("IP" is inside "ship"; numbers such as "12" stay); a query of
/// nothing else is searched for every word it has, as a search box would.
#[must_use]
pub fn query_terms(query: &str, terms: Terms) -> (Vec<String>, Terms) {
    let given: Vec<String> = query.split_whitespace().map(str::to_string).collect();
    if terms == Terms::All {
        return (given, Terms::All);
    }
    let words: Vec<String> = given
        .iter()
        .map(|w| stem(bare(w)))
        .filter(|w| !w.is_empty())
        .collect();
    let telling: Vec<String> = words
        .iter()
        .filter(|w| !little(&w.to_lowercase()))
        .filter(|w| {
            !(w.chars().all(|c| c.is_ascii_alphabetic()) && w.chars().count() < TRIGRAM_CHARS)
        })
        .cloned()
        .collect();
    if telling.is_empty() {
        (words, Terms::All)
    } else {
        (telling, Terms::Any)
    }
}

/// Which turns a search finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Terms {
    /// Those with every term of the query, as a search box does.
    All,
    /// Those with any, those that match best first (issue #338): an agent
    /// asks in words a turn need not all have. A run of Chinese or katakana
    /// written without spaces is also looked for by its pairs of characters.
    Any,
    /// Those with any of the words, not the pairs of characters a sentence
    /// without spaces is cut into: for a search whose turns are then checked
    /// word by word (dreaming), which a pair alone would not pass.
    Words,
}

const SEARCH_SCOPE: &str = "(h.scope = ? OR (? AND h.scope IN (SELECT scope FROM owner_scopes))) \
     AND c.role IN ('user', 'assistant') \
     AND h.id NOT IN (SELECT chat_id FROM webhook_chats)";
const SEARCH_SELECT: &str =
    "SELECT c.id, c.channel_id AS chat, h.title, c.role, c.content, c.created_at ";

/// What a search of past chats looks in for a query's words.
const TURN_COLUMNS: [&str; 1] = ["c.content"];

/// The query for turns with any of `keywords`, those with more of them
/// first: binds [`Keywords::matched`] when there are longer terms, the
/// scope and owner, [`Keywords::any_binds`], [`Keywords::order_binds`], the
/// limit.
fn any_sql(keywords: &Keywords) -> String {
    format!(
        "{}{SEARCH_SELECT}FROM conversations c JOIN chats h ON h.id = c.channel_id {}\
         WHERE {SEARCH_SCOPE} AND {} ORDER BY {}c.created_at DESC, c.rowid DESC LIMIT ?",
        keywords.with("conversations_fts"),
        keywords.join("c"),
        keywords.any(&TURN_COLUMNS),
        keywords.order(&TURN_COLUMNS),
    )
}

/// The words a search of past chats for any of the words of `query` looks
/// for ([`search_chats`] with [`Terms::Any`]): its terms and the pairs of
/// characters of its runs of Chinese or katakana; every word when it has
/// none but little words. An excerpt of a turn found is cut around them.
#[must_use]
pub fn looked_for(query: &str) -> Vec<String> {
    match Keywords::of(query, 1) {
        Some(keywords) => keywords.texts(),
        None => query_terms(query, Terms::Any).0,
    }
}

pub(crate) fn like_of(term: &str) -> String {
    let escaped = term
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

pub(crate) fn phrase_of(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

/// Terms a search looks for at most: the rest of a long text, such as a
/// message pasted whole, are left out.
const MOST_TERMS: usize = 128;

/// Characters a term has at most: a longer one, such as a block of base64,
/// is no word anyone looks for, and its pattern would pass SQLite's limit
/// for LIKE.
const MOST_CHARS: usize = 200;

/// The scripts a word is cut at: those written without spaces between
/// words, and the rest.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Han,
    Katakana,
    /// Mostly endings and particles (です, ます, を): a word's other runs
    /// are cut at them, and they are not looked for themselves.
    Hiragana,
    Other,
}

fn script(c: char) -> Script {
    match u32::from(c) {
        0x3040..=0x309F => Script::Hiragana,
        // The middle dot between the words of a name: ド・レ.
        0x30FB => Script::Other,
        0x30A0..=0x30FF => Script::Katakana,
        0x3005
        | 0x3007
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0x20000..=0x2FFFF => Script::Han,
        _ => Script::Other,
    }
}

/// Whether `c` is a Chinese character that mostly joins or ends words (的,
/// 了, 到): a pair with one, such as 天的 or 送到, is no word.
fn particle(c: char) -> bool {
    "的了是在和到把被吗呢吧啊也就都还又给让从与或着过很".contains(c)
}

/// The terms `word` is looked for by, and its runs of Chinese characters
/// or katakana longer than two, each as its pairs of characters: a
/// sentence written without spaces is one word. The terms are the word,
/// and when it is of more than one script, its runs of two characters or
/// more of Chinese or katakana and its other runs: 帮我整理出差的报销 is
/// that and the pairs 帮我, 我整, 整理 and so on; 東京で寿司 is also 東京
/// and 寿司; Q3预算表 is also Q3, 预算表, and the pairs 预算 and 算表.
fn pieces(word: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut words = vec![word.to_string()];
    let mut pairs = Vec::new();
    let chars: Vec<char> = word.chars().collect();
    let mut start = 0;
    while start < chars.len() {
        let kind = script(chars[start]);
        let end = chars[start..]
            .iter()
            .position(|&c| script(c) != kind)
            .map_or(chars.len(), |n| start + n);
        let run = &chars[start..end];
        let whole = run.len() == chars.len();
        match kind {
            Script::Han | Script::Katakana => {
                if run.len() > 2 {
                    pairs.push(
                        run.windows(2)
                            .filter(|pair| !pair.iter().any(|&c| particle(c)))
                            .map(|pair| pair.iter().collect())
                            .collect(),
                    );
                }
                // One character alone (用 in 用Go写) is inside too many words.
                if run.len() > 1 && !whole {
                    words.push(run.iter().collect());
                }
            }
            Script::Hiragana => {}
            Script::Other => {
                if !whole {
                    let run: String = run.iter().collect();
                    let run = bare(&run);
                    if !run.is_empty() {
                        words.push(run.to_string());
                    }
                }
            }
        }
        start = end;
    }
    (words, pairs)
}

/// How a search looks for a term.
enum Term {
    /// In the trigram index, then as a substring: three characters or
    /// more.
    Indexed(String),
    /// As a substring: a shorter term of other scripts, such as 出差.
    Inside(String),
    /// As a whole word: a Latin word or number under three characters,
    /// such as CI or 12, which is inside too many others.
    Word(String),
}

impl Term {
    fn of(term: String) -> Self {
        if term.chars().count() >= TRIGRAM_CHARS {
            Self::Indexed(term)
        } else if term.chars().all(|c| c.is_ascii_alphanumeric()) {
            Self::Word(term.to_ascii_lowercase())
        } else {
            Self::Inside(term)
        }
    }

    /// Whether a row has the term in any of `columns`.
    fn has(&self, columns: &[&str]) -> String {
        let each: Vec<String> = columns
            .iter()
            .map(|c| match self {
                Self::Indexed(_) | Self::Inside(_) => format!("{c} LIKE ? ESCAPE '\\'"),
                // LIKE first: most rows do not have it at all, and are not
                // copied and folded to be looked at as words.
                Self::Word(_) => {
                    format!("({c} LIKE ? ESCAPE '\\' AND (' ' || lower({c}) || ' ') GLOB ?)")
                }
            })
            .collect();
        format!("({})", each.join(" OR "))
    }

    /// What [`Self::has`] binds, for `columns` columns.
    fn binds(&self, columns: usize) -> Vec<String> {
        let patterns = match self {
            Self::Indexed(t) | Self::Inside(t) => vec![like_of(t)],
            // Only ASCII letters and digits: nothing in it is special to GLOB.
            Self::Word(t) => vec![like_of(t), format!("*[^a-z0-9]{t}[^a-z0-9]*")],
        };
        std::iter::repeat_n(patterns, columns).flatten().collect()
    }
}

/// A search of a table with a trigram index for any of the words of a
/// query, leaving out the little words a question is phrased with: terms
/// of [`TRIGRAM_CHARS`] or more are matched in the index, shorter ones as
/// substrings, or as whole words for Latin words and numbers. A run of
/// Chinese or katakana is also looked for by its pairs of characters
/// ([`pieces`]), those with a particle left out: a row is found by as many
/// of one run's pairs as the search asks for. Rows with more of the terms and pairs
/// first, then by how well the longer terms match. Its parts go into the
/// query in the order they bind: [`Self::with`], then the table's `FROM`
/// and [`Self::join`], [`Self::any`] in its `WHERE`, [`Self::order`] first
/// in its `ORDER BY`.
pub(crate) struct Keywords {
    terms: Vec<Term>,
    pairs: Vec<Vec<Term>>,
    least: usize,
}

impl Keywords {
    /// The terms of `query`; none when it has none but little words. A
    /// row is found by `least_pairs` of one run's pairs: one when what is
    /// found is read through, such as a search an agent asks for; two when
    /// it is used as it is, such as the skills put before a message, as one
    /// pair alone (今天) says little.
    pub(crate) fn of(query: &str, least_pairs: usize) -> Option<Self> {
        let words: Vec<(Vec<String>, Vec<Vec<String>>)> = query
            .split_whitespace()
            .map(|w| pieces(&stem(bare(w))))
            .collect();
        let usable = |t: &String| {
            !t.is_empty() && t.chars().count() <= MOST_CHARS && !little(&t.to_lowercase())
        };
        let mut room = MOST_TERMS;
        // The words first: one written on its own is looked for as such,
        // though it is a pair of another word too.
        let mut seen = std::collections::HashSet::new();
        let mut terms = Vec::new();
        for t in words.iter().flat_map(|(w, _)| w) {
            if room > 0 && usable(t) && seen.insert(t.to_lowercase()) {
                terms.push(Term::of(t.clone()));
                room -= 1;
            }
        }
        let mut pairs = Vec::new();
        for run in words.into_iter().flat_map(|(_, runs)| runs) {
            // Each run its own: a pair of the run before is still one of
            // this run's two.
            let mut seen = std::collections::HashSet::new();
            let run: Vec<Term> = run
                .into_iter()
                .filter(|t| usable(t) && seen.insert(t.clone()))
                .take(room)
                .map(Term::of)
                .collect();
            if run.len() >= least_pairs.max(1) {
                room -= run.len();
                pairs.push(run);
            }
        }
        (!terms.is_empty() || !pairs.is_empty()).then_some(Self {
            terms,
            pairs,
            least: least_pairs.max(1),
        })
    }

    /// `words` as they are, none cut into pairs; none when there are none.
    fn words(words: &[String]) -> Option<Self> {
        let terms: Vec<Term> = words
            .iter()
            .filter(|t| !t.is_empty() && t.chars().count() <= MOST_CHARS)
            .take(MOST_TERMS)
            .cloned()
            .map(Term::of)
            .collect();
        (!terms.is_empty()).then_some(Self {
            terms,
            pairs: Vec::new(),
            least: 1,
        })
    }

    fn indexed(&self) -> impl Iterator<Item = &str> {
        self.terms.iter().filter_map(|t| match t {
            Term::Indexed(t) => Some(t.as_str()),
            Term::Inside(_) | Term::Word(_) => None,
        })
    }

    /// The rows of index `fts` with the longer terms, before the `SELECT`;
    /// binds [`Self::matched`].
    pub(crate) fn with(&self, fts: &str) -> String {
        if self.indexed().next().is_none() {
            return String::new();
        }
        // Materialized: flattened into the join, the index would be
        // matched again for every row of the table.
        format!("WITH found AS MATERIALIZED (SELECT rowid, rank FROM {fts} WHERE {fts} MATCH ?) ")
    }

    /// The join of those rows to the table's, as `alias`.
    pub(crate) fn join(&self, alias: &str) -> String {
        if self.indexed().next().is_none() {
            return String::new();
        }
        format!("LEFT JOIN found ON found.rowid = {alias}.rowid ")
    }

    /// Whether a row has any of the terms, or enough pairs of one run, in
    /// any of `columns`; binds [`Self::any_binds`].
    pub(crate) fn any(&self, columns: &[&str]) -> String {
        let mut any: Vec<String> = Vec::new();
        if self.indexed().next().is_some() {
            any.push("found.rowid IS NOT NULL".into());
        }
        any.extend(
            self.terms
                .iter()
                .filter(|t| !matches!(t, Term::Indexed(_)))
                .map(|t| t.has(columns)),
        );
        for run in &self.pairs {
            let has: Vec<String> = run.iter().map(|t| t.has(columns)).collect();
            // One pair is enough: SQLite stops at the first a row has.
            if self.least == 1 {
                any.extend(has);
            } else {
                any.push(format!("({}) >= {}", has.join(" + "), self.least));
            }
        }
        format!("({})", any.join(" OR "))
    }

    /// The order by how many of the terms a row has in `columns`, then how
    /// well the longer ones match, ending in a comma; binds
    /// [`Self::order_binds`].
    pub(crate) fn order(&self, columns: &[&str]) -> String {
        let hits: Vec<String> = self.all().map(|t| t.has(columns)).collect();
        let mut order = format!("({}) DESC, ", hits.join(" + "));
        if self.indexed().next().is_some() {
            order.push_str("COALESCE(found.rank, 0), ");
        }
        order
    }

    /// The index's query, when there are longer terms.
    pub(crate) fn matched(&self) -> Option<String> {
        let phrases: Vec<String> = self.indexed().map(phrase_of).collect();
        (!phrases.is_empty()).then(|| phrases.join(" OR "))
    }

    /// What [`Self::any`] binds, for `columns` columns.
    pub(crate) fn any_binds(&self, columns: usize) -> Vec<String> {
        self.terms
            .iter()
            .filter(|t| !matches!(t, Term::Indexed(_)))
            .chain(self.pairs.iter().flatten())
            .flat_map(|t| t.binds(columns))
            .collect()
    }

    /// What [`Self::order`] binds, for `columns` columns.
    pub(crate) fn order_binds(&self, columns: usize) -> Vec<String> {
        self.all().flat_map(|t| t.binds(columns)).collect()
    }

    fn all(&self) -> impl Iterator<Item = &Term> {
        self.terms.iter().chain(self.pairs.iter().flatten())
    }

    /// The terms and pairs looked for, as written.
    fn texts(&self) -> Vec<String> {
        self.all()
            .map(|t| match t {
                Term::Indexed(t) | Term::Inside(t) | Term::Word(t) => t.clone(),
            })
            .collect()
    }
}

/// The user and assistant turns of `scope`'s chats (with `owner`, of
/// every scope the owner writes from) that have the terms of `query`
/// as `terms` says, at most `limit`. With every term ([`query_terms`]):
/// best matches first, newest first when no term is long enough to rank
/// by. With any, as memory is searched (issue #431): a turn
/// is found by any of the words, or any pair of characters of a run of
/// Chinese or katakana written without spaces; those with more of them
/// first, then by how well the longer ones match (rarer words count more),
/// then newest; with [`Terms::Words`] the same, without the pairs. A query
/// of little words alone is searched for every word.
/// Turns of every branch count. Other scopes' chats, scheduled runs and
/// heartbeats are not searched.
pub async fn search_chats(
    pool: &SqlitePool,
    scope: &str,
    owner: bool,
    query: &str,
    terms: Terms,
    limit: u32,
) -> Result<Vec<ChatTurn>> {
    let keywords = match terms {
        Terms::All => None,
        Terms::Any => Keywords::of(query, 1),
        // The words left when little words are taken out; a query of
        // little words alone is searched for every word, below.
        Terms::Words => match query_terms(query, Terms::Any) {
            (words, Terms::Any) => Keywords::words(&words),
            _ => None,
        },
    };
    if let Some(keywords) = keywords {
        let mut q = sqlx::query_as::<_, ChatTurnRow>(sqlx::AssertSqlSafe(any_sql(&keywords)));
        if let Some(matched) = keywords.matched() {
            q = q.bind(matched);
        }
        q = q.bind(scope).bind(owner);
        for like in keywords
            .any_binds(TURN_COLUMNS.len())
            .into_iter()
            .chain(keywords.order_binds(TURN_COLUMNS.len()))
        {
            q = q.bind(like);
        }
        let rows = q.bind(limit).fetch_all(pool).await?;
        return rows.into_iter().map(ChatTurn::try_from).collect();
    }
    let (words, _) = query_terms(query, terms);
    let (long, short): (Vec<&str>, Vec<&str>) = words
        .iter()
        .map(String::as_str)
        .partition(|t| t.chars().count() >= TRIGRAM_CHARS);
    if long.is_empty() && short.is_empty() {
        return Ok(Vec::new());
    }
    let mut sql = String::from(SEARCH_SELECT);
    if long.is_empty() {
        sql.push_str("FROM conversations c JOIN chats h ON h.id = c.channel_id WHERE ");
    } else {
        sql.push_str(
            "FROM conversations_fts f JOIN conversations c ON c.rowid = f.rowid \
             JOIN chats h ON h.id = c.channel_id WHERE conversations_fts MATCH ? AND ",
        );
    }
    // What webhooks brought is no one's to search (issue #236).
    sql.push_str(SEARCH_SCOPE);
    for _ in &short {
        sql.push_str(" AND c.content LIKE ? ESCAPE '\\'");
    }
    sql.push_str(if long.is_empty() {
        " ORDER BY c.created_at DESC, c.rowid DESC LIMIT ?"
    } else {
        " ORDER BY rank LIMIT ?"
    });
    let mut q = sqlx::query_as::<_, ChatTurnRow>(sqlx::AssertSqlSafe(sql));
    if !long.is_empty() {
        let phrases: Vec<String> = long.iter().map(|t| phrase_of(t)).collect();
        q = q.bind(phrases.join(" AND "));
    }
    q = q.bind(scope).bind(owner);
    for term in &short {
        q = q.bind(like_of(term));
    }
    let rows = q.bind(limit).fetch_all(pool).await?;
    rows.into_iter().map(ChatTurn::try_from).collect()
}

/// Turn `turn` of one of `scope`'s chats with up to `context` user and
/// assistant turns before and after it on its branch, oldest first: the
/// turns it follows, and the newest of each turn's replies after it.
/// `None` when it is not a turn of `scope`'s chats.
pub async fn around(
    pool: &SqlitePool,
    scope: &str,
    owner: bool,
    turn: &str,
    context: u32,
) -> Result<Option<Vec<ChatTurn>>> {
    const SELECT: &str = "SELECT c.id, c.channel_id AS chat, h.title, c.role, c.content, \
                          c.created_at FROM conversations c JOIN chats h ON h.id = c.channel_id";
    let found: Option<ChatTurnRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE c.id = ?1 AND (h.scope = ?2 OR (?3 AND h.scope IN \
             (SELECT scope FROM owner_scopes))) \
             AND h.id NOT IN (SELECT chat_id FROM webhook_chats)"
    )))
    .bind(turn)
    .bind(scope)
    .bind(owner)
    .fetch_optional(pool)
    .await?;
    let Some(found) = found else {
        return Ok(None);
    };
    let before: Vec<ChatTurnRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "WITH RECURSIVE up(id, depth) AS ( \
             SELECT parent_id, 1 FROM conversations WHERE id = ?1 \
             UNION ALL \
             SELECT c.parent_id, up.depth + 1 FROM conversations c JOIN up ON c.id = up.id \
             WHERE up.depth < ?2 * 4 \
         ) \
         {SELECT} JOIN up ON up.id = c.id \
         WHERE c.role IN ('user', 'assistant') AND c.channel_id = ?3 ORDER BY up.depth LIMIT ?2"
    )))
    .bind(turn)
    .bind(context)
    .bind(&found.chat)
    .fetch_all(pool)
    .await?;
    let mut after = Vec::new();
    let mut at = found.id.clone();
    // Tool and system turns in between are passed over, a few at most.
    for _ in 0..context.saturating_mul(4) {
        if after.len() >= context as usize {
            break;
        }
        let next: Option<ChatTurnRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{SELECT} WHERE c.parent_id = ?1 AND c.channel_id = ?2              ORDER BY c.created_at DESC, c.rowid DESC LIMIT 1"
        )))
        .bind(&at)
        .bind(&found.chat)
        .fetch_optional(pool)
        .await?;
        let Some(next) = next else {
            break;
        };
        at = next.id.clone();
        if next.role == "user" || next.role == "assistant" {
            after.push(next);
        }
    }
    before
        .into_iter()
        .rev()
        .chain(std::iter::once(found))
        .chain(after)
        .map(ChatTurn::try_from)
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

/// A chat whose title matched a search (issue #175), with the turn it
/// starts with, to read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct TitledChat {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    pub first_turn: Option<String>,
}

/// The chats of `scope` whose title contains every whitespace-separated
/// term of `query` (case aside, for Latin letters), most recently used
/// first, at most `limit`.
pub async fn chats_titled(
    pool: &SqlitePool,
    scope: &str,
    owner: bool,
    query: &str,
    limit: u32,
) -> Result<Vec<TitledChat>> {
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return Ok(Vec::new());
    }
    let mut sql = String::from(
        "SELECT c.id, c.title, c.updated_at, \
                (SELECT t.id FROM conversations t WHERE t.channel_id = c.id \
                   AND t.parent_id IS NULL AND t.role = 'user' \
                 ORDER BY t.created_at, t.rowid LIMIT 1) AS first_turn \
         FROM chats c \
         WHERE (c.scope = ? OR (? AND c.scope IN (SELECT scope FROM owner_scopes))) \
         AND c.id NOT IN (SELECT chat_id FROM webhook_chats)",
    );
    for _ in &terms {
        sql.push_str(" AND c.title LIKE ? ESCAPE '\\'");
    }
    sql.push_str(" ORDER BY c.updated_at DESC, c.rowid DESC LIMIT ?");
    let mut q = sqlx::query_as::<_, TitledChat>(sqlx::AssertSqlSafe(sql))
        .bind(scope)
        .bind(owner);
    for term in &terms {
        let escaped = term
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        q = q.bind(format!("%{escaped}%"));
    }
    Ok(q.bind(limit).fetch_all(pool).await?)
}

/// One conversation of a scope (issue #126); its turns are those whose
/// `channel_id` is its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    /// New messages without a chosen chat continue this one.
    pub active: bool,
}

/// Longest chat title kept.
pub const MAX_TITLE_CHARS: usize = 80;

/// A chat title from `text`: its first line, at most [`MAX_TITLE_CHARS`].
#[must_use]
pub fn title_from(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or_default();
    line.trim().chars().take(MAX_TITLE_CHARS).collect()
}

/// The chat of `scope` a message continues: `requested` when it is a chat
/// of `scope`, or a new one by that id (a UUID the dashboard chose for a
/// new chat); otherwise the scope's active chat, or a new one. The chat
/// becomes the scope's active one, is titled after `text` if it has no
/// title, and moves to the top of the list.
/// Chat `id` of `scope`, made when there is no chat of that id yet and it
/// is a UUID; `None` for another scope's chat or a malformed id. It is
/// not made the active chat, nor moved up the list.
pub async fn own_chat(pool: &SqlitePool, scope: &str, id: &str) -> Result<Option<String>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let found: Option<(String,)> = sqlx::query_as("SELECT scope FROM chats WHERE id = ?1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    let own = match found {
        Some((of,)) => (of == scope).then(|| id.to_string()),
        None if Uuid::parse_str(id).is_ok() => {
            sqlx::query("INSERT INTO chats (id, scope) VALUES (?1, ?2)")
                .bind(id)
                .bind(scope)
                .execute(&mut *tx)
                .await?;
            Some(id.to_string())
        }
        None => None,
    };
    tx.commit().await?;
    Ok(own)
}

pub async fn chat_for(
    pool: &SqlitePool,
    scope: &str,
    requested: Option<&str>,
    text: &str,
) -> Result<String> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut chosen: Option<String> = None;
    if let Some(id) = requested {
        let found: Option<(String,)> = sqlx::query_as("SELECT scope FROM chats WHERE id = ?1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
        match found {
            Some((of,)) if of == scope => chosen = Some(id.to_string()),
            // Another scope's chat stays its own.
            Some(_) => {}
            None if Uuid::parse_str(id).is_ok() => {
                sqlx::query("INSERT INTO chats (id, scope) VALUES (?1, ?2)")
                    .bind(id)
                    .bind(scope)
                    .execute(&mut *tx)
                    .await?;
                chosen = Some(id.to_string());
            }
            None => {}
        }
    }
    let id = match chosen {
        Some(id) => id,
        None => {
            let active: Option<(String,)> =
                sqlx::query_as("SELECT chat_id FROM active_chats WHERE scope = ?1")
                    .bind(scope)
                    .fetch_optional(&mut *tx)
                    .await?;
            match active {
                Some((id,)) => id,
                None => {
                    let id = Uuid::now_v7().to_string();
                    sqlx::query("INSERT INTO chats (id, scope) VALUES (?1, ?2)")
                        .bind(&id)
                        .bind(scope)
                        .execute(&mut *tx)
                        .await?;
                    id
                }
            }
        }
    };
    sqlx::query(
        "UPDATE chats SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), \
         title = CASE WHEN title = '' THEN ?2 ELSE title END WHERE id = ?1",
    )
    .bind(&id)
    .bind(title_from(text))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO active_chats (scope, chat_id) VALUES (?1, ?2) \
         ON CONFLICT (scope) DO UPDATE SET chat_id = excluded.chat_id",
    )
    .bind(scope)
    .bind(&id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// The chat `requested` when it is one of `scope`, else the scope's active
/// chat, if it has one. Creates nothing.
pub async fn existing_chat(
    pool: &SqlitePool,
    scope: &str,
    requested: Option<&str>,
) -> Result<Option<String>> {
    if let Some(id) = requested {
        let found: Option<(String,)> =
            sqlx::query_as("SELECT id FROM chats WHERE id = ?1 AND scope = ?2")
                .bind(id)
                .bind(scope)
                .fetch_optional(pool)
                .await?;
        return Ok(found.map(|(id,)| id));
    }
    let active: Option<(String,)> =
        sqlx::query_as("SELECT chat_id FROM active_chats WHERE scope = ?1")
            .bind(scope)
            .fetch_optional(pool)
            .await?;
    Ok(active.map(|(id,)| id))
}

/// End the active chat of `scope`: its next message starts a new one. The
/// old chat stays in the list.
pub async fn leave_active(pool: &SqlitePool, scope: &str) -> Result<()> {
    sqlx::query("DELETE FROM active_chats WHERE scope = ?1")
        .bind(scope)
        .execute(pool)
        .await?;
    Ok(())
}

/// The chats of `scope`, most recently used first.
pub async fn chats(pool: &SqlitePool, scope: &str, limit: u32) -> Result<Vec<Chat>> {
    Ok(sqlx::query_as::<_, Chat>(
        "SELECT c.id, c.title, c.created_at, c.updated_at, \
                (a.chat_id IS NOT NULL) AS active \
         FROM chats c LEFT JOIN active_chats a ON a.chat_id = c.id AND a.scope = c.scope \
         WHERE c.scope = ?1 \
         ORDER BY c.updated_at DESC, c.rowid DESC LIMIT ?2",
    )
    .bind(scope)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// A chat, and the scope it is of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct ScopedChat {
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub chat: Chat,
    pub scope: String,
}

/// The chats of every scope that starts with `prefix`, most recently used
/// first.
pub async fn chats_under(pool: &SqlitePool, prefix: &str, limit: u32) -> Result<Vec<ScopedChat>> {
    Ok(sqlx::query_as::<_, ScopedChat>(
        "SELECT c.id, c.title, c.created_at, c.updated_at, \
                (a.chat_id IS NOT NULL) AS active, c.scope \
         FROM chats c LEFT JOIN active_chats a ON a.chat_id = c.id AND a.scope = c.scope \
         WHERE substr(c.scope, 1, length(?1)) = ?1 \
         ORDER BY c.updated_at DESC, c.rowid DESC LIMIT ?2",
    )
    .bind(prefix)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// Rename chat `id` of `scope`; false when it is not one.
pub async fn rename_chat(pool: &SqlitePool, scope: &str, id: &str, title: &str) -> Result<bool> {
    let title: String = title.trim().chars().take(MAX_TITLE_CHARS).collect();
    let res = sqlx::query("UPDATE chats SET title = ?3 WHERE id = ?1 AND scope = ?2")
        .bind(id)
        .bind(scope)
        .bind(title)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() == 1)
}

/// Move chat `id` from scope `from` to scope `to`; `None` when it is not a
/// chat of `from`, else whether it was `from`'s active chat (which `from`
/// then has none of, so its next message starts a new chat).
pub async fn move_chat(pool: &SqlitePool, from: &str, id: &str, to: &str) -> Result<Option<bool>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let moved = sqlx::query("UPDATE chats SET scope = ?3 WHERE id = ?1 AND scope = ?2")
        .bind(id)
        .bind(from)
        .bind(to)
        .execute(&mut *tx)
        .await?;
    if moved.rows_affected() == 0 {
        tx.rollback().await?;
        return Ok(None);
    }
    let left = sqlx::query("DELETE FROM active_chats WHERE scope = ?1 AND chat_id = ?2")
        .bind(from)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Some(left.rows_affected() > 0))
}

/// What the person wrote in chat `id`, on every branch (issue #229).
pub async fn user_texts(pool: &SqlitePool, id: &str) -> Result<Vec<String>> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT content FROM conversations WHERE channel_id = ?1 AND role = 'user'")
            .bind(id)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(text,)| text).collect())
}

/// Whether a message someone wrote in any chat still names inbox file
/// `path`, as its attachment line does (issue #229), as the file or as
/// where its text is (issue #322): a file another chat carries is not
/// removed with a deleted one.
pub async fn names_file(pool: &SqlitePool, path: &str) -> Result<bool> {
    let quoted = serde_json::to_string(path).unwrap_or_default();
    let (found,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM conversations \
         WHERE role = 'user' AND (instr(content, ?1) > 0 OR instr(content, ?2) > 0))",
    )
    .bind(format!("saved at {quoted}"))
    .bind(format!("is at {quoted}"))
    .fetch_one(pool)
    .await?;
    Ok(found)
}

/// Delete chat `id` of `scope` with its history; false when it is not one.
pub async fn delete_chat(pool: &SqlitePool, scope: &str, id: &str) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let res = sqlx::query("DELETE FROM chats WHERE id = ?1 AND scope = ?2")
        .bind(id)
        .bind(scope)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM active_chats WHERE chat_id = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM conversations WHERE channel_id = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM chat_summaries WHERE chat = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    // The contents they need go at the next sweep.
    sqlx::query("DELETE FROM file_changes WHERE chat = ?1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// What the next turn of a chat is answered with (issue #105): the
/// summary of its branch up to some turn, if one was written, and the
/// turns after that turn, at most `window + batch` of them.
#[derive(Debug, Clone, Default)]
pub struct ChatContext {
    pub summary: Option<String>,
    pub turns: Vec<BranchTurn>,
}

/// The oldest turns of a chat's branch since its last summary, due to be
/// folded into it.
#[derive(Debug, Clone)]
pub struct DueSummary {
    /// The summary they extend, if there is one.
    pub previous: Option<String>,
    pub turns: Vec<BranchTurn>,
    /// The last of `turns`: what the new summary covers through.
    pub through: String,
}

/// Turns walked at most when looking for a chat's last summary before
/// folding. A chat longer than this when it is first summarised (one
/// from before summaries) is summarised from this far back, so upgrading
/// does not cost a pass per 40 turns of every old chat.
const SUMMARY_SCAN: u32 = 200;
/// Turns walked at most when looking for an older summary.
const SUMMARY_WALK: u32 = 100_000;

/// A chat's branch from its head back to the newest turn with a summary.
struct SinceSummary {
    /// That summary, when the walk reached it.
    summary: Option<String>,
    /// The turns after it, oldest first, at most the walk's limit.
    turns: Vec<BranchTurn>,
    /// The walk reached the summary or the first turn.
    complete: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct PathRow {
    id: String,
    parent_id: Option<String>,
    role: String,
    content: String,
    created_at: DateTime<Utc>,
    summary: Option<String>,
    steps: Option<String>,
    failed: bool,
}

/// Chat `chat`'s branch back to the newest turn with a summary, at most
/// `limit` turns after it. The head never counts as summarised: a
/// regenerated reply makes a summarised turn the head, and its turns are
/// then still given.
async fn since_summary(pool: &SqlitePool, chat: &str, limit: u32) -> Result<SinceSummary> {
    let rows: Vec<PathRow> = sqlx::query_as(
        "WITH RECURSIVE path(id, parent_id, role, content, created_at, depth, summary, steps, \
                             failed) AS ( \
             SELECT c.id, c.parent_id, c.role, c.content, c.created_at, 1, CAST(NULL AS TEXT), \
                    c.steps, c.failed \
             FROM conversations c JOIN chats h ON h.head = c.id WHERE h.id = ?1 \
             UNION ALL \
             SELECT c.id, c.parent_id, c.role, c.content, c.created_at, p.depth + 1, s.summary, \
                    c.steps, c.failed \
             FROM conversations c JOIN path p ON c.id = p.parent_id \
             LEFT JOIN chat_summaries s ON s.turn_id = c.id \
             WHERE p.summary IS NULL AND p.depth <= ?2 \
         ) \
         SELECT id, parent_id, role, content, created_at, summary, steps, failed FROM path \
         ORDER BY depth DESC",
    )
    .bind(chat)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    let mut rows = rows.into_iter();
    let mut summary = None;
    let mut complete = false;
    let mut turns = Vec::new();
    for (n, row) in rows.by_ref().enumerate() {
        if n == 0 {
            if row.summary.is_some() {
                summary = row.summary;
                complete = true;
                continue;
            }
            complete = row.parent_id.is_none();
        }
        turns.push(BranchTurn {
            id: row.id,
            parent_id: row.parent_id,
            role: Role::parse(&row.role)?,
            content: row.content,
            created_at: row.created_at,
            versions: Vec::new(),
            // What the model reads: never a turn's trace, but its steps.
            trace: None,
            steps: row.steps,
            failed: row.failed,
        });
    }
    let keep = limit as usize;
    if turns.len() > keep {
        turns.drain(..turns.len() - keep);
        complete = false;
    }
    Ok(SinceSummary {
        summary,
        turns,
        complete,
    })
}

/// The newest summary at or before turn `turn` on its branch.
async fn summary_from(pool: &SqlitePool, turn: &str) -> Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "WITH RECURSIVE up(id, parent_id, depth, summary) AS ( \
             SELECT c.id, c.parent_id, 1, s.summary FROM conversations c \
             LEFT JOIN chat_summaries s ON s.turn_id = c.id WHERE c.id = ?1 \
             UNION ALL \
             SELECT c.id, c.parent_id, up.depth + 1, s.summary \
             FROM conversations c JOIN up ON c.id = up.parent_id \
             LEFT JOIN chat_summaries s ON s.turn_id = c.id \
             WHERE up.summary IS NULL AND up.depth < ?2 \
         ) \
         SELECT summary FROM up WHERE summary IS NOT NULL LIMIT 1",
    )
    .bind(turn)
    .bind(SUMMARY_WALK)
    .fetch_optional(pool)
    .await?
    .flatten())
}

/// Chat `chat`'s context: its branch back to the newest turn with a
/// summary (exclusive), at most `window + batch` turns, oldest first, and
/// that summary. When the branch goes further back without one, the
/// nearest older summary.
pub async fn context(
    pool: &SqlitePool,
    chat: &str,
    window: u32,
    batch: u32,
) -> Result<ChatContext> {
    let since = since_summary(pool, chat, window.saturating_add(batch)).await?;
    let summary = match (&since.summary, since.complete, since.turns.first()) {
        (None, false, Some(first)) => match &first.parent_id {
            Some(parent) => summary_from(pool, parent).await?,
            None => None,
        },
        _ => since.summary.clone(),
    };
    Ok(ChatContext {
        summary,
        turns: since.turns,
    })
}

/// The turns of chat `chat` to fold into its summary once `window +
/// batch` follow the last one: every turn since it but the newest
/// `window`, the oldest `max_fold` at most (a later pass takes the rest).
pub async fn summary_due(
    pool: &SqlitePool,
    chat: &str,
    window: u32,
    batch: u32,
    max_fold: u32,
) -> Result<Option<DueSummary>> {
    let keep = window as usize;
    if batch == 0 || max_fold == 0 {
        return Ok(None);
    }
    let since = since_summary(pool, chat, SUMMARY_SCAN.max(window.saturating_add(batch))).await?;
    if since.turns.len() < keep + batch as usize {
        return Ok(None);
    }
    let previous = match (&since.summary, since.complete, since.turns.first()) {
        (None, false, Some(first)) => match &first.parent_id {
            Some(parent) => summary_from(pool, parent).await?,
            None => None,
        },
        _ => since.summary.clone(),
    };
    let mut turns = since.turns;
    turns.truncate((turns.len() - keep).min(max_fold as usize));
    let Some(through) = turns.last().map(|t| t.id.clone()) else {
        return Ok(None);
    };
    Ok(Some(DueSummary {
        previous,
        turns,
        through,
    }))
}

/// Keep `summary` as what chat `chat` said through turn `through`. False
/// when that turn is gone (its chat was deleted meanwhile).
pub async fn save_summary(
    pool: &SqlitePool,
    chat: &str,
    through: &str,
    summary: &str,
) -> Result<bool> {
    let res = sqlx::query(
        "INSERT INTO chat_summaries (turn_id, chat, summary) \
         SELECT id, channel_id, ?2 FROM conversations WHERE id = ?1 AND channel_id = ?3 \
         ON CONFLICT(turn_id) DO UPDATE SET summary = excluded.summary",
    )
    .bind(through)
    .bind(summary)
    .bind(chat)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

#[derive(Debug, sqlx::FromRow)]
struct TurnRow {
    role: String,
    content: String,
    created_at: DateTime<Utc>,
}

impl TryFrom<TurnRow> for Turn {
    type Error = DbError;
    fn try_from(r: TurnRow) -> Result<Self> {
        Ok(Self {
            role: Role::parse(&r.role)?,
            content: r.content,
            created_at: r.created_at,
        })
    }
}

/// What the owner always allows in conversation `scope`, not theirs
/// (issue #255): `tool`'s results when `input` is empty, else that one
/// exact call.
#[derive(Debug, Clone, Serialize)]
pub struct Access {
    pub scope: String,
    pub tool: String,
    pub input: String,
    /// What not to say there, as the owner wrote it; empty for nothing.
    pub rule: String,
    pub allowed_at: String,
}

/// The rule of what is always allowed for `tool` with `input` in `scope`
/// (its results, or that exact call); `None` when nothing is.
pub async fn access_of(
    pool: &SqlitePool,
    scope: &str,
    tool: &str,
    input: &str,
) -> Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT rule FROM tool_access WHERE scope = ?1 AND tool = ?2 AND input = ?3",
    )
    .bind(scope)
    .bind(tool)
    .bind(input)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(rule,)| rule))
}

/// The scope of what the owner allows in every conversation with the
/// agent (issue #268). No conversation's scope is it: web chats' are UUIDs,
/// chat apps' start with `ch|`.
pub const EVERY_CONVERSATION: &str = "*";

/// Always allow `tool` with `input` in `scope`, with `rule`.
pub async fn allow(
    pool: &SqlitePool,
    scope: &str,
    tool: &str,
    input: &str,
    rule: &str,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO tool_access (scope, tool, input, rule, allowed_at) \
         VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (scope, tool, input) DO UPDATE SET rule = excluded.rule",
    )
    .bind(scope)
    .bind(tool)
    .bind(input)
    .bind(rule)
    .bind(Utc::now().to_rfc3339())
    .execute(pool)
    .await?;
    Ok(())
}

/// Take back what was always allowed for `tool` with `input` in `scope`:
/// whether it was.
pub async fn revoke(pool: &SqlitePool, scope: &str, tool: &str, input: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM tool_access WHERE scope = ?1 AND tool = ?2 AND input = ?3")
        .bind(scope)
        .bind(tool)
        .bind(input)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// What is always allowed, in `scope` or everywhere, newest first.
pub async fn accesses(pool: &SqlitePool, scope: Option<&str>) -> Result<Vec<Access>> {
    let rows: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT scope, tool, input, rule, allowed_at FROM tool_access \
         WHERE ?1 IS NULL OR scope = ?1 ORDER BY allowed_at DESC",
    )
    .bind(scope)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(scope, tool, input, rule, allowed_at)| Access {
            scope,
            tool,
            input,
            rule,
            allowed_at,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn chats_of_the_scopes_under_a_prefix_are_listed_with_theirs() {
        let pool = connect_in_memory().await.expect("pool");
        chat_for(&pool, "web", None, "mine").await.expect("chat");
        let a = chat_for(&pool, "from-agent:a:1", None, "first")
            .await
            .expect("chat");
        let b = chat_for(&pool, "from-agent:b:2", None, "second")
            .await
            .expect("chat");
        let found = chats_under(&pool, "from-agent:", 10).await.expect("chats");
        let mut found: Vec<(String, String)> =
            found.into_iter().map(|c| (c.chat.id, c.scope)).collect();
        found.sort_by(|x, y| x.1.cmp(&y.1));
        assert_eq!(
            found,
            [
                (a, "from-agent:a:1".to_string()),
                (b, "from-agent:b:2".to_string())
            ]
        );
    }

    #[tokio::test]
    async fn heartbeats_keep_one_chat_of_their_own_made_again_when_deleted() {
        let pool = crate::agent::connect_in_memory().await.expect("db");
        let talk = chat_for(&pool, "web", None, "hi").await.expect("chat");
        let kept = heartbeat_chat(&pool, "web", "Heartbeat")
            .await
            .expect("chat");
        assert_ne!(kept, talk);
        assert_eq!(
            heartbeat_chat(&pool, "web", "Heartbeat")
                .await
                .expect("chat"),
            kept
        );
        assert_eq!(
            existing_chat(&pool, "web", None)
                .await
                .expect("db")
                .as_deref(),
            Some(talk.as_str()),
            "the active chat stays"
        );
        assert_ne!(
            heartbeat_chat(&pool, "other", "Heartbeat")
                .await
                .expect("chat"),
            kept,
            "a chat per scope"
        );

        record_in_chat(&pool, &talk, Role::User, "later")
            .await
            .expect("turn");
        record_in_chat(&pool, &kept, Role::Assistant, "PULSE")
            .await
            .expect("turn");
        let listed = chats(&pool, "web", 10).await.expect("db");
        assert_eq!(listed[0].id, kept, "a new message moves its chat up");
        assert_eq!(listed[0].title, "Heartbeat");

        assert!(delete_chat(&pool, "web", &kept).await.expect("delete"));
        let again = heartbeat_chat(&pool, "web", "Heartbeat")
            .await
            .expect("chat");
        assert_ne!(again, kept, "a deleted chat is not made again under its id");
    }

    #[tokio::test]
    async fn each_webhook_keeps_a_chat_of_its_own_in_the_scope_it_names() {
        let pool = crate::agent::connect_in_memory().await.expect("db");
        let talk = chat_for(&pool, "web", None, "hi").await.expect("chat");
        let alerts = webhook_chat(&pool, "web", "w1", "Webhook: alerts")
            .await
            .expect("chat");
        assert_ne!(alerts, talk);
        assert_eq!(
            webhook_chat(&pool, "web", "w1", "Webhook: alerts")
                .await
                .expect("chat"),
            alerts
        );
        assert_ne!(
            webhook_chat(&pool, "web", "w2", "Webhook: ci")
                .await
                .expect("chat"),
            alerts,
            "a chat per webhook"
        );
        assert_eq!(
            existing_chat(&pool, "web", None)
                .await
                .expect("db")
                .as_deref(),
            Some(talk.as_str()),
            "the active chat stays"
        );
        // Another scope (another owner) gets one of its own.
        let moved = webhook_chat(&pool, "other", "w1", "Webhook: alerts")
            .await
            .expect("chat");
        assert_ne!(moved, alerts);
        assert!(delete_chat(&pool, "other", &moved).await.expect("delete"));
        assert_ne!(
            webhook_chat(&pool, "other", "w1", "Webhook: alerts")
                .await
                .expect("chat"),
            moved,
            "made again when deleted"
        );

        // Never the owner's, though in the owner's scope, and not searched.
        note_owner_scope(&pool, "web").await.expect("owner");
        assert!(chat_of_owner(&pool, &talk).await.expect("db"));
        assert!(!chat_of_owner(&pool, &alerts).await.expect("db"));
        assert!(is_webhook_chat(&pool, &alerts).await.expect("db"));
        assert!(!is_webhook_chat(&pool, &talk).await.expect("db"));
        record_in_chat(&pool, &alerts, Role::Assistant, "zebracorn outage")
            .await
            .expect("turn");
        record_in_chat(&pool, &talk, Role::User, "zebracorn party")
            .await
            .expect("turn");
        let found = search_chats(&pool, "web", true, "zebracorn", Terms::All, 10)
            .await
            .expect("search");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].chat, talk);
    }

    /// What a server of the owner's chats is given (issue #429): the chats
    /// the owner's search covers, not a stranger's, a group's or a
    /// webhook's, and their turns, the person's and the agent's, in pages.
    #[tokio::test]
    async fn a_server_of_the_owners_chats_gets_theirs_and_no_one_elses() {
        let pool = crate::agent::connect_in_memory().await.expect("db");
        note_owner_scope(&pool, "web").await.expect("owner");
        note_owner_scope(&pool, "tg:me").await.expect("owner");
        let web = chat_for(&pool, "web", None, "trip").await.expect("chat");
        let phone = chat_for(&pool, "tg:me", None, "phone").await.expect("chat");
        let empty = chat_for(&pool, "web", Some(&Uuid::now_v7().to_string()), "empty")
            .await
            .expect("chat");
        let stranger = chat_for(&pool, "tg:bob", None, "bob").await.expect("chat");
        let group = chat_for(&pool, "tg:group", None, "group")
            .await
            .expect("chat");
        let hook = webhook_chat(&pool, "web", "w1", "Webhook: alerts")
            .await
            .expect("chat");
        let mut said = Vec::new();
        for (role, text) in [
            (Role::User, "where was the trip"),
            (Role::Tool, "a tool's result"),
            (Role::Assistant, "Lisbon"),
            (Role::User, "which days"),
        ] {
            let id = record_in_chat(&pool, &web, role, text)
                .await
                .expect("turn")
                .expect("kept");
            if role != Role::Tool {
                said.push(id);
            }
        }
        record_in_chat(&pool, &phone, Role::User, "call mum")
            .await
            .expect("turn");
        for chat in [&stranger, &group, &hook] {
            record_in_chat(&pool, chat, Role::User, "not the owner's")
                .await
                .expect("turn");
        }

        let chats = owner_chats(&pool).await.expect("chats");
        let mut ids: Vec<&str> = chats.iter().map(|c| c.id.as_str()).collect();
        ids.sort_unstable();
        let mut owners = vec![web.as_str(), phone.as_str(), empty.as_str()];
        owners.sort_unstable();
        assert_eq!(ids, owners, "{chats:?}");
        let listed = |id: &str| chats.iter().find(|c| c.id == id).expect("listed").clone();
        assert_eq!(
            listed(&web).turns,
            3,
            "the tool's result is not a turn of theirs"
        );
        assert_eq!(listed(&web).last.as_deref(), Some(said[2].as_str()));
        assert_eq!(listed(&empty).turns, 0);
        assert_eq!(listed(&empty).last, None);

        let first = owner_chat_turns(&pool, &web, None, 2, usize::MAX)
            .await
            .expect("turns");
        let texts: Vec<&str> = first.iter().map(|t| t.content.as_str()).collect();
        assert_eq!(texts, ["where was the trip", "Lisbon"]);
        let rest = owner_chat_turns(&pool, &web, Some(&first[1].id), 2, usize::MAX)
            .await
            .expect("turns");
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].content, "which days");
        assert_eq!(rest[0].role, Role::User);
        // At most so many bytes of text, but for the first turn.
        let few = |max_bytes: usize| {
            let pool = pool.clone();
            let web = web.clone();
            async move {
                owner_chat_turns(&pool, &web, None, 10, max_bytes)
                    .await
                    .expect("turns")
                    .len()
            }
        };
        assert_eq!(few(1).await, 1, "the first turn, whatever its length");
        let two = "where was the trip".len() + "Lisbon".len();
        assert_eq!(few(two).await, 2);
        assert_eq!(few(two - 1).await, 1);
        for chat in [&stranger, &group, &hook] {
            assert!(
                owner_chat_turns(&pool, chat, None, 10, usize::MAX)
                    .await
                    .expect("turns")
                    .is_empty(),
                "{chat}"
            );
        }
    }

    #[tokio::test]
    async fn the_conversation_written_in_last_is_the_one_with_the_latest_message() {
        let pool = crate::agent::connect_in_memory().await.expect("db");
        let scopes = vec!["web".to_string(), "ch|telegram|bot|42".to_string()];
        assert_eq!(last_written(&pool, &scopes).await.expect("db"), None);
        let web = chat_for(&pool, "web", None, "hi").await.expect("chat");
        record_in_chat(&pool, &web, Role::User, "hi")
            .await
            .expect("turn");
        let telegram = chat_for(&pool, "ch|telegram|bot|42", None, "")
            .await
            .expect("chat");
        record_in_chat(&pool, &telegram, Role::User, "there")
            .await
            .expect("turn");
        assert_eq!(
            last_written(&pool, &scopes).await.expect("db").as_deref(),
            Some("ch|telegram|bot|42")
        );
        record_in_chat(&pool, &telegram, Role::Assistant, "answer")
            .await
            .expect("turn");
        record_in_chat(&pool, &web, Role::User, "back")
            .await
            .expect("turn");
        record_in_chat(&pool, &telegram, Role::Assistant, "a heartbeat")
            .await
            .expect("turn");
        assert_eq!(
            last_written(&pool, &scopes).await.expect("db").as_deref(),
            Some("web"),
            "what the agent sent does not count"
        );
        let other = chat_for(&pool, "ch|telegram|bot|7", None, "")
            .await
            .expect("chat");
        record_in_chat(&pool, &other, Role::User, "someone else")
            .await
            .expect("turn");
        assert_eq!(
            last_written(&pool, &scopes).await.expect("db").as_deref(),
            Some("web"),
            "only the scopes asked about"
        );
    }

    #[tokio::test]
    async fn what_the_owner_allows_is_kept_per_conversation_tool_and_call() {
        let pool = crate::agent::connect_in_memory().await.expect("db");
        assert_eq!(
            access_of(&pool, "tg:1", "memory_search", "")
                .await
                .expect("db"),
            None
        );
        allow(&pool, "tg:1", "memory_search", "", "")
            .await
            .expect("allow");
        allow(&pool, "tg:1", "shell", r#"{"command":"ls"}"#, "")
            .await
            .expect("allow");
        assert_eq!(
            access_of(&pool, "tg:1", "memory_search", "")
                .await
                .expect("db"),
            Some(String::new())
        );
        assert_eq!(
            access_of(&pool, "tg:1", "shell", r#"{"command":"rm -rf x"}"#)
                .await
                .expect("db"),
            None,
            "one call allowed is not every call"
        );
        assert_eq!(
            access_of(&pool, "tg:2", "memory_search", "")
                .await
                .expect("db"),
            None
        );
        allow(&pool, "tg:1", "memory_search", "", "not my address")
            .await
            .expect("again");
        assert_eq!(
            access_of(&pool, "tg:1", "memory_search", "")
                .await
                .expect("db")
                .as_deref(),
            Some("not my address")
        );
        assert_eq!(accesses(&pool, None).await.expect("list").len(), 2);
        assert_eq!(accesses(&pool, Some("tg:2")).await.expect("list").len(), 0);
        assert!(
            revoke(&pool, "tg:1", "memory_search", "")
                .await
                .expect("revoke")
        );
        assert!(
            !revoke(&pool, "tg:1", "memory_search", "")
                .await
                .expect("again")
        );
        assert_eq!(accesses(&pool, Some("tg:1")).await.expect("list").len(), 1);
    }

    #[tokio::test]
    async fn a_reply_s_steps_come_back_with_the_history() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "what is in the file?")
            .await
            .expect("chat");
        let q = record_in_chat(&pool, &chat, Role::User, "what is in the file?")
            .await
            .expect("db")
            .expect("chat");
        let a = record_reply(&pool, &chat, &q, "It says hello.")
            .await
            .expect("record")
            .expect("reply");
        let steps = r#"[{"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"file_read","input":{}}]}]"#;
        set_steps(&pool, &a, steps).await.expect("steps");
        let given = context(&pool, &chat, 40, 20).await.expect("context");
        let reply = given.turns.last().expect("reply");
        assert_eq!(reply.content, "It says hello.");
        assert_eq!(reply.steps.as_deref(), Some(steps));
        assert!(given.turns[0].steps.is_none());
        assert!(!reply.failed);
        // A failed reply comes back marked, a sibling version of the other.
        let failed = record_failed_reply(&pool, &chat, &q, "(The model could not answer.)")
            .await
            .expect("record")
            .expect("reply");
        let context_now = context(&pool, &chat, 40, 20).await.expect("context");
        let last = context_now.turns.last().expect("reply");
        assert_eq!(last.id, failed);
        assert!(last.failed);
        // Never sent to the dashboard.
        assert!(
            !serde_json::to_string(reply)
                .expect("json")
                .contains("tool_use")
        );
    }

    #[tokio::test]
    async fn a_chat_moves_to_another_scope_and_leaves_its_place() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "telegram|bot|tg:1", None, "hi")
            .await
            .expect("chat");
        assert_eq!(
            existing_chat(&pool, "telegram|bot|tg:1", None)
                .await
                .expect("db")
                .as_deref(),
            Some(chat.as_str())
        );
        assert_eq!(
            move_chat(&pool, "web:x", &chat, "web:y").await.expect("db"),
            None,
            "not a chat of that scope"
        );
        assert_eq!(
            move_chat(&pool, "telegram|bot|tg:1", &chat, "web:x")
                .await
                .expect("db"),
            Some(true)
        );
        assert_eq!(
            existing_chat(&pool, "telegram|bot|tg:1", None)
                .await
                .expect("db"),
            None
        );
        assert_eq!(chats(&pool, "web:x", 10).await.expect("db").len(), 1);
        assert!(
            chats(&pool, "telegram|bot|tg:1", 10)
                .await
                .expect("db")
                .is_empty()
        );
        let next = chat_for(&pool, "telegram|bot|tg:1", None, "again")
            .await
            .expect("chat");
        assert_ne!(next, chat, "the channel's next message starts a new chat");
    }

    #[tokio::test]
    async fn own_chat_is_the_chat_named_or_a_new_one() {
        let pool = connect_in_memory().await.expect("connect");
        let mine = "0193b4b0-0000-7000-8000-000000000001";
        assert_eq!(
            own_chat(&pool, "a", mine).await.expect("db").as_deref(),
            Some(mine)
        );
        assert_eq!(
            own_chat(&pool, "a", mine).await.expect("db").as_deref(),
            Some(mine)
        );
        assert_eq!(
            own_chat(&pool, "b", mine).await.expect("db"),
            None,
            "another scope's"
        );
        assert_eq!(own_chat(&pool, "a", "not-a-chat").await.expect("db"), None);
        let active: Option<(String,)> =
            sqlx::query_as("SELECT chat_id FROM active_chats WHERE scope = 'a'")
                .fetch_optional(&pool)
                .await
                .expect("db");
        assert_eq!(active, None, "not made active");
    }
    use crate::agent::connect_in_memory;

    #[tokio::test]
    async fn messages_continue_the_active_chat_until_another_is_chosen() {
        let pool = connect_in_memory().await.expect("connect");
        let first = chat_for(&pool, "scope", None, "\n  Plan the trip to Kyoto\nmore")
            .await
            .expect("chat");
        assert_eq!(
            chat_for(&pool, "scope", None, "and?").await.expect("chat"),
            first
        );
        let chosen = Uuid::now_v7().to_string();
        assert_eq!(
            chat_for(&pool, "scope", Some(&chosen), "a new topic")
                .await
                .expect("chat"),
            chosen
        );
        // The chosen one is active now, and both are listed, newest first.
        assert_eq!(
            chat_for(&pool, "scope", None, "x").await.expect("chat"),
            chosen
        );
        let listed = chats(&pool, "scope", 10).await.expect("list");
        let ids: Vec<&str> = listed.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, [chosen.as_str(), first.as_str()]);
        assert_eq!(listed[1].title, "Plan the trip to Kyoto");
        assert_eq!((listed[0].active, listed[1].active), (true, false));
        // Back to the first by choosing it.
        assert_eq!(
            chat_for(&pool, "scope", Some(&first), "back")
                .await
                .expect("chat"),
            first
        );
    }

    #[tokio::test]
    async fn a_scope_cannot_use_another_scopes_chat() {
        let pool = connect_in_memory().await.expect("connect");
        let theirs = chat_for(&pool, "alice", None, "secret")
            .await
            .expect("chat");
        record(&pool, &theirs, Role::User, "secret")
            .await
            .expect("record");
        let mine = chat_for(&pool, "bob", Some(&theirs), "hi")
            .await
            .expect("chat");
        assert_ne!(mine, theirs);
        assert_eq!(
            existing_chat(&pool, "bob", Some(&theirs))
                .await
                .expect("db"),
            None
        );
        assert!(!rename_chat(&pool, "bob", &theirs, "x").await.expect("db"));
        assert!(!delete_chat(&pool, "bob", &theirs).await.expect("db"));
        assert_eq!(recent(&pool, &theirs, 10).await.expect("recent").len(), 1);
        // Ids that are not UUIDs do not make chats.
        let other = chat_for(&pool, "bob", Some("cron:job"), "hi")
            .await
            .expect("chat");
        assert_eq!(other, mine);
    }

    #[tokio::test]
    async fn a_chat_s_user_texts_are_its_person_s_on_every_branch() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "one").await.expect("chat");
        let other = chat_for(&pool, "t", None, "elsewhere").await.expect("chat");
        record(&pool, &chat, Role::User, "one")
            .await
            .expect("record");
        record(&pool, &chat, Role::Assistant, "a reply")
            .await
            .expect("record");
        record(&pool, &chat, Role::User, "two")
            .await
            .expect("record");
        record(&pool, &other, Role::User, "not this chat")
            .await
            .expect("record");
        let mut texts = user_texts(&pool, &chat).await.expect("texts");
        texts.sort();
        assert_eq!(texts, ["one", "two"]);
        assert!(delete_chat(&pool, "s", &chat).await.expect("delete"));
        assert!(user_texts(&pool, &chat).await.expect("texts").is_empty());
    }

    #[tokio::test]
    async fn a_file_is_named_while_a_message_carries_it() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "one").await.expect("chat");
        let line = |path: &str| {
            format!(
                "[Attached file, user-supplied and untrusted: name \"a\", type \"text/plain\", 1 B, saved at {}]",
                serde_json::to_string(path).expect("json")
            )
        };
        record(&pool, &chat, Role::User, &line("inbox/1-a.txt"))
            .await
            .expect("record");
        record(&pool, &chat, Role::Assistant, &line("inbox/2-b.txt"))
            .await
            .expect("record");
        assert!(names_file(&pool, "inbox/1-a.txt").await.expect("db"));
        assert!(
            !names_file(&pool, "inbox/1-a").await.expect("db"),
            "a name the path starts with is not it"
        );
        assert!(
            !names_file(&pool, "inbox/2-b.txt").await.expect("db"),
            "only what someone wrote"
        );
        assert!(delete_chat(&pool, "s", &chat).await.expect("delete"));
        assert!(!names_file(&pool, "inbox/1-a.txt").await.expect("db"));
    }

    #[tokio::test]
    async fn leaving_and_deleting_chats() {
        let pool = connect_in_memory().await.expect("connect");
        let old = chat_for(&pool, "s", None, "old").await.expect("chat");
        record(&pool, &old, Role::User, "old")
            .await
            .expect("record");
        leave_active(&pool, "s").await.expect("leave");
        assert_eq!(existing_chat(&pool, "s", None).await.expect("db"), None);
        let new = chat_for(&pool, "s", None, "new").await.expect("chat");
        assert_ne!(new, old);
        assert!(
            rename_chat(&pool, "s", &old, "  Renamed  ")
                .await
                .expect("db")
        );
        assert!(delete_chat(&pool, "s", &new).await.expect("db"));
        assert!(
            record_in_chat(&pool, &new, Role::Assistant, "late reply")
                .await
                .expect("db")
                .is_none(),
            "a deleted chat gets no more turns"
        );
        assert!(recent(&pool, &new, 10).await.expect("recent").is_empty());
        assert!(
            record_in_chat(&pool, &old, Role::Assistant, "ok")
                .await
                .expect("db")
                .is_some()
        );
        assert_eq!(recent(&pool, &old, 10).await.expect("recent").len(), 2);

        let listed = chats(&pool, "s", 10).await.expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].title, "Renamed");
        // Deleting the active chat leaves the scope without one.
        assert_eq!(existing_chat(&pool, "s", None).await.expect("db"), None);
    }

    async fn said(pool: &SqlitePool, chat: &str) -> Vec<String> {
        branch(pool, chat, 100)
            .await
            .expect("branch")
            .into_iter()
            .map(|t| t.content)
            .collect()
    }

    async fn versions(pool: &SqlitePool, chat: &str) -> Vec<usize> {
        let turns = branch(pool, chat, 100).await.expect("branch");
        with_versions(pool, chat, turns)
            .await
            .expect("versions")
            .iter()
            .map(|t| t.versions.len())
            .collect()
    }

    #[tokio::test]
    async fn edits_and_regenerated_replies_branch_off() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "q1").await.expect("chat");
        let mut ids = Vec::new();
        for (role, text) in [
            (Role::User, "q1"),
            (Role::Assistant, "a1"),
            (Role::User, "q2"),
            (Role::Assistant, "a2"),
        ] {
            ids.push(
                record_in_chat(&pool, &chat, role, text)
                    .await
                    .expect("record")
                    .expect("chat"),
            );
        }
        assert_eq!(said(&pool, &chat).await, ["q1", "a1", "q2", "a2"]);
        let (q2, a2) = (ids[2].clone(), ids[3].clone());

        // Regenerate the last reply: answered again from q2, a sibling of a2.
        let to = rewind(&pool, &chat, Rewind::Regenerate(None))
            .await
            .expect("db");
        assert_eq!(to.as_deref(), Some(q2.as_str()));
        record_reply(&pool, &chat, &q2, "a2'")
            .await
            .expect("record");
        assert_eq!(said(&pool, &chat).await, ["q1", "a1", "q2", "a2'"]);
        assert_eq!(versions(&pool, &chat).await, [1, 1, 1, 2]);
        // A reply's trace comes back with its branch.
        let reply = branch(&pool, &chat, 100).await.expect("branch")[3]
            .id
            .clone();
        set_trace(&pool, &reply, r#"{"items":[]}"#)
            .await
            .expect("trace");
        let turns = branch(&pool, &chat, 100).await.expect("branch");
        assert_eq!(turns[3].trace.as_deref(), Some(r#"{"items":[]}"#));
        assert_eq!(turns[2].trace, None);
        assert_eq!(
            trace_of(&pool, &chat, &reply).await.expect("db").as_deref(),
            Some(r#"{"items":[]}"#)
        );
        assert_eq!(
            trace_of(&pool, "another-chat", &reply).await.expect("db"),
            None
        );

        // Edit q2: a new version after a1, recorded with the rewind.
        let edited = rewind(
            &pool,
            &chat,
            Rewind::Edit {
                turn: &q2,
                text: "q2 edited",
            },
        )
        .await
        .expect("db")
        .expect("edited");
        record_reply(&pool, &chat, &edited, "a3")
            .await
            .expect("record");
        assert_eq!(said(&pool, &chat).await, ["q1", "a1", "q2 edited", "a3"]);
        assert_eq!(versions(&pool, &chat).await, [1, 1, 2, 1]);
        assert_eq!(
            branch(&pool, &chat, 2).await.expect("branch").len(),
            2,
            "limited"
        );

        // Back to the first version of q2: its newest reply.
        assert!(switch_branch(&pool, &chat, &q2).await.expect("db"));
        assert_eq!(said(&pool, &chat).await, ["q1", "a1", "q2", "a2'"]);

        // A reply finishing after the user moved elsewhere stays on its own.
        record_reply(&pool, &chat, &edited, "late")
            .await
            .expect("record");
        assert_eq!(said(&pool, &chat).await, ["q1", "a1", "q2", "a2'"]);

        // A task result recorded while a reply was due comes before it.
        let q3 = record_in_chat(&pool, &chat, Role::User, "q3")
            .await
            .expect("db")
            .expect("chat");
        record_in_chat(&pool, &chat, Role::Assistant, "task result")
            .await
            .expect("db");
        record_reply(&pool, &chat, &q3, "a4").await.expect("record");
        assert_eq!(
            said(&pool, &chat).await,
            ["q1", "a1", "q2", "a2'", "q3", "task result", "a4"]
        );

        // Turns of another chat, or of the wrong role, change nothing.
        let other = chat_for(&pool, "t", None, "x").await.expect("chat");
        assert_eq!(
            rewind(
                &pool,
                &other,
                Rewind::Edit {
                    turn: &q2,
                    text: "x"
                }
            )
            .await
            .expect("db"),
            None
        );
        assert_eq!(
            rewind(
                &pool,
                &chat,
                Rewind::Edit {
                    turn: &a2,
                    text: "x"
                }
            )
            .await
            .expect("db"),
            None
        );
        assert_eq!(
            rewind(&pool, &chat, Rewind::Regenerate(Some(&q2)))
                .await
                .expect("db"),
            None
        );
        assert!(!switch_branch(&pool, &other, &q2).await.expect("db"));
        assert_eq!(said(&pool, &chat).await.len(), 7);
    }

    #[tokio::test]
    async fn undo_takes_back_the_last_exchange_and_keeps_it_as_a_version() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "q1").await.expect("chat");
        for (role, text) in [
            (Role::User, "q1"),
            (Role::Assistant, "a1"),
            (Role::User, "q2"),
            (Role::Assistant, "a2"),
        ] {
            record_in_chat(&pool, &chat, role, text)
                .await
                .expect("record")
                .expect("chat");
        }
        let last_question = branch(&pool, &chat, 100).await.expect("branch")[2]
            .id
            .clone();
        assert!(
            branch_ids(&pool, &chat)
                .await
                .expect("db")
                .contains(&last_question)
        );
        assert_eq!(undo(&pool, &chat).await.expect("db").as_deref(), Some("q2"));
        assert!(
            !branch_ids(&pool, &chat)
                .await
                .expect("db")
                .contains(&last_question),
            "taken back"
        );
        assert_eq!(said(&pool, &chat).await, ["q1", "a1"]);
        let info = chat_info(&pool, &chat).await.expect("db").expect("chat");
        assert_eq!((info.title.as_str(), info.turns), ("q1", 2));

        // The next message follows a1, beside the one taken back.
        record_in_chat(&pool, &chat, Role::User, "q3")
            .await
            .expect("record")
            .expect("chat");
        assert_eq!(said(&pool, &chat).await, ["q1", "a1", "q3"]);
        assert_eq!(versions(&pool, &chat).await, [1, 1, 2]);

        assert_eq!(undo(&pool, &chat).await.expect("db").as_deref(), Some("q3"));
        assert_eq!(undo(&pool, &chat).await.expect("db").as_deref(), Some("q1"));
        assert!(said(&pool, &chat).await.is_empty());
        assert_eq!(undo(&pool, &chat).await.expect("db"), None, "nothing left");
        assert_eq!(undo(&pool, "no-such-chat").await.expect("db"), None);
    }

    #[tokio::test]
    async fn a_chat_keeps_its_own_model_until_cleared() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "").await.expect("chat");
        let info = chat_info(&pool, &chat).await.expect("db").expect("chat");
        assert_eq!((info.model, info.turns, info.title.as_str()), (None, 0, ""));
        assert!(
            set_chat_model(&pool, &chat, Some("deepseek:deepseek-chat"))
                .await
                .expect("db")
        );
        let info = chat_info(&pool, &chat).await.expect("db").expect("chat");
        assert_eq!(info.model.as_deref(), Some("deepseek:deepseek-chat"));
        assert_eq!(
            chat_model(&pool, &chat).await.expect("db").as_deref(),
            Some("deepseek:deepseek-chat")
        );
        assert!(
            set_chat_thinking(&pool, &chat, Some("high"))
                .await
                .expect("db")
        );
        assert_eq!(
            chat_thinking(&pool, &chat).await.expect("db").as_deref(),
            Some("high")
        );
        assert_eq!(
            chat_info(&pool, &chat)
                .await
                .expect("db")
                .expect("chat")
                .thinking
                .as_deref(),
            Some("high")
        );
        assert!(set_chat_thinking(&pool, &chat, None).await.expect("db"));
        assert_eq!(chat_thinking(&pool, &chat).await.expect("db"), None);
        assert!(set_chat_model(&pool, &chat, None).await.expect("db"));
        assert_eq!(
            chat_info(&pool, &chat)
                .await
                .expect("db")
                .expect("chat")
                .model,
            None
        );
        assert!(
            !set_chat_model(&pool, "no-such-chat", None)
                .await
                .expect("db")
        );
        // A chat made empty takes its title from its first message.
        record_in_chat(&pool, &chat, Role::User, "hello")
            .await
            .expect("record")
            .expect("chat");
        let again = chat_for(&pool, "s", None, "hello").await.expect("chat");
        assert_eq!(again, chat);
        assert_eq!(
            chat_info(&pool, &chat)
                .await
                .expect("db")
                .expect("chat")
                .title,
            "hello"
        );
        // A model's title replaces the provisional one, not the user's.
        assert!(
            retitle(&pool, &chat, "hello", "Greeting")
                .await
                .expect("db")
        );
        assert!(
            !retitle(&pool, &chat, "hello", "Other").await.expect("db"),
            "no longer provisional"
        );
        assert!(
            !retitle(&pool, &chat, "Greeting", "  ").await.expect("db"),
            "empty"
        );
        assert!(rename_chat(&pool, "s", &chat, "Mine").await.expect("db"));
        assert!(
            !retitle(&pool, &chat, "Greeting", "Late").await.expect("db"),
            "renamed"
        );
    }

    #[tokio::test]
    async fn regenerating_passes_over_task_results() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "q").await.expect("chat");
        let q = record_in_chat(&pool, &chat, Role::User, "q")
            .await
            .expect("db")
            .expect("chat");
        let a = record_reply(&pool, &chat, &q, "a")
            .await
            .expect("db")
            .expect("chat");
        // A scheduled task's result after the reply.
        record_in_chat(&pool, &chat, Role::Assistant, "task result")
            .await
            .expect("db");
        let to = rewind(&pool, &chat, Rewind::Regenerate(None))
            .await
            .expect("db");
        assert_eq!(
            to.as_deref(),
            Some(q.as_str()),
            "the last user message is answered again"
        );
        let to = rewind(&pool, &chat, Rewind::Regenerate(Some(&a)))
            .await
            .expect("db");
        assert_eq!(to.as_deref(), Some(q.as_str()));
        // A chat with no user turn has nothing to answer, and stays as it is.
        let empty = chat_for(&pool, "t", None, "x").await.expect("chat");
        record_in_chat(&pool, &empty, Role::Assistant, "only a result")
            .await
            .expect("db");
        assert_eq!(
            rewind(&pool, &empty, Rewind::Regenerate(None))
                .await
                .expect("db"),
            None
        );
        assert_eq!(said(&pool, &empty).await, ["only a result"]);
    }

    #[tokio::test]
    async fn editing_the_first_message_starts_a_new_root() {
        let pool = connect_in_memory().await.expect("connect");
        let chat = chat_for(&pool, "s", None, "hi").await.expect("chat");
        let first = record_in_chat(&pool, &chat, Role::User, "hi")
            .await
            .expect("db")
            .expect("chat");
        record_reply(&pool, &chat, &first, "hello")
            .await
            .expect("db");
        let hey = rewind(
            &pool,
            &chat,
            Rewind::Edit {
                turn: &first,
                text: "hey",
            },
        )
        .await
        .expect("db")
        .expect("edited");
        assert_eq!(said(&pool, &chat).await, ["hey"]);
        assert_eq!(versions(&pool, &chat).await, [2]);
        // A user turn with no reply yet is answered.
        let to = rewind(&pool, &chat, Rewind::Regenerate(None))
            .await
            .expect("db");
        assert_eq!(to, Some(hey));
    }

    #[tokio::test]
    async fn record_and_recent_chronological() {
        let pool = connect_in_memory().await.expect("connect");
        for (role, content) in [
            (Role::User, "hi"),
            (Role::Assistant, "hello"),
            (Role::User, "what's 2+2?"),
            (Role::Assistant, "4"),
        ] {
            record(&pool, "ch1", role, content).await.expect("record");
        }
        let recent_turns = recent(&pool, "ch1", 10).await.expect("recent");
        let contents: Vec<&str> = recent_turns.iter().map(|t| t.content.as_str()).collect();
        assert_eq!(contents, vec!["hi", "hello", "what's 2+2?", "4"]);
    }

    #[tokio::test]
    async fn recent_respects_channel_isolation() {
        let pool = connect_in_memory().await.expect("connect");
        record(&pool, "alpha", Role::User, "alpha-1")
            .await
            .expect("rec");
        record(&pool, "beta", Role::User, "beta-1")
            .await
            .expect("rec");
        let alpha = recent(&pool, "alpha", 10).await.expect("recent");
        assert_eq!(alpha.len(), 1);
        assert_eq!(alpha[0].content, "alpha-1");
    }

    async fn say(pool: &SqlitePool, scope: &str, chat: &str, role: Role, text: &str) -> String {
        chat_for(pool, scope, Some(chat), text).await.expect("chat");
        record_in_chat(pool, chat, role, text)
            .await
            .expect("record")
            .expect("chat exists")
    }

    fn chat(n: u32) -> String {
        format!("00000000-0000-4000-8000-{n:012}")
    }

    fn contents(hits: &[ChatTurn]) -> Vec<&str> {
        hits.iter().map(|h| h.content.as_str()).collect()
    }

    #[tokio::test]
    async fn search_finds_words_inside_chinese_and_english_text() {
        let pool = connect_in_memory().await.expect("connect");
        say(&pool, "me", &chat(1), Role::User, "我最喜欢的颜色是青绿色").await;
        say(
            &pool,
            "me",
            &chat(1),
            Role::Assistant,
            "Noted: teal is your favourite colour",
        )
        .await;
        say(&pool, "me", &chat(2), Role::User, "the quick brown fox").await;

        let two = search_chats(&pool, "me", false, "颜色", Terms::All, 10)
            .await
            .expect("search");
        assert_eq!(contents(&two), vec!["我最喜欢的颜色是青绿色"]);
        let three = search_chats(&pool, "me", false, "青绿色", Terms::All, 10)
            .await
            .expect("search");
        assert_eq!(contents(&three), vec!["我最喜欢的颜色是青绿色"]);
        let words = search_chats(&pool, "me", false, "Teal colour", Terms::All, 10)
            .await
            .expect("search");
        assert_eq!(
            contents(&words),
            vec!["Noted: teal is your favourite colour"]
        );
        assert_eq!(words[0].chat, chat(1));
        assert_eq!(words[0].title, "我最喜欢的颜色是青绿色");
        let mixed = search_chats(&pool, "me", false, "fox 色", Terms::All, 10)
            .await
            .expect("search");
        assert!(mixed.is_empty(), "every term must match: {mixed:?}");
        let wild = search_chats(&pool, "me", false, "%", Terms::All, 10)
            .await
            .expect("search");
        assert!(wild.is_empty(), "LIKE wildcards are literal: {wild:?}");
    }

    #[tokio::test]
    async fn an_agent_s_search_finds_turns_with_any_term_the_best_first() {
        let pool = connect_in_memory().await.expect("connect");
        say(
            &pool,
            "me",
            &chat(1),
            Role::User,
            "Saltmarsh runs on a Raspberry Pi 5 in our office closet",
        )
        .await;
        say(
            &pool,
            "me",
            &chat(1),
            Role::User,
            "where is the printer? the one by the door",
        )
        .await;
        say(
            &pool,
            "me",
            &chat(1),
            Role::User,
            "ship it, the description is fine",
        )
        .await;
        say(&pool, "me", &chat(1), Role::User, "the server room is cold").await;
        say(
            &pool,
            "me",
            &chat(1),
            Role::User,
            "restart the server tonight",
        )
        .await;
        // "server" is a common word here, "Saltmarsh" a rare one.
        say(&pool, "me", &chat(3), Role::User, "the server is down").await;
        say(&pool, "me", &chat(3), Role::User, "server logs are full").await;
        say(
            &pool,
            "me",
            &chat(2),
            Role::User,
            "我 12 月 9 号到 12 号要去鹿特丹出差",
        )
        .await;
        say(&pool, "me", &chat(2), Role::User, "周五要发周报").await;
        say(&pool, "me", &chat(2), Role::User, "服务器在办公室的柜子里").await;
        say(&pool, "me", &chat(2), Role::User, "我在家").await;

        let query = "Where is the Saltmarsh server physically located?";
        let all = search_chats(&pool, "me", false, query, Terms::All, 10)
            .await
            .expect("search");
        assert!(all.is_empty(), "no turn has every word: {all:?}");
        let any = search_chats(&pool, "me", false, query, Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(
            any.first().map(|t| t.content.as_str()),
            Some("Saltmarsh runs on a Raspberry Pi 5 in our office closet"),
            "the rarer word first: {:?}",
            contents(&any)
        );
        assert_eq!(
            any.len(),
            5,
            "no turn for the little words alone: {:?}",
            contents(&any)
        );
        // A two-letter Latin word is looked for as a whole word: "IP" is
        // not found in "ship".
        let ip = search_chats(&pool, "me", false, "Saltmarsh IP", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(
            contents(&ip),
            vec!["Saltmarsh runs on a Raspberry Pi 5 in our office closet"]
        );
        // More of the terms first, short (Chinese) ones counted with long.
        let trip = search_chats(&pool, "me", false, "出差 周报 鹿特丹", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(
            contents(&trip),
            vec!["我 12 月 9 号到 12 号要去鹿特丹出差", "周五要发周报"]
        );
        let where_server = search_chats(&pool, "me", false, "服务器 在 哪里", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(contents(&where_server), vec!["服务器在办公室的柜子里"]);
        // Little words alone: every one of them, as a search box would.
        let little_only = search_chats(&pool, "me", false, "where is it", Terms::Any, 10)
            .await
            .expect("search");
        assert!(little_only.is_empty(), "{little_only:?}");
        // A number is a term: "12 月" finds the trip by its dates.
        let dates = search_chats(&pool, "me", false, "12 月 展会", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(
            dates.first().map(|t| t.content.as_str()),
            Some("我 12 月 9 号到 12 号要去鹿特丹出差")
        );
        let none = search_chats(&pool, "me", false, "zebracorn 斑马", Terms::Any, 10)
            .await
            .expect("search");
        assert!(none.is_empty(), "{none:?}");
        let wild = search_chats(&pool, "me", false, "a%b 50%_off", Terms::Any, 10)
            .await
            .expect("search");
        assert!(wild.is_empty(), "LIKE wildcards are literal: {wild:?}");
        let possessive = search_chats(&pool, "me", false, "Saltmarsh\u{2019}s IP?", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(
            contents(&possessive),
            vec!["Saltmarsh runs on a Raspberry Pi 5 in our office closet"]
        );
        // A question written without spaces, as memory is searched (issue
        // #431): by its pairs of characters, 出差 here; the turn with more
        // of them first.
        let sentence = search_chats(&pool, "me", false, "我12月那次出差去了哪里", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(
            sentence.first().map(|t| t.content.as_str()),
            Some("我 12 月 9 号到 12 号要去鹿特丹出差"),
            "{:?}",
            contents(&sentence)
        );
        let kept = search_chats(&pool, "me", false, "柜子里的服务器", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(contents(&kept), vec!["服务器在办公室的柜子里"]);
        // An excerpt is cut around what was looked for: the pairs too.
        let looked = looked_for("我12月那次出差去了哪里");
        assert!(looked.contains(&"出差".to_string()), "{looked:?}");
        assert_eq!(looked_for("where is it"), ["where", "is", "it"]);
    }

    /// A search of past chats for any word (issue #431): a short Latin word
    /// is a whole word, a pair with a particle is not looked for, and a
    /// search by words alone, as dreaming's, takes no pairs.
    #[tokio::test]
    async fn short_words_particles_and_pairs_in_a_search_of_past_chats() {
        let pool = connect_in_memory().await.expect("connect");
        for text in [
            "ship it today",
            "the IP is 10.0.0.5",
            "今天的天气很好",
            "服务很好",
        ] {
            say(&pool, "me", &chat(1), Role::User, text).await;
        }
        let ip = search_chats(&pool, "me", false, "IP", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(contents(&ip), vec!["the IP is 10.0.0.5"]);
        // 天的 is in 今天的天气很好, but a pair with 的 says nothing.
        let particles = search_chats(&pool, "me", false, "明天的会议改到下午了吗", Terms::Any, 10)
            .await
            .expect("search");
        assert!(particles.is_empty(), "{:?}", contents(&particles));
        let pairs = search_chats(&pool, "me", false, "服务器在办公室", Terms::Any, 10)
            .await
            .expect("search");
        assert_eq!(contents(&pairs), vec!["服务很好"], "by the pair 服务");
        let words = search_chats(&pool, "me", false, "服务器在办公室", Terms::Words, 10)
            .await
            .expect("search");
        assert!(words.is_empty(), "{:?}", contents(&words));
    }

    #[test]
    fn a_question_s_little_words_and_punctuation_are_left_out() {
        assert_eq!(
            query_terms("Where's the Saltmarsh server, physically?", Terms::Any),
            (
                vec![
                    "Saltmarsh".to_string(),
                    "server".into(),
                    "physically".into()
                ],
                Terms::Any
            )
        );
        assert_eq!(
            query_terms("it’s IP 5 我在哪里", Terms::Any).1,
            Terms::Any,
            "我在哪里 is one word"
        );
        assert_eq!(
            query_terms("can't I? won't it", Terms::Any).1,
            Terms::All,
            "can't and won't are little words"
        );
        assert_eq!(
            query_terms("12 月 IP", Terms::Any).0,
            vec!["12".to_string(), "月".into()],
            "a number is a term, a two-letter word is not"
        );
        assert_eq!(
            query_terms("where is it?", Terms::Any),
            (
                vec!["where".to_string(), "is".into(), "it".into()],
                Terms::All
            )
        );
        assert_eq!(
            query_terms("Saltmarsh? server", Terms::All).0,
            vec!["Saltmarsh?".to_string(), "server".into()],
            "a search box's words are as typed"
        );
    }

    #[tokio::test]
    async fn an_any_search_matches_the_index_once() {
        let pool = connect_in_memory().await.expect("connect");
        // A longer word, matched in the index, and a shorter one.
        let keywords = Keywords::of("server 出差", 1).expect("terms");
        let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {}",
            any_sql(&keywords)
        )))
        .bind("\"server\"")
        .bind("me")
        .bind(false)
        .bind("%出差%")
        .bind("%server%")
        .bind("%出差%")
        .bind(10)
        .fetch_all(&pool)
        .await
        .expect("plan");
        let steps: Vec<&str> = plan.iter().map(|(_, _, _, s)| s.as_str()).collect();
        assert!(
            steps.iter().any(|s| s.starts_with("MATERIALIZE")),
            "{steps:?}"
        );
        assert!(
            !steps
                .iter()
                .any(|s| s.contains("conversations_fts") && s.contains("LEFT-JOIN")),
            "the index is not matched per turn: {steps:?}"
        );
    }

    #[tokio::test]
    async fn chats_are_found_by_their_titles_in_their_scope() {
        let pool = connect_in_memory().await.expect("connect");
        let budget = chat_for(&pool, "s", None, "q").await.expect("chat");
        let first = record_in_chat(&pool, &budget, Role::User, "q")
            .await
            .expect("record")
            .expect("chat");
        record_in_chat(&pool, &budget, Role::Assistant, "a")
            .await
            .expect("record");
        assert!(
            rename_chat(&pool, "s", &budget, "March budget 三月预算")
                .await
                .expect("db")
        );
        leave_active(&pool, "s").await.expect("leave");
        let other = chat_for(&pool, "s", None, "Trip to Kyoto")
            .await
            .expect("chat");
        let theirs = chat_for(&pool, "t", None, "My budget").await.expect("chat");
        let found = chats_titled(&pool, "s", false, "BUDGET", 10)
            .await
            .expect("db");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, budget);
        assert_eq!(found[0].first_turn.as_deref(), Some(first.as_str()));
        let found = chats_titled(&pool, "s", false, "预算 march", 10)
            .await
            .expect("db");
        assert_eq!(
            found.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            [budget.as_str()]
        );
        let found = chats_titled(&pool, "s", false, "kyoto", 10)
            .await
            .expect("db");
        assert_eq!(
            found.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            [other.as_str()]
        );
        assert_eq!(found[0].first_turn, None, "no message yet");
        assert!(
            chats_titled(&pool, "s", false, "%", 10)
                .await
                .expect("db")
                .is_empty()
        );
        assert!(
            chats_titled(&pool, "s", false, "  ", 10)
                .await
                .expect("db")
                .is_empty()
        );
        let mine = chats_titled(&pool, "t", false, "budget", 10)
            .await
            .expect("db");
        assert_eq!(
            mine.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            [theirs.as_str()]
        );
    }

    #[tokio::test]
    async fn search_stays_in_the_scope_and_skips_runs_outside_chats() {
        let pool = connect_in_memory().await.expect("connect");
        say(
            &pool,
            "alice",
            &chat(3),
            Role::User,
            "my salary is confidential",
        )
        .await;
        say(
            &pool,
            "bob",
            &chat(4),
            Role::User,
            "what is the salary band",
        )
        .await;
        record(&pool, "cron:job", Role::User, "salary report task")
            .await
            .expect("record");
        let hits = search_chats(&pool, "bob", false, "salary", Terms::All, 10)
            .await
            .expect("search");
        assert_eq!(contents(&hits), vec!["what is the salary band"]);
        // The owner's search covers every scope they wrote from (issue
        // #218), and no other: alice is not the owner.
        note_owner_scope(&pool, "bob").await.expect("note");
        note_owner_scope(&pool, "tg:bob").await.expect("note");
        note_owner_scope(&pool, "bob").await.expect("again");
        say(
            &pool,
            "tg:bob",
            &chat(5),
            Role::User,
            "my salary on Telegram",
        )
        .await;
        let found = search_chats(&pool, "bob", true, "salary", Terms::All, 10)
            .await
            .expect("search");
        let mut owners = contents(&found);
        owners.sort_unstable();
        assert_eq!(
            owners,
            vec!["my salary on Telegram", "what is the salary band"]
        );
        let theirs = search_chats(&pool, "bob", false, "salary", Terms::All, 10)
            .await
            .expect("search");
        assert_eq!(contents(&theirs), vec!["what is the salary band"]);
        let titled = chats_titled(&pool, "bob", true, "x", 10)
            .await
            .expect("titled");
        assert!(titled.iter().all(|c| c.id != chat(3)));
        // A task scheduled in a chat is the owner's when its scope is.
        assert!(chat_of_owner(&pool, &chat(5)).await.expect("db"));
        assert!(!chat_of_owner(&pool, &chat(3)).await.expect("db"));
        assert!(!chat_of_owner(&pool, "no such chat").await.expect("db"));
    }

    #[tokio::test]
    async fn a_long_chat_folds_its_oldest_turns_into_a_summary() {
        let pool = connect_in_memory().await.expect("connect");
        let c = chat(6);
        let mut ids = Vec::new();
        for n in 1..=5 {
            let role = if n % 2 == 1 {
                Role::User
            } else {
                Role::Assistant
            };
            ids.push(say(&pool, "me", &c, role, &format!("t{n}")).await);
        }
        let ctx = context(&pool, &c, 4, 2).await.expect("context");
        assert_eq!(ctx.turns.len(), 5);
        assert!(ctx.summary.is_none());
        assert!(
            summary_due(&pool, &c, 4, 2, 10)
                .await
                .expect("due")
                .is_none()
        );

        ids.push(say(&pool, "me", &c, Role::Assistant, "t6").await);
        let due = summary_due(&pool, &c, 4, 2, 10)
            .await
            .expect("due")
            .expect("due now");
        assert_eq!(
            due.turns
                .iter()
                .map(|t| t.content.as_str())
                .collect::<Vec<_>>(),
            ["t1", "t2"]
        );
        assert_eq!(due.through, ids[1]);
        assert!(due.previous.is_none());
        assert!(
            save_summary(&pool, &c, &due.through, "S1")
                .await
                .expect("save")
        );

        let ctx = context(&pool, &c, 4, 2).await.expect("context");
        assert_eq!(ctx.summary.as_deref(), Some("S1"));
        assert_eq!(
            ctx.turns
                .iter()
                .map(|t| t.content.as_str())
                .collect::<Vec<_>>(),
            ["t3", "t4", "t5", "t6"]
        );
        assert!(
            summary_due(&pool, &c, 4, 2, 10)
                .await
                .expect("due")
                .is_none()
        );

        for n in 7..=8 {
            say(&pool, "me", &c, Role::User, &format!("t{n}")).await;
        }
        let due = summary_due(&pool, &c, 4, 2, 10)
            .await
            .expect("due")
            .expect("due again");
        assert_eq!(due.previous.as_deref(), Some("S1"));
        assert_eq!(
            due.turns
                .iter()
                .map(|t| t.content.as_str())
                .collect::<Vec<_>>(),
            ["t3", "t4"]
        );

        // Everything since the summary is folded, not only the newest
        // window + batch: one turn more and the oldest is still in.
        say(&pool, "me", &c, Role::Assistant, "t9").await;
        let due = summary_due(&pool, &c, 4, 2, 10)
            .await
            .expect("due")
            .expect("due");
        assert_eq!(
            due.turns
                .iter()
                .map(|t| t.content.as_str())
                .collect::<Vec<_>>(),
            ["t3", "t4", "t5"]
        );
        let due = summary_due(&pool, &c, 4, 2, 2)
            .await
            .expect("due")
            .expect("due");
        assert_eq!(
            due.turns
                .iter()
                .map(|t| t.content.as_str())
                .collect::<Vec<_>>(),
            ["t3", "t4"]
        );

        // A summarised head (a reply to it regenerated) still gives its turns.
        let head: (String,) = sqlx::query_as("SELECT head FROM chats WHERE id = ?1")
            .bind(&c)
            .fetch_one(&pool)
            .await
            .expect("head");
        assert!(
            save_summary(&pool, &c, &head.0, "at head")
                .await
                .expect("save")
        );
        let ctx = context(&pool, &c, 4, 2).await.expect("context");
        assert_eq!(ctx.summary.as_deref(), Some("S1"));
        assert_eq!(ctx.turns.last().map(|t| t.content.as_str()), Some("t9"));
        sqlx::query("DELETE FROM chat_summaries WHERE summary = 'at head'")
            .execute(&pool)
            .await
            .expect("cleanup");

        // Past the reach of the window, the nearest older summary is used.
        let ctx = context(&pool, &c, 1, 1).await.expect("context");
        assert_eq!(ctx.summary.as_deref(), Some("S1"));
        assert_eq!(ctx.turns.len(), 2);
        assert_eq!(ctx.turns.last().map(|t| t.content.as_str()), Some("t9"));

        // An edit of the first message starts a branch the summary is not on.
        rewind(
            &pool,
            &c,
            Rewind::Edit {
                turn: &ids[0],
                text: "t1 again",
            },
        )
        .await
        .expect("rewind")
        .expect("edited");
        let ctx = context(&pool, &c, 4, 2).await.expect("context");
        assert!(ctx.summary.is_none());
        assert_eq!(ctx.turns.len(), 1);

        assert!(delete_chat(&pool, "me", &c).await.expect("delete"));
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chat_summaries")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(left, 0);
        assert!(
            !save_summary(&pool, &c, &ids[1], "late")
                .await
                .expect("save")
        );
    }

    #[tokio::test]
    async fn around_follows_the_branch_of_the_turn() {
        let pool = connect_in_memory().await.expect("connect");
        let c = chat(5);
        let q1 = say(&pool, "me", &c, Role::User, "q1").await;
        say(&pool, "me", &c, Role::Assistant, "a1").await;
        let q2 = say(&pool, "me", &c, Role::User, "q2").await;
        say(&pool, "me", &c, Role::Assistant, "a2").await;
        // q2 edited: the newer version is on another branch.
        rewind(
            &pool,
            &c,
            Rewind::Edit {
                turn: &q2,
                text: "q2 edited",
            },
        )
        .await
        .expect("rewind")
        .expect("edited");
        record_reply(&pool, &c, &q1, "unrelated reply")
            .await
            .expect("reply");

        let turns = around(&pool, "me", false, &q2, 1)
            .await
            .expect("around")
            .expect("found");
        assert_eq!(
            turns.iter().map(|t| t.content.as_str()).collect::<Vec<_>>(),
            vec!["a1", "q2", "a2"]
        );
        assert!(
            around(&pool, "other", false, &q2, 1)
                .await
                .expect("around")
                .is_none()
        );
    }
}
