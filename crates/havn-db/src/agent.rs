//! Per-agent `SQLite` — one file per agent, `agent.db`, in a directory of
//! its own beside the agent's workspace, out of its tools' reach.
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
pub mod files;
pub mod memory;
pub mod pages;
pub mod skills_index;

/// Connections to an agent's database, all opened by [`connect`].
pub const CONNECTIONS: u32 = 4;

/// Open or create the per-agent `SQLite` at `path`, run all pending migrations,
/// and return a connected pool. Same pragmas as the gateway DB ([`crate::connect`]):
/// WAL journal, foreign keys ON, NORMAL sync, 5s busy timeout; temporary
/// tables and indexes in memory, not in files beside the tools' in `/tmp`.
///
/// Every connection ([`CONNECTIONS`]) is opened here and none is retired
/// for age or idleness. Each runs on a thread of its own, started by the
/// one that awaits this, and `SQLite` does all its file I/O there: once it
/// returns, the runtime may confine every other thread away from the
/// database's directory, and the database is still read and written.
pub async fn connect<P: AsRef<Path>>(path: P) -> Result<SqlitePool> {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .foreign_keys(true)
        .busy_timeout(Duration::from_secs(5))
        .synchronous(SqliteSynchronous::Normal)
        .pragma("temp_store", "memory");

    let pool = SqlitePoolOptions::new()
        .max_connections(CONNECTIONS)
        .min_connections(0)
        .idle_timeout(None)
        .max_lifetime(None)
        .connect_with(opts)
        .await?;

    AGENT_MIGRATOR.run(&pool).await.map_err(DbError::Migrate)?;
    let mut held = Vec::new();
    for _ in 0..CONNECTIONS {
        held.push(pool.acquire().await?);
    }
    drop(held);
    // Each goes back to the pool in a task of its own: wait for them, so
    // none is lost with the caller's runtime.
    let until = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < until {
        if pool.num_idle() >= CONNECTIONS as usize {
            return Ok(pool);
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    Err(DbError::Sqlx(sqlx::Error::Protocol(format!(
        "{} of the database's {CONNECTIONS} connections came back to its pool",
        pool.num_idle()
    ))))
}

/// The key of MCP server `server` (issue #429): 32 random bytes, made the
/// first time it is asked for and the same after.
pub async fn server_key(pool: &SqlitePool, server: &str) -> Result<Vec<u8>> {
    let mut fresh = [0_u8; 32];
    getrandom::fill(&mut fresh).map_err(|e| DbError::Random(e.to_string()))?;
    sqlx::query("INSERT OR IGNORE INTO server_keys (server, key) VALUES (?1, ?2)")
        .bind(server)
        .bind(fresh.as_slice())
        .execute(pool)
        .await?;
    let key: Vec<u8> = sqlx::query_scalar("SELECT key FROM server_keys WHERE server = ?1")
        .bind(server)
        .fetch_one(pool)
        .await?;
    Ok(key)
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

    use crate::agent::memory::{Kind, NewEntry, Source, VisibilityRule};

    #[tokio::test]
    async fn a_servers_key_is_made_once_and_is_its_own() {
        let pool = connect_in_memory().await.expect("db");
        let key = server_key(&pool, "chats").await.expect("key");
        assert_eq!(key.len(), 32);
        assert_eq!(server_key(&pool, "chats").await.expect("key"), key);
        assert_ne!(server_key(&pool, "other").await.expect("key"), key);
    }

    async fn columns(pool: &SqlitePool, table: &str) -> Vec<String> {
        sqlx::query_scalar::<_, String>("SELECT name FROM pragma_table_info(?1)")
            .bind(table)
            .fetch_all(pool)
            .await
            .expect("table info")
    }

    /// An agent database in memory, migrated up to `version`.
    async fn migrated_to(version: i64) -> SqlitePool {
        let opts = SqliteConnectOptions::new()
            .in_memory(true)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .expect("pool");
        AGENT_MIGRATOR
            .run_to(version, &pool)
            .await
            .expect("migrate");
        pool
    }

    /// An agent database from before memory and skills were indexed by
    /// trigram (issue #431) migrates, its indexes rebuilt from what they
    /// had: a word inside Chinese text is found, and what is written after
    /// is indexed the same way.
    #[tokio::test]
    async fn a_database_from_before_trigrams_finds_words_inside_chinese() {
        let pool = migrated_to(25).await;
        memory::remember(
            &pool,
            NewEntry {
                key: "user.home",
                value: "我住在上海浦东",
                kind: Kind::Identity,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("remember");
        sqlx::query(
            "INSERT INTO skills_index (id, name, description, body) \
             VALUES ('s1', 'expense-report', '整理出差报销单据', 'steps')",
        )
        .execute(&pool)
        .await
        .expect("skill");

        AGENT_MIGRATOR.run(&pool).await.expect("migrate to the end");

        let found = memory::search(&pool, "浦东", &[], 10)
            .await
            .expect("memory search");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "user.home");
        assert_eq!(
            memory::search(&pool, "上海浦东", &[], 10)
                .await
                .expect("memory search by index")
                .len(),
            1
        );
        let skills = skills_index::search(&pool, "出差报销", 3)
            .await
            .expect("skills search");
        assert_eq!(skills.len(), 1);
        memory::remember(
            &pool,
            NewEntry {
                key: "user.home",
                value: "我搬到了深圳南山",
                kind: Kind::Identity,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("remember again");
        assert_eq!(
            memory::search(&pool, "深圳南山", &[], 10)
                .await
                .expect("new words")
                .len(),
            1
        );

        // Each trigger keeps its index: rows in the index itself, not
        // through the search, which leaves archived facts out.
        let rows = |sql: &'static str, words: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(sql)
                    .bind(format!("\"{words}\""))
                    .fetch_one(&pool)
                    .await
                    .expect("index")
            }
        };
        const MEMORY: &str = "SELECT count(*) FROM memory_fts WHERE memory_fts MATCH ?1";
        const SKILLS: &str = "SELECT count(*) FROM skills_fts WHERE skills_fts MATCH ?1";
        assert_eq!(rows(MEMORY, "深圳南山").await, 1);
        sqlx::query(
            "UPDATE memory SET value = '我搬到了广州天河' WHERE value = '我搬到了深圳南山'",
        )
        .execute(&pool)
        .await
        .expect("update");
        assert_eq!(rows(MEMORY, "深圳南山").await, 0);
        assert_eq!(rows(MEMORY, "广州天河").await, 1);
        sqlx::query("DELETE FROM memory WHERE value = '我搬到了广州天河'")
            .execute(&pool)
            .await
            .expect("delete");
        assert_eq!(rows(MEMORY, "广州天河").await, 0);
        sqlx::query("UPDATE skills_index SET description = '预订机票和酒店' WHERE id = 's1'")
            .execute(&pool)
            .await
            .expect("update skill");
        assert_eq!(rows(SKILLS, "出差报销").await, 0);
        assert_eq!(rows(SKILLS, "预订机票").await, 1);
        sqlx::query("DELETE FROM skills_index WHERE id = 's1'")
            .execute(&pool)
            .await
            .expect("delete skill");
        assert_eq!(rows(SKILLS, "预订机票").await, 0);
    }

    /// An agent database from before keyword search only (issue #428), with
    /// vectors in the columns 0005 and 0006 added, migrates and is read.
    #[tokio::test]
    async fn a_database_with_vectors_migrates_and_is_read() {
        let pool = migrated_to(24).await;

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
        let found = memory::search(&pool, "editor keybindings", &[], 10)
            .await
            .expect("memory search");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "user.editor");
        let skills = skills_index::search(&pool, "review", 3)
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
                memory::search(&pool, q, &[], 10)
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
                skills_index::search(&pool, q, 3)
                    .await
                    .expect("skills search")
            }
        };
        assert_eq!(skill("linter").await.len(), 1);
        assert!(skill("diff").await.is_empty());
    }
}
