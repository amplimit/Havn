//! Per-agent `SQLite` — one file per agent at `<workspace>/agent.db`.
//!
//! Schema is independent from the gateway database: conversations, curated
//! memory, and a skill index, each with FTS5 mirrors. Owned by the agent
//! runtime process; the gateway never opens these files directly (spec §5.2).

use std::path::Path;
use std::time::Duration;

use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};

use crate::{AGENT_MIGRATOR, DbError, Result};

pub mod conversations;
pub mod memory;
pub mod pages;
pub mod skills_index;

/// Open or create the per-agent `SQLite` at `path`, run all pending migrations,
/// and return a connected pool. Same pragmas as the gateway DB ([`crate::connect`]):
/// WAL journal, foreign keys ON, NORMAL sync, 5s busy timeout.
pub async fn connect<P: AsRef<Path>>(path: P) -> Result<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .synchronous(SqliteSynchronous::Normal);

    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(opts)
        .await?;

    AGENT_MIGRATOR.run(&pool).await.map_err(DbError::Migrate)?;
    Ok(pool)
}

/// In-memory pool for tests. Single connection so all queries see the same data.
#[doc(hidden)]
pub async fn connect_in_memory() -> Result<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .in_memory(true)
        .foreign_keys(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    AGENT_MIGRATOR.run(&pool).await.map_err(DbError::Migrate)?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    use crate::agent::conversations::escape_fts_query;
    use crate::agent::memory::{Kind, NewEntry, Source, VisibilityRule};

    async fn columns(pool: &SqlitePool, table: &str) -> Vec<String> {
        sqlx::query_scalar::<_, String>("SELECT name FROM pragma_table_info(?1)")
            .bind(table)
            .fetch_all(pool)
            .await
            .expect("table info")
    }

    /// An agent database from before keyword search only (issue #428), with
    /// vectors in the columns 0005 and 0006 added, migrates and is read.
    #[tokio::test]
    async fn a_database_with_vectors_migrates_and_is_read() {
        let opts = SqliteConnectOptions::new()
            .in_memory(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("pool");
        AGENT_MIGRATOR
            .run_to(24, &pool)
            .await
            .expect("migrate to 0024");

        memory::remember(
            &pool,
            NewEntry {
                key: "user.editor",
                value: "vim with custom keybindings",
                kind: Kind::Preference,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("remember");
        sqlx::query("UPDATE memory SET embedding = ?1, embedding_dim = 3")
            .bind(vec![0u8; 12])
            .execute(&pool)
            .await
            .expect("memory vector");
        sqlx::query(
            "INSERT INTO skills_index (id, name, description, body, embedding, embedding_dim) \
             VALUES ('s1', 'code-review', 'review a pull request', 'read the diff', ?1, 3)",
        )
        .bind(vec![0u8; 12])
        .execute(&pool)
        .await
        .expect("skill with vector");
        for table in ["memory", "skills_index"] {
            assert!(
                columns(&pool, table)
                    .await
                    .contains(&"embedding".to_string()),
                "{table}"
            );
        }

        AGENT_MIGRATOR.run(&pool).await.expect("migrate to the end");

        for table in ["memory", "skills_index"] {
            let left = columns(&pool, table).await;
            assert!(
                !left.iter().any(|c| c.starts_with("embedding")),
                "{table}: {left:?}"
            );
        }
        let entry = memory::get(&pool, "user.editor")
            .await
            .expect("get")
            .expect("entry kept");
        assert_eq!(entry.value, "vim with custom keybindings");
        let found = memory::search(&pool, &escape_fts_query("editor keybindings"), &[], 10)
            .await
            .expect("memory search");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "user.editor");
        let skills = skills_index::search(&pool, &escape_fts_query("review"), 3)
            .await
            .expect("skills search");
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "code-review");

        // The tables were rewritten: their search indexes still follow what
        // is written after, old words gone and new ones found.
        memory::remember(
            &pool,
            NewEntry {
                key: "user.editor",
                value: "helix with default keys",
                kind: Kind::Preference,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("remember again");
        let search = |q: &'static str| {
            let pool = pool.clone();
            async move {
                memory::search(&pool, &escape_fts_query(q), &[], 10)
                    .await
                    .expect("memory search")
            }
        };
        assert_eq!(search("helix").await.len(), 1);
        assert!(search("keybindings").await.is_empty());
        assert!(memory::forget(&pool, "user.editor").await.expect("forget"));
        assert!(search("helix").await.is_empty());
        sqlx::query("UPDATE skills_index SET body = 'run the linter' WHERE id = 's1'")
            .execute(&pool)
            .await
            .expect("skill rewritten");
        let skill = |q: &'static str| {
            let pool = pool.clone();
            async move {
                skills_index::search(&pool, &escape_fts_query(q), 3)
                    .await
                    .expect("skills search")
            }
        };
        assert_eq!(skill("linter").await.len(), 1);
        assert!(skill("diff").await.is_empty());
    }
}
