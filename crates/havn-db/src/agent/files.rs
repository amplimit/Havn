//! What replies changed in the workspace, and the contents to put back
//! (issue #441). Kept here because the agent's tools cannot reach its
//! database; see `0029_files.sql` for how.

use std::fmt;
use std::str::FromStr;

use sqlx::{SqliteConnection, SqlitePool};

use crate::Result;

/// A file of the workspace, as it was at some moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Absent,
    /// Its content is kept under `hash`.
    Kept {
        mode: u32,
        hash: String,
    },
    /// It was seen, and its content is not kept.
    Unkept {
        stamp: String,
    },
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent => f.write_str("absent"),
            Self::Kept { mode, hash } => write!(f, "kept:{mode:o}:{hash}"),
            Self::Unkept { stamp } => write!(f, "unkept:{stamp}"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[error("not a file's state")]
pub struct NotAState;

impl FromStr for State {
    type Err = NotAState;

    fn from_str(s: &str) -> std::result::Result<Self, NotAState> {
        if s == "absent" {
            return Ok(Self::Absent);
        }
        if let Some(stamp) = s.strip_prefix("unkept:") {
            return Ok(Self::Unkept {
                stamp: stamp.into(),
            });
        }
        let (mode, hash) = s
            .strip_prefix("kept:")
            .and_then(|rest| rest.split_once(':'))
            .ok_or(NotAState)?;
        if hash.len() != 64 {
            return Err(NotAState);
        }
        Ok(Self::Kept {
            mode: u32::from_str_radix(mode, 8).map_err(|_| NotAState)?,
            hash: hash.into(),
        })
    }
}

/// Why a change may not be that of the turn it is laid on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Doubt {
    /// Something else was at work meanwhile.
    Others,
    /// It is older than the turn: moved here from where nothing is
    /// followed, perhaps.
    Moved,
}

impl Doubt {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Others => "others",
            Self::Moved => "moved",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "moved" => Self::Moved,
            _ => Self::Others,
        }
    }
}

/// What changed at one path: what was there, and what is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub before: State,
    pub after: State,
    pub doubt: Option<Doubt>,
}

/// A file as it was last looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Looked {
    pub stamp: String,
    pub state: State,
    /// What its content takes, as kept.
    pub size: u64,
}

/// The workspace as it was last looked at, by path.
pub async fn states(pool: &SqlitePool) -> Result<Vec<(String, Looked)>> {
    let rows: Vec<(String, String, String, i64)> =
        sqlx::query_as("SELECT path, stamp, state, size FROM file_states")
            .fetch_all(pool)
            .await?;
    // A state this release does not know is looked at anew.
    Ok(rows
        .into_iter()
        .filter_map(|(path, stamp, state, size)| {
            let state = state.parse().ok()?;
            let size = u64::try_from(size).unwrap_or(0);
            Some((path, Looked { stamp, state, size }))
        })
        .collect())
}

/// Note `path` as it was looked at; `None` when it is gone.
pub async fn set_state(
    db: &mut SqliteConnection,
    path: &str,
    looked: Option<&Looked>,
) -> Result<()> {
    let Some(looked) = looked else {
        sqlx::query("DELETE FROM file_states WHERE path = ?1")
            .bind(path)
            .execute(db)
            .await?;
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO file_states (path, stamp, state, size) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(path) DO UPDATE SET \
           stamp = excluded.stamp, state = excluded.state, size = excluded.size",
    )
    .bind(path)
    .bind(&looked.stamp)
    .bind(looked.state.to_string())
    .bind(i64::try_from(looked.size).unwrap_or(i64::MAX))
    .execute(db)
    .await?;
    Ok(())
}

/// Bytes the contents take.
pub async fn bytes_kept(pool: &SqlitePool) -> Result<u64> {
    let sum: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(LENGTH(data)), 0) FROM file_contents")
        .fetch_one(pool)
        .await?;
    Ok(u64::try_from(sum).unwrap_or(0))
}

pub async fn has_content(db: &mut SqliteConnection, hash: &str) -> Result<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM file_contents WHERE hash = ?1)")
            .bind(hash)
            .fetch_one(db)
            .await?,
    )
}

pub async fn keep_content(db: &mut SqliteConnection, hash: &str, data: &[u8]) -> Result<()> {
    sqlx::query("INSERT INTO file_contents (hash, data) VALUES (?1, ?2) ON CONFLICT DO NOTHING")
        .bind(hash)
        .bind(data)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn content(pool: &SqlitePool, hash: &str) -> Result<Option<Vec<u8>>> {
    Ok(
        sqlx::query_scalar("SELECT data FROM file_contents WHERE hash = ?1")
            .bind(hash)
            .fetch_optional(pool)
            .await?,
    )
}

/// Record what reply (or restore) `turn` of `chat` changed.
pub async fn record(pool: &SqlitePool, chat: &str, turn: &str, changes: &[Change]) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // One time for all: they are forgotten together.
    let at: String = sqlx::query_scalar("SELECT strftime('%Y-%m-%dT%H:%M:%fZ', 'now')")
        .fetch_one(&mut *tx)
        .await?;
    for c in changes {
        sqlx::query(
            "INSERT INTO file_changes (turn, chat, path, before, after, doubt, at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind(turn)
        .bind(chat)
        .bind(&c.path)
        .bind(c.before.to_string())
        .bind(c.after.to_string())
        .bind(c.doubt.map(Doubt::as_str))
        .bind(&at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// What reply (or restore) `turn` of `chat` changed.
pub async fn changes_of(pool: &SqlitePool, chat: &str, turn: &str) -> Result<Vec<Change>> {
    let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT path, before, after, doubt FROM file_changes \
         WHERE chat = ?1 AND turn = ?2 ORDER BY id",
    )
    .bind(chat)
    .bind(turn)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(path, before, after, doubt)| {
            Some(Change {
                path,
                before: before.parse().ok()?,
                after: after.parse().ok()?,
                doubt: doubt.as_deref().map(Doubt::parse),
            })
        })
        .collect())
}

/// Forget what `turn` of `chat` changed, but at the paths `but`.
pub async fn forget(pool: &SqlitePool, chat: &str, turn: &str, but: &[String]) -> Result<()> {
    sqlx::query(
        "DELETE FROM file_changes WHERE chat = ?1 AND turn = ?2 \
         AND path NOT IN (SELECT value FROM json_each(?3))",
    )
    .bind(chat)
    .bind(turn)
    .bind(serde_json::json!(but).to_string())
    .execute(pool)
    .await?;
    Ok(())
}

/// How the turn of a restore starts.
pub const RESTORE: &str = "restore:";

/// The restores of `chat` not undone, oldest first: each with when it was
/// made, and the paths.
pub async fn restores(pool: &SqlitePool, chat: &str) -> Result<Vec<(String, String, Vec<String>)>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT turn, MIN(at), json_group_array(path) FROM file_changes \
         WHERE chat = ?1 AND turn GLOB 'restore:*' GROUP BY turn ORDER BY MIN(id)",
    )
    .bind(chat)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, at, paths)| (id, at, serde_json::from_str(&paths).unwrap_or_default()))
        .collect())
}

/// Forget changes older than `days`, and the contents nothing needs: no
/// state, no change, and not `needed` by one not recorded yet.
pub async fn sweep(pool: &SqlitePool, days: u32, needed: &[String]) -> Result<()> {
    let until: Option<String> = sqlx::query_scalar(
        "SELECT MAX(at) FROM file_changes \
         WHERE at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?1)",
    )
    .bind(format!("-{days} days"))
    .fetch_one(pool)
    .await?;
    if let Some(until) = until {
        forget_until(pool, &until).await?;
    }
    sqlx::query(
        "DELETE FROM file_contents WHERE hash NOT IN ( \
             SELECT hash FROM file_states WHERE hash IS NOT NULL \
             UNION SELECT before_hash FROM file_changes WHERE before_hash IS NOT NULL \
             UNION SELECT after_hash FROM file_changes WHERE after_hash IS NOT NULL \
             UNION SELECT value FROM json_each(?1))",
    )
    .bind(serde_json::json!(needed).to_string())
    .execute(pool)
    .await?;
    Ok(())
}

/// Forget the oldest tenth of the changes, and all the same replies did;
/// whether there were any.
pub async fn forget_oldest(pool: &SqlitePool) -> Result<bool> {
    let until: Option<String> = sqlx::query_scalar(
        "SELECT at FROM file_changes ORDER BY at \
         LIMIT 1 OFFSET (SELECT COUNT(*) / 10 FROM file_changes)",
    )
    .fetch_optional(pool)
    .await?;
    if let Some(until) = &until {
        forget_until(pool, until).await?;
    }
    Ok(until.is_some())
}

/// Forget the changes recorded up to `until`, and note that they are.
async fn forget_until(pool: &SqlitePool, until: &str) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM file_changes WHERE at <= ?1")
        .bind(until)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE file_history SET since = MAX(since, ?1)")
        .bind(until)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Whether what one of the replies among `turns` changed may be forgotten.
pub async fn forgotten(pool: &SqlitePool, turns: &[String]) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM conversations c, file_history h \
         WHERE c.role = 'assistant' AND c.created_at <= h.since \
         AND c.id IN (SELECT value FROM json_each(?1)))",
    )
    .bind(serde_json::json!(turns).to_string())
    .fetch_one(pool)
    .await?)
}

/// The turns of chat `chat`'s branch from `turn` to its newest, oldest
/// first: what leaves the branch when it starts anew at `turn`. `None` when
/// `turn` is not on it.
pub async fn leaving(pool: &SqlitePool, chat: &str, turn: &str) -> Result<Option<Vec<String>>> {
    /// Turns back a branch is followed.
    const MAX_DEPTH: i64 = 10_000;
    let ids: Vec<(String,)> = sqlx::query_as(
        "WITH RECURSIVE path(id, parent_id, depth) AS ( \
             SELECT c.id, c.parent_id, 1 FROM conversations c JOIN chats h ON h.head = c.id \
             WHERE h.id = ?1 \
             UNION ALL \
             SELECT c.id, c.parent_id, p.depth + 1 FROM conversations c \
             JOIN path p ON c.id = p.parent_id WHERE p.depth < ?2 AND p.id != ?3 \
         ) \
         SELECT id FROM path ORDER BY depth DESC",
    )
    .bind(chat)
    .bind(MAX_DEPTH)
    .bind(turn)
    .fetch_all(pool)
    .await?;
    Ok((ids.first().is_some_and(|(id,)| id == turn))
        .then(|| ids.into_iter().map(|(id,)| id).collect()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::agent::connect_in_memory;

    fn kept(of: char) -> State {
        State::Kept {
            mode: 0o755,
            hash: of.to_string().repeat(64),
        }
    }

    #[test]
    fn a_state_reads_back_as_written() {
        for state in [
            State::Absent,
            kept('a'),
            State::Unkept {
                stamp: "1:2:3".into(),
            },
        ] {
            assert_eq!(state.to_string().parse::<State>().unwrap(), state);
        }
        for bad in ["", "kept:644:short", "kept:9:x", "other"] {
            assert!(bad.parse::<State>().is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn contents_stay_while_a_state_or_a_change_needs_them() {
        let pool = connect_in_memory().await.unwrap();
        let mut db = pool.acquire().await.unwrap();
        for c in ['a', 'b', 'c', 'd', 'e'] {
            keep_content(&mut db, &c.to_string().repeat(64), &[0, 1, 2])
                .await
                .unwrap();
        }
        let looked = Looked {
            stamp: "s".into(),
            state: kept('a'),
            size: 3,
        };
        set_state(&mut db, "now", Some(&looked)).await.unwrap();
        drop(db);
        let change = |before, after| Change {
            path: "f".into(),
            before,
            after,
            doubt: Some(Doubt::Moved),
        };
        record(&pool, "chat", "t1", &[change(kept('b'), kept('c'))])
            .await
            .unwrap();
        sweep(&pool, 30, &["e".repeat(64)]).await.unwrap();
        assert_eq!(bytes_kept(&pool).await.unwrap(), 12, "one is needed still");
        sweep(&pool, 30, &[]).await.unwrap();
        assert_eq!(bytes_kept(&pool).await.unwrap(), 9);
        assert!(
            content(&pool, &"d".repeat(64)).await.unwrap().is_none(),
            "nothing needs it"
        );
        assert_eq!(
            changes_of(&pool, "chat", "t1").await.unwrap(),
            [change(kept('b'), kept('c'))]
        );
        assert!(changes_of(&pool, "other", "t1").await.unwrap().is_empty());
        sqlx::query("UPDATE file_changes SET at = '2020-01-01T00:00:00.000Z'")
            .execute(&pool)
            .await
            .unwrap();
        sweep(&pool, 30, &[]).await.unwrap();
        assert_eq!(bytes_kept(&pool).await.unwrap(), 3);
        assert_eq!(states(&pool).await.unwrap(), [("now".into(), looked)]);

        // Restores are told apart from replies, and forgotten by path.
        let two = [change(kept('a'), State::Absent), {
            let mut c = change(State::Absent, kept('a'));
            c.path = "g".into();
            c
        }];
        record(&pool, "chat", "restore:1", &two).await.unwrap();
        record(&pool, "chat", "t2", &two).await.unwrap();
        let told = restores(&pool, "chat").await.unwrap();
        assert_eq!(told.len(), 1);
        assert_eq!((told[0].0.as_str(), told[0].2.len()), ("restore:1", 2));
        forget(&pool, "chat", "restore:1", &["g".into()])
            .await
            .unwrap();
        assert_eq!(restores(&pool, "chat").await.unwrap()[0].2, ["g"]);
        while forget_oldest(&pool).await.unwrap() {}
        assert!(restores(&pool, "chat").await.unwrap().is_empty());
    }
}
