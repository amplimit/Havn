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

/// What changed at one path: what was there, and what is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub before: State,
    pub after: State,
    /// Nothing else used its tools meanwhile.
    pub certain: bool,
}

/// The workspace as it was last looked at: path, stamp and state.
pub async fn states(pool: &SqlitePool) -> Result<Vec<(String, String, State)>> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT path, stamp, state FROM file_states")
            .fetch_all(pool)
            .await?;
    // A state this release does not know is looked at anew.
    Ok(rows
        .into_iter()
        .filter_map(|(path, stamp, state)| Some((path, stamp, state.parse().ok()?)))
        .collect())
}

pub async fn set_state(
    db: &mut SqliteConnection,
    path: &str,
    stamp: &str,
    state: &State,
) -> Result<()> {
    if *state == State::Absent {
        sqlx::query("DELETE FROM file_states WHERE path = ?1")
            .bind(path)
            .execute(db)
            .await?;
    } else {
        sqlx::query(
            "INSERT INTO file_states (path, stamp, state) VALUES (?1, ?2, ?3) \
             ON CONFLICT(path) DO UPDATE SET stamp = excluded.stamp, state = excluded.state",
        )
        .bind(path)
        .bind(stamp)
        .bind(state.to_string())
        .execute(db)
        .await?;
    }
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
    let mut tx = pool.begin().await?;
    for c in changes {
        sqlx::query(
            "INSERT INTO file_changes (turn, chat, path, before, after, certain) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(turn)
        .bind(chat)
        .bind(&c.path)
        .bind(c.before.to_string())
        .bind(c.after.to_string())
        .bind(i64::from(c.certain))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// What reply (or restore) `turn` of `chat` changed.
pub async fn changes_of(pool: &SqlitePool, chat: &str, turn: &str) -> Result<Vec<Change>> {
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT path, before, after, certain FROM file_changes \
         WHERE chat = ?1 AND turn = ?2 ORDER BY id",
    )
    .bind(chat)
    .bind(turn)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(path, before, after, certain)| {
            Some(Change {
                path,
                before: before.parse().ok()?,
                after: after.parse().ok()?,
                certain: certain != 0,
            })
        })
        .collect())
}

/// Forget what `turn` of `chat` changed.
pub async fn forget(pool: &SqlitePool, chat: &str, turn: &str) -> Result<()> {
    sqlx::query("DELETE FROM file_changes WHERE chat = ?1 AND turn = ?2")
        .bind(chat)
        .bind(turn)
        .execute(pool)
        .await?;
    Ok(())
}

/// Forget changes older than `days`, and the contents nothing needs.
pub async fn sweep(pool: &SqlitePool, days: u32) -> Result<()> {
    sqlx::query("DELETE FROM file_changes WHERE at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?1)")
        .bind(format!("-{days} days"))
        .execute(pool)
        .await?;
    sqlx::query(
        "DELETE FROM file_contents WHERE hash NOT IN ( \
             SELECT hash FROM file_states WHERE hash IS NOT NULL \
             UNION SELECT before_hash FROM file_changes WHERE before_hash IS NOT NULL \
             UNION SELECT after_hash FROM file_changes WHERE after_hash IS NOT NULL)",
    )
    .execute(pool)
    .await?;
    Ok(())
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
        for c in ['a', 'b', 'c', 'd'] {
            keep_content(&mut db, &c.to_string().repeat(64), &[0, 1, 2])
                .await
                .unwrap();
        }
        set_state(&mut db, "now", "s", &kept('a')).await.unwrap();
        drop(db);
        let change = |before, after| Change {
            path: "f".into(),
            before,
            after,
            certain: true,
        };
        record(&pool, "chat", "t1", &[change(kept('b'), kept('c'))])
            .await
            .unwrap();
        sweep(&pool, 30).await.unwrap();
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
        sweep(&pool, 30).await.unwrap();
        assert_eq!(bytes_kept(&pool).await.unwrap(), 3);
        assert_eq!(states(&pool).await.unwrap().len(), 1);
    }
}
