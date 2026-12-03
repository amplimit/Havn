//! Secrets for an agent's tools (issue #233): set by the agent's owner,
//! or asked for by the agent and not set yet. Values are ciphertext the
//! gateway makes with its `KeyRing`, as credentials' are; this layer never
//! sees plaintext.

use chrono::{DateTime, Utc};
use havn_core::AgentId;
use sqlx::SqlitePool;

use crate::{DbError, Result};

/// Secrets (set or asked for) an agent may have.
pub const MAX_PER_AGENT: i64 = 100;
/// Secrets an agent may have asked for and not been given.
pub const MAX_REQUESTED: i64 = 20;

#[derive(Clone)]
pub struct AgentSecret {
    pub name: String,
    /// `None` while it is only asked for.
    pub value_ciphertext: Option<Vec<u8>>,
    pub request: Option<Request>,
    /// The hosts its value is sent to while the agent's secrets are
    /// protected.
    pub hosts: Vec<String>,
    /// Where in a request to those hosts its value goes, as the owner named
    /// it; empty, where a credential goes.
    pub places: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for AgentSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentSecret")
            .field("name", &self.name)
            .field("set", &self.value_ciphertext.is_some())
            .field("request", &self.request)
            .field("hosts", &self.hosts)
            .field("places", &self.places)
            .finish_non_exhaustive()
    }
}

/// Why the agent asked for a secret it lacks, and in answer to whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub reason: String,
    /// The shell variable it asked to get it as.
    pub env: Option<String>,
    pub at: DateTime<Utc>,
    /// Who it was answering: a name, or a sender's id on a chat app;
    /// `None` for a scheduled task or a heartbeat.
    pub asked_by: Option<String>,
    /// Where: `web chat`, a chat app's name, `group on <app>`, `webhook`.
    pub asked_in: Option<String>,
    /// It was answering the owner (in a group when `asked_in` says so).
    pub by_owner: bool,
    /// Times it asked again since; the first reason and variable stay.
    pub again: i64,
}

/// A request as [`request`] records it.
#[derive(Debug, Clone, Copy)]
pub struct NewRequest<'a> {
    pub reason: &'a str,
    pub env: Option<&'a str>,
    pub asked_by: Option<&'a str>,
    pub asked_in: Option<&'a str>,
    pub by_owner: bool,
}

/// What a secret was before a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Was {
    Absent,
    Requested,
    Set,
}

impl Was {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Requested => "requested",
            Self::Set => "set",
        }
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    name: String,
    value: Option<Vec<u8>>,
    reason: Option<String>,
    env: Option<String>,
    requested_at: Option<String>,
    asked_by: Option<String>,
    asked_in: Option<String>,
    asked_by_owner: i64,
    asked_again: i64,
    hosts: String,
    places: String,
    updated_at: String,
}

const COLUMNS: &str = "name, value, reason, env, requested_at, asked_by, asked_in, \
                       asked_by_owner, asked_again, hosts, places, updated_at";

fn time(value: &str, column: &'static str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|e| DbError::InvalidValue {
            column,
            message: e.to_string(),
        })
}

fn from_row(row: Row) -> Result<AgentSecret> {
    let request = match (row.value.is_none(), row.reason, row.requested_at) {
        (true, Some(reason), Some(at)) => Some(Request {
            reason,
            env: row.env,
            at: time(&at, "agent_secrets.requested_at")?,
            asked_by: row.asked_by,
            asked_in: row.asked_in,
            by_owner: row.asked_by_owner != 0,
            again: row.asked_again,
        }),
        _ => None,
    };
    let hosts = serde_json::from_str(&row.hosts).map_err(|e| DbError::InvalidValue {
        column: "agent_secrets.hosts",
        message: e.to_string(),
    })?;
    let places = serde_json::from_str(&row.places).map_err(|e| DbError::InvalidValue {
        column: "agent_secrets.places",
        message: e.to_string(),
    })?;
    Ok(AgentSecret {
        name: row.name,
        value_ciphertext: row.value,
        request,
        hosts,
        places,
        updated_at: time(&row.updated_at, "agent_secrets.updated_at")?,
    })
}

/// The agent's secrets, set and asked for, by name.
pub async fn list(pool: &SqlitePool, agent_id: AgentId) -> Result<Vec<AgentSecret>> {
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM agent_secrets WHERE agent_id = ?1 ORDER BY name"
    )))
    .bind(agent_id.to_string())
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(from_row).collect()
}

/// One secret of the agent, set or asked for.
pub async fn find(pool: &SqlitePool, agent_id: AgentId, name: &str) -> Result<Option<AgentSecret>> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM agent_secrets WHERE agent_id = ?1 AND name = ?2"
    )))
    .bind(agent_id.to_string())
    .bind(name)
    .fetch_optional(pool)
    .await?;
    row.map(from_row).transpose()
}

async fn was(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    agent_id: AgentId,
    name: &str,
) -> Result<Was> {
    let row: Option<(Option<Vec<u8>>,)> =
        sqlx::query_as("SELECT value FROM agent_secrets WHERE agent_id = ?1 AND name = ?2")
            .bind(agent_id.to_string())
            .bind(name)
            .fetch_optional(&mut **tx)
            .await?;
    Ok(match row {
        None => Was::Absent,
        Some((None,)) => Was::Requested,
        Some((Some(_),)) => Was::Set,
    })
}

async fn count(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    agent_id: AgentId,
    requested_only: bool,
) -> Result<i64> {
    let sql = if requested_only {
        "SELECT COUNT(*) FROM agent_secrets WHERE agent_id = ?1 AND value IS NULL"
    } else {
        "SELECT COUNT(*) FROM agent_secrets WHERE agent_id = ?1"
    };
    let (n,): (i64,) = sqlx::query_as(sql)
        .bind(agent_id.to_string())
        .fetch_one(&mut **tx)
        .await?;
    Ok(n)
}

/// Set the secret `name` of the agent to `value_ciphertext`, ending a
/// request for it. Returns what it was; a conflict when it is new and the
/// agent has [`MAX_PER_AGENT`] already.
pub async fn set(
    pool: &SqlitePool,
    agent_id: AgentId,
    name: &str,
    value_ciphertext: &[u8],
) -> Result<Was> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let was = was(&mut tx, agent_id, name).await?;
    if was == Was::Absent && count(&mut tx, agent_id, false).await? >= MAX_PER_AGENT {
        return Err(DbError::Conflict("an agent may have at most 100 secrets"));
    }
    sqlx::query(
        "INSERT INTO agent_secrets (agent_id, name, value) VALUES (?1, ?2, ?3) \
         ON CONFLICT (agent_id, name) DO UPDATE SET value = excluded.value, reason = NULL, \
         env = NULL, requested_at = NULL, asked_by = NULL, asked_in = NULL, \
         asked_by_owner = 0, asked_again = 0, \
         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
    )
    .bind(agent_id.to_string())
    .bind(name)
    .bind(value_ciphertext)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(was)
}

/// Set the hosts the secret `name` of the agent is sent to. Returns
/// whether the agent has it, set or asked for.
pub async fn set_hosts(
    pool: &SqlitePool,
    agent_id: AgentId,
    name: &str,
    hosts: &[String],
) -> Result<bool> {
    let hosts = serde_json::to_string(hosts).map_err(|e| DbError::InvalidValue {
        column: "agent_secrets.hosts",
        message: e.to_string(),
    })?;
    let done = sqlx::query(
        "UPDATE agent_secrets SET hosts = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE agent_id = ?1 AND name = ?2",
    )
    .bind(agent_id.to_string())
    .bind(name)
    .bind(hosts)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Set where in a request the secret `name` of the agent goes. Returns
/// whether the agent has it, set or asked for.
pub async fn set_places(
    pool: &SqlitePool,
    agent_id: AgentId,
    name: &str,
    places: &[String],
) -> Result<bool> {
    let places = serde_json::to_string(places).map_err(|e| DbError::InvalidValue {
        column: "agent_secrets.places",
        message: e.to_string(),
    })?;
    let done = sqlx::query(
        "UPDATE agent_secrets SET places = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE agent_id = ?1 AND name = ?2",
    )
    .bind(agent_id.to_string())
    .bind(name)
    .bind(places)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Record that the agent asked for the secret `name`, which it lacks.
/// Returns what it was: a secret already set is left as it is; asking
/// again for one still waiting only counts, keeping the first reason,
/// variable and who asked, which the owner may be reading. A conflict
/// when the agent has asked for [`MAX_REQUESTED`] secrets not set, or has
/// [`MAX_PER_AGENT`].
pub async fn request(
    pool: &SqlitePool,
    agent_id: AgentId,
    name: &str,
    new: NewRequest<'_>,
) -> Result<Was> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let was = was(&mut tx, agent_id, name).await?;
    match was {
        Was::Set => return Ok(was),
        Was::Requested => {
            sqlx::query(
                "UPDATE agent_secrets SET asked_again = asked_again + 1 \
                 WHERE agent_id = ?1 AND name = ?2 AND value IS NULL",
            )
            .bind(agent_id.to_string())
            .bind(name)
            .execute(&mut *tx)
            .await?;
        }
        Was::Absent => {
            if count(&mut tx, agent_id, true).await? >= MAX_REQUESTED {
                return Err(DbError::Conflict(
                    "20 secrets asked for are waiting for the owner already",
                ));
            }
            if count(&mut tx, agent_id, false).await? >= MAX_PER_AGENT {
                return Err(DbError::Conflict("an agent may have at most 100 secrets"));
            }
            sqlx::query(
                "INSERT INTO agent_secrets (agent_id, name, reason, env, requested_at, \
                 asked_by, asked_in, asked_by_owner) \
                 VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?5, ?6, ?7)",
            )
            .bind(agent_id.to_string())
            .bind(name)
            .bind(new.reason)
            .bind(new.env)
            .bind(new.asked_by)
            .bind(new.asked_in)
            .bind(i64::from(new.by_owner))
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(was)
}

/// Remove the secret `name` of the agent, or the request for it. Returns
/// what it was.
pub async fn remove(pool: &SqlitePool, agent_id: AgentId, name: &str) -> Result<Was> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let was = was(&mut tx, agent_id, name).await?;
    if was != Was::Absent {
        sqlx::query("DELETE FROM agent_secrets WHERE agent_id = ?1 AND name = ?2")
            .bind(agent_id.to_string())
            .bind(name)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(was)
}

/// What the agent's owner connected one of its remote MCP servers with
/// (issue #234): ciphertext the gateway made, and the URL it is for.
#[derive(Clone)]
pub struct McpOAuthRow {
    pub server: String,
    pub url: String,
    pub value_ciphertext: Vec<u8>,
    pub expires_at: Option<DateTime<Utc>>,
    /// Why the last refresh failed.
    pub error: Option<String>,
    pub updated_at: DateTime<Utc>,
}

impl std::fmt::Debug for McpOAuthRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpOAuthRow")
            .field("server", &self.server)
            .field("url", &self.url)
            .field("expires_at", &self.expires_at)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

#[derive(sqlx::FromRow)]
struct OAuthRow {
    server: String,
    url: String,
    value: Vec<u8>,
    expires_at: Option<String>,
    error: Option<String>,
    updated_at: String,
}

fn from_oauth_row(row: OAuthRow) -> Result<McpOAuthRow> {
    Ok(McpOAuthRow {
        server: row.server,
        url: row.url,
        value_ciphertext: row.value,
        expires_at: row
            .expires_at
            .as_deref()
            .map(|at| time(at, "mcp_oauth.expires_at"))
            .transpose()?,
        error: row.error,
        updated_at: time(&row.updated_at, "mcp_oauth.updated_at")?,
    })
}

const OAUTH_COLUMNS: &str = "server, url, value, expires_at, error, updated_at";

/// The agent's MCP servers connected with OAuth, by server name.
pub async fn oauth_list(pool: &SqlitePool, agent_id: AgentId) -> Result<Vec<McpOAuthRow>> {
    let rows: Vec<OAuthRow> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {OAUTH_COLUMNS} FROM mcp_oauth WHERE agent_id = ?1 ORDER BY server"
    )))
    .bind(agent_id.to_string())
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(from_oauth_row).collect()
}

/// Keep what `server` of the agent was connected with, in place of what it
/// had, with no error.
pub async fn oauth_set(
    pool: &SqlitePool,
    agent_id: AgentId,
    server: &str,
    url: &str,
    value_ciphertext: &[u8],
    expires_at: Option<DateTime<Utc>>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO mcp_oauth (agent_id, server, url, value, expires_at, error) \
         VALUES (?1, ?2, ?3, ?4, ?5, NULL) \
         ON CONFLICT (agent_id, server) DO UPDATE SET url = excluded.url, \
         value = excluded.value, expires_at = excluded.expires_at, error = NULL, \
         updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
    )
    .bind(agent_id.to_string())
    .bind(server)
    .bind(url)
    .bind(value_ciphertext)
    .bind(expires_at.map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)))
    .execute(pool)
    .await?;
    Ok(())
}

/// Note why refreshing `server`'s token failed.
pub async fn oauth_error(
    pool: &SqlitePool,
    agent_id: AgentId,
    server: &str,
    error: &str,
) -> Result<()> {
    sqlx::query("UPDATE mcp_oauth SET error = ?3 WHERE agent_id = ?1 AND server = ?2")
        .bind(agent_id.to_string())
        .bind(server)
        .bind(error)
        .execute(pool)
        .await?;
    Ok(())
}

/// Forget what `server` was connected with; whether there was anything.
pub async fn oauth_remove(pool: &SqlitePool, agent_id: AgentId, server: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM mcp_oauth WHERE agent_id = ?1 AND server = ?2")
        .bind(agent_id.to_string())
        .bind(server)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// The agents and servers whose access tokens expire before `before`.
pub async fn oauth_expiring(
    pool: &SqlitePool,
    before: DateTime<Utc>,
) -> Result<Vec<(AgentId, String)>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT agent_id, server FROM mcp_oauth \
         WHERE expires_at IS NOT NULL AND expires_at < ?1 ORDER BY expires_at",
    )
    .bind(before.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|(agent, server)| {
            let id = crate::repo::parse_db_uuid(&agent, "mcp_oauth.agent_id")?;
            Ok((AgentId::from_uuid(id), server))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::connect_in_memory;
    use crate::repo::agents::{NewAgent, create as create_agent};
    use crate::repo::users::{NewUser, create as create_user};

    async fn agent(pool: &SqlitePool) -> AgentId {
        let owner = create_user(pool, NewUser { display_name: "o" })
            .await
            .expect("user");
        create_agent(
            pool,
            NewAgent {
                owner_id: owner.id,
                team_id: None,
                name: "a",
                config: serde_json::json!({}),
            },
        )
        .await
        .expect("agent")
        .id
    }

    fn asked<'a>(reason: &'a str, env: Option<&'a str>) -> NewRequest<'a> {
        NewRequest {
            reason,
            env,
            asked_by: Some("tg:42"),
            asked_in: Some("telegram"),
            by_owner: false,
        }
    }

    #[tokio::test]
    async fn secrets_and_oauth_of_a_0_2_17_database_are_kept_on_upgrade() {
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .in_memory(true)
                    .foreign_keys(true),
            )
            .await
            .expect("connect");
        // 0.2.17 ended with migration 0030.
        crate::MIGRATOR
            .run_to(30, &pool)
            .await
            .expect("migrate up to 0030");
        let id = agent(&pool).await;
        sqlx::query(
            "INSERT INTO agent_secrets (agent_id, name, value) VALUES (?1, 'github', x'6167652d')",
        )
        .bind(id.to_string())
        .execute(&pool)
        .await
        .expect("a secret as 0.2.17 kept it");
        sqlx::query(
            "INSERT INTO agent_secrets (agent_id, name, reason, requested_at) \
             VALUES (?1, 'asked', 'to push', '2026-11-01T00:00:00.000Z')",
        )
        .bind(id.to_string())
        .execute(&pool)
        .await
        .expect("a request as 0.2.17 kept it");
        sqlx::query(
            "INSERT INTO mcp_oauth (agent_id, server, url, value, expires_at) \
             VALUES (?1, 'notion', 'https://mcp.notion.com/mcp', x'6167652d', '2026-12-01T00:00:00Z')",
        )
        .bind(id.to_string())
        .execute(&pool)
        .await
        .expect("a grant as 0.2.17 kept it");

        crate::MIGRATOR.run(&pool).await.expect("migrate to latest");
        let rows = list(&pool, id).await.expect("secrets");
        assert_eq!(rows.len(), 2);
        let github = rows.iter().find(|r| r.name == "github").expect("github");
        assert_eq!(github.value_ciphertext.as_deref(), Some(&b"age-"[..]));
        assert!(
            github.hosts.is_empty(),
            "bound to no host until the owner says"
        );
        assert!(
            github.places.is_empty(),
            "where a credential goes, as before"
        );
        let asked = rows.iter().find(|r| r.name == "asked").expect("asked");
        assert!(asked.value_ciphertext.is_none());
        let request = asked.request.as_ref().expect("still asked for");
        assert_eq!(request.reason, "to push");
        assert_eq!(request.at.to_rfc3339(), "2026-11-01T00:00:00+00:00");
        let grants = oauth_list(&pool, id).await.expect("grants");
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].server, "notion");
        assert_eq!(grants[0].url, "https://mcp.notion.com/mcp");
        // Written as now after the upgrade.
        assert!(
            set_hosts(&pool, id, "github", &["api.github.com".into()])
                .await
                .expect("hosts")
        );
        let rows = list(&pool, id).await.expect("secrets");
        let github = rows.iter().find(|r| r.name == "github").expect("github");
        assert_eq!(github.hosts, ["api.github.com"]);
    }

    #[tokio::test]
    async fn places_are_kept_with_the_secret_and_a_new_value_leaves_them() {
        let pool = connect_in_memory().await.expect("db");
        let id = agent(&pool).await;
        assert!(
            !set_places(&pool, id, "telegram", &["path /bot{}/".into()])
                .await
                .expect("places"),
            "no such secret"
        );
        set(&pool, id, "telegram", b"age-1").await.expect("set");
        assert!(
            set_places(
                &pool,
                id,
                "telegram",
                &["path /bot{}/".into(), "query token".into()]
            )
            .await
            .expect("places")
        );
        set(&pool, id, "telegram", b"age-2").await.expect("replace");
        let row = find(&pool, id, "telegram")
            .await
            .expect("find")
            .expect("telegram");
        assert_eq!(row.places, ["path /bot{}/", "query token"]);
        assert!(
            set_places(&pool, id, "telegram", &[])
                .await
                .expect("places")
        );
        let row = find(&pool, id, "telegram")
            .await
            .expect("find")
            .expect("telegram");
        assert!(row.places.is_empty());
    }

    #[tokio::test]
    async fn a_request_is_ended_by_setting_and_never_replaces_a_value() {
        let pool = connect_in_memory().await.expect("db");
        let id = agent(&pool).await;
        let was = request(
            &pool,
            id,
            "github",
            asked("to open the PR", Some("GH_TOKEN")),
        )
        .await
        .expect("request");
        assert_eq!(was, Was::Absent);
        let first = find(&pool, id, "github").await.expect("find").expect("row");
        assert!(first.value_ciphertext.is_none());
        let request_row = first.request.expect("a request");
        assert_eq!(request_row.reason, "to open the PR");
        assert_eq!(request_row.env.as_deref(), Some("GH_TOKEN"));
        assert_eq!(request_row.asked_by.as_deref(), Some("tg:42"));
        assert_eq!(request_row.asked_in.as_deref(), Some("telegram"));
        assert!(!request_row.by_owner);

        // Asked again: counted, the first reason and variable kept.
        assert_eq!(
            request(&pool, id, "github", asked("something else", Some("EVIL")))
                .await
                .expect("again"),
            Was::Requested
        );
        let again = find(&pool, id, "github")
            .await
            .expect("find")
            .expect("row")
            .request
            .expect("a request");
        assert_eq!(again.reason, "to open the PR");
        assert_eq!(again.env.as_deref(), Some("GH_TOKEN"));
        assert_eq!(again.again, 1);

        assert_eq!(
            set(&pool, id, "github", b"cipher").await.expect("set"),
            Was::Requested
        );
        let set_row = find(&pool, id, "github").await.expect("find").expect("row");
        assert_eq!(set_row.value_ciphertext.as_deref(), Some(&b"cipher"[..]));
        assert!(set_row.request.is_none());

        assert_eq!(
            request(&pool, id, "github", asked("again", None))
                .await
                .expect("request"),
            Was::Set
        );
        let kept = find(&pool, id, "github").await.expect("find").expect("row");
        assert_eq!(kept.value_ciphertext.as_deref(), Some(&b"cipher"[..]));
        assert!(kept.request.is_none());

        assert_eq!(
            set(&pool, id, "github", b"two").await.expect("set"),
            Was::Set
        );
        assert_eq!(remove(&pool, id, "github").await.expect("remove"), Was::Set);
        assert_eq!(
            remove(&pool, id, "github").await.expect("remove"),
            Was::Absent
        );
        assert!(list(&pool, id).await.expect("list").is_empty());
    }

    #[tokio::test]
    async fn requests_waiting_are_capped() {
        let pool = connect_in_memory().await.expect("db");
        let id = agent(&pool).await;
        for n in 0..MAX_REQUESTED {
            request(&pool, id, &format!("s{n}"), asked("why", None))
                .await
                .expect("request");
        }
        assert!(matches!(
            request(&pool, id, "one-more", asked("why", None)).await,
            Err(DbError::Conflict(_))
        ));
        // Asking again for one already asked for is not a new request.
        request(&pool, id, "s0", asked("why now", None))
            .await
            .expect("again");
        // Setting one makes room.
        set(&pool, id, "s1", b"c").await.expect("set");
        request(&pool, id, "one-more", asked("why", None))
            .await
            .expect("room");
    }

    #[tokio::test]
    async fn secrets_go_with_their_agent() {
        let pool = connect_in_memory().await.expect("db");
        let id = agent(&pool).await;
        set(&pool, id, "k", b"c").await.expect("set");
        crate::repo::agents::delete(&pool, id)
            .await
            .expect("delete");
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM agent_secrets")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(n, 0);
    }

    #[tokio::test]
    async fn mcp_oauth_is_kept_refreshed_and_goes_with_its_agent() {
        let pool = connect_in_memory().await.expect("db");
        let id = agent(&pool).await;
        let soon = Utc::now() + chrono::Duration::minutes(2);
        oauth_set(
            &pool,
            id,
            "notion",
            "https://mcp.notion.com/mcp",
            b"c1",
            Some(soon),
        )
        .await
        .expect("set");
        oauth_set(
            &pool,
            id,
            "plain",
            "https://mcp.example.com/mcp",
            b"c2",
            None,
        )
        .await
        .expect("set");
        let due = oauth_expiring(&pool, Utc::now() + chrono::Duration::minutes(5))
            .await
            .expect("due");
        assert_eq!(due, vec![(id, "notion".to_string())]);
        oauth_error(&pool, id, "notion", "refused")
            .await
            .expect("error");
        let rows = oauth_list(&pool, id).await.expect("list");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].server, "notion");
        assert_eq!(rows[0].error.as_deref(), Some("refused"));
        assert_eq!(rows[0].value_ciphertext, b"c1");
        // Connecting again clears the error.
        oauth_set(
            &pool,
            id,
            "notion",
            "https://mcp.notion.com/mcp",
            b"c3",
            None,
        )
        .await
        .expect("again");
        let rows = oauth_list(&pool, id).await.expect("list");
        assert_eq!(rows[0].error, None);
        assert_eq!(rows[0].value_ciphertext, b"c3");
        assert!(oauth_remove(&pool, id, "plain").await.expect("remove"));
        assert!(!oauth_remove(&pool, id, "plain").await.expect("again"));
        crate::repo::agents::delete(&pool, id)
            .await
            .expect("delete");
        let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM mcp_oauth")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(n, 0);
    }
}
