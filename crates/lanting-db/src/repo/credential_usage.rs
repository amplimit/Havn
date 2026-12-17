//! Credential usage records — every gateway-side LLM call writes one row here.
//!
//! Drives:
//! - per-user / per-credential / per-agent usage rollups for the dashboard
//! - daily-token budget enforcement: a call first reserves its worst-case
//!   tokens with [`reserve`], then [`settle`] records the actual usage or
//!   [`release`] drops the reservation
//!
//! There is no `estimated_usd` column: lanting doesn't
//! maintain a model pricing table. Operators that need $ visibility
//! compute it from token counts in their own analytics pipeline.

use lanting_core::{AgentId, CredentialId, UserId};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::Result;

/// Daily token and per-minute request caps one LLM call must fit in.
/// `0` disables a cap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Caps {
    /// `limits.max_tokens_per_day` of the credential.
    pub credential_tokens: i64,
    /// `limits.per_user.max_tokens_per_day` of the credential.
    pub user_tokens: i64,
    /// `limits.per_user.max_requests_per_minute` of the credential.
    pub user_requests_per_minute: i64,
    /// Policy `budget.max_tokens_per_day` of the calling agent, across
    /// all credentials.
    pub agent_tokens: i64,
}

/// Who pays for a call made preparing an answer for someone else (issue
/// #477): the one who asked first in the chain and the agent they asked
/// with, and the first request. The call is counted on them, not on the
/// agent that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payer {
    pub user: UserId,
    /// `None` once the agent they asked with is gone.
    pub agent: Option<AgentId>,
    pub request: String,
}

#[derive(Debug, Clone)]
pub struct Reservation<'a> {
    /// `None` for a call made without a credential (issue #232).
    pub credential_id: Option<CredentialId>,
    pub user_id: UserId,
    pub agent_id: Option<AgentId>,
    pub provider: &'a str,
    pub model: &'a str,
    /// Upper estimate of the request's input tokens.
    pub tokens_in: i64,
    /// The request's `max_tokens`. The reservation grants less when that
    /// is all the caps leave, but never less than `min_tokens_out`.
    pub max_tokens_out: i64,
    pub min_tokens_out: i64,
    pub caps: Caps,
    /// Who pays, when not `user_id` and `agent_id`: the per-user and agent
    /// caps are theirs then.
    pub paid_by: Option<&'a Payer>,
    /// RFC 3339 starts of the daily and per-minute windows, in the
    /// `created_at` format so they compare lexicographically.
    pub day_start: &'a str,
    pub minute_start: &'a str,
}

/// A usage row holding a request's worst-case tokens until
/// [`settle`] replaces them with the actual usage or [`release`] drops it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reserved {
    pub id: String,
    /// Output tokens granted: the request's `max_tokens` must not exceed it.
    pub tokens_out: i64,
}

/// Reserve `tokens_in` plus up to `max_tokens_out` against every cap in
/// `caps`, or return `None` when they leave less than `min_tokens_out`
/// (or the per-minute request cap is reached).
///
/// One `INSERT ... SELECT` statement: SQLite takes the write lock before
/// the statement reads the current totals, so concurrent reservations
/// are serialized and cannot overspend a cap together.
pub async fn reserve(pool: &SqlitePool, r: Reservation<'_>) -> Result<Option<Reserved>> {
    let id = Uuid::now_v7().to_string();
    // A call is counted on whoever pays for it: on its user and agent, but
    // for one someone else pays for (issue #477).
    let (payer_user, payer_agent) = match r.paid_by {
        Some(payer) => (payer.user, payer.agent),
        None => (r.user_id, r.agent_id),
    };
    let tokens_out: Option<i64> = sqlx::query_scalar(
        "WITH used AS ( \
           SELECT \
             (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
               WHERE credential_id = ?2 AND created_at >= ?10) AS credential_tokens, \
             (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
               WHERE credential_id = ?2 AND user_id = ?16 AND paid_by_user_id IS NULL \
               AND created_at >= ?10) \
             + (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
               WHERE paid_by_user_id = ?16 AND credential_id = ?2 AND created_at >= ?10) \
               AS user_tokens, \
             (SELECT COUNT(*) FROM credential_usages \
               WHERE credential_id = ?2 AND user_id = ?16 AND paid_by_user_id IS NULL \
               AND created_at >= ?11) \
             + (SELECT COUNT(*) FROM credential_usages \
               WHERE paid_by_user_id = ?16 AND credential_id = ?2 AND created_at >= ?11) \
               AS user_requests, \
             (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
               WHERE agent_id = ?17 AND paid_by_user_id IS NULL AND created_at >= ?10) \
             + (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
               WHERE paid_by_agent_id = ?17 AND created_at >= ?10) AS agent_tokens \
         ), allowance AS ( \
           SELECT MIN(?8, \
                      CASE WHEN ?12 > 0 THEN ?12 - credential_tokens - ?7 ELSE ?8 END, \
                      CASE WHEN ?13 > 0 THEN ?13 - user_tokens - ?7 ELSE ?8 END, \
                      CASE WHEN ?15 > 0 THEN ?15 - agent_tokens - ?7 ELSE ?8 END) AS tokens_out, \
                  user_requests \
           FROM used \
         ) \
         INSERT INTO credential_usages \
           (id, credential_id, user_id, agent_id, provider, model, asked_model, tokens_in, \
            tokens_out, settled, paid_by_user_id, paid_by_agent_id, for_request) \
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, tokens_out, 0, ?18, ?19, ?20 FROM allowance \
         WHERE tokens_out >= ?9 AND (?14 <= 0 OR user_requests < ?14) \
         RETURNING tokens_out",
    )
    .bind(&id)
    .bind(r.credential_id.map(|c| c.to_string()))
    .bind(r.user_id.to_string())
    .bind(r.agent_id.map(|a| a.to_string()))
    .bind(r.provider)
    .bind(r.model)
    .bind(r.tokens_in)
    .bind(r.max_tokens_out)
    .bind(r.min_tokens_out)
    .bind(r.day_start)
    .bind(r.minute_start)
    .bind(r.caps.credential_tokens)
    .bind(r.caps.user_tokens)
    .bind(r.caps.user_requests_per_minute)
    .bind(r.caps.agent_tokens)
    .bind(payer_user.to_string())
    .bind(payer_agent.map(|a| a.to_string()))
    .bind(r.paid_by.map(|p| p.user.to_string()))
    .bind(r.paid_by.and_then(|p| p.agent).map(|a| a.to_string()))
    .bind(r.paid_by.map(|p| p.request.as_str()))
    .fetch_optional(pool)
    .await?;
    Ok(tokens_out.map(|tokens_out| Reserved { id, tokens_out }))
}

/// What a call used, as its provider reported it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Used {
    /// Every input token, those read from and written to a cache included.
    pub tokens_in: i64,
    pub tokens_out: i64,
    /// Of `tokens_in`, those read from the provider's prompt cache.
    pub cache_read: i64,
    /// Of `tokens_in`, those written to it.
    pub cache_write: i64,
}

/// Replace a reservation with the usage the provider reported, under the
/// name `model` it answered with.
pub async fn settle(pool: &SqlitePool, id: &str, model: &str, used: Used) -> Result<()> {
    sqlx::query(
        "UPDATE credential_usages SET model = ?2, tokens_in = ?3, tokens_out = ?4, \
         cache_read_tokens = ?5, cache_write_tokens = ?6, settled = 1 WHERE id = ?1",
    )
    .bind(id)
    .bind(model)
    .bind(used.tokens_in)
    .bind(used.tokens_out)
    .bind(used.cache_read)
    .bind(used.cache_write)
    .execute(pool)
    .await?;
    Ok(())
}

/// [`settle`], as a call of `provider`, which is not what was reserved.
pub async fn settle_as(
    pool: &SqlitePool,
    id: &str,
    provider: &str,
    model: &str,
    used: Used,
) -> Result<()> {
    sqlx::query(
        "UPDATE credential_usages SET provider = ?2, model = ?3, tokens_in = ?4, tokens_out = ?5, \
         cache_read_tokens = ?6, cache_write_tokens = ?7, settled = 1 WHERE id = ?1",
    )
    .bind(id)
    .bind(provider)
    .bind(model)
    .bind(used.tokens_in)
    .bind(used.tokens_out)
    .bind(used.cache_read)
    .bind(used.cache_write)
    .execute(pool)
    .await?;
    Ok(())
}

/// One day's use of one model by one user's agent (or no agent): see
/// [`usage_by_day`].
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct DayUsage {
    /// `YYYY-MM-DD`, UTC.
    pub day: String,
    /// Who pays: the agent's owner, or for what it did for someone else's
    /// request, the one who asked first (issue #477).
    pub user_id: String,
    pub display_name: String,
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
    /// The agent's owner.
    pub owner_name: String,
    /// Done for someone else's request, who pays for it.
    pub for_others: bool,
    pub provider: String,
    /// As `[[llm.models]]` names it after the provider: the model asked
    /// for, or for calls from before that was kept, the one that answered.
    pub model: String,
    pub calls: i64,
    pub tokens_in: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub tokens_out: i64,
    /// Of `calls`, those not settled: at their reserved most.
    pub unsettled: i64,
}

/// Model calls since `since_rfc3339` by day, user, agent and model, the
/// latest day first: of user `user`, or of everyone when `None`
/// (issue #235). Each is counted on whoever pays for it (issue #477).
pub async fn usage_by_day(
    pool: &SqlitePool,
    user: Option<UserId>,
    since_rfc3339: &str,
) -> Result<Vec<DayUsage>> {
    // Two statements: for one user, (user_id, created_at) and the partial
    // (paid_by_user_id, created_at) serve it; for everyone, created_at.
    let filter = if user.is_some() {
        "((cu.user_id = ?2 AND cu.paid_by_user_id IS NULL) OR cu.paid_by_user_id = ?2) \
         AND cu.created_at >= ?1"
    } else {
        "cu.created_at >= ?1"
    };
    let sql = format!(
        "SELECT substr(cu.created_at, 1, 10) AS day, \
                COALESCE(cu.paid_by_user_id, cu.user_id) AS user_id, \
                COALESCE(u.display_name, '?') AS display_name, \
                cu.agent_id, a.name AS agent_name, o.display_name AS owner_name, \
                cu.paid_by_user_id IS NOT NULL AS for_others, cu.provider, \
                CASE WHEN cu.asked_model != '' THEN cu.asked_model ELSE cu.model END AS model, \
                COUNT(*) AS calls, \
                COALESCE(SUM(cu.tokens_in), 0) AS tokens_in, \
                COALESCE(SUM(cu.cache_read_tokens), 0) AS cache_read, \
                COALESCE(SUM(cu.cache_write_tokens), 0) AS cache_write, \
                COALESCE(SUM(cu.tokens_out), 0) AS tokens_out, \
                COALESCE(SUM(CASE WHEN cu.settled = 0 THEN 1 ELSE 0 END), 0) AS unsettled \
         FROM credential_usages cu \
         JOIN users o ON o.id = cu.user_id \
         LEFT JOIN users u ON u.id = COALESCE(cu.paid_by_user_id, cu.user_id) \
         LEFT JOIN agents a ON a.id = cu.agent_id \
         WHERE {filter} \
         GROUP BY day, COALESCE(cu.paid_by_user_id, cu.user_id), cu.agent_id, \
                  cu.paid_by_user_id IS NOT NULL, cu.provider, \
                  CASE WHEN cu.asked_model != '' THEN cu.asked_model ELSE cu.model END \
         ORDER BY day DESC, SUM(cu.tokens_in + cu.tokens_out) DESC"
    );
    let mut query = sqlx::query_as::<_, DayUsage>(sqlx::AssertSqlSafe(sql)).bind(since_rfc3339);
    if let Some(user) = user {
        query = query.bind(user.to_string());
    }
    Ok(query.fetch_all(pool).await?)
}

/// What an agent did for someone else's request, and who pays for it
/// (issue #477): see [`chain_usage`].
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ChainUsage {
    /// The first request of the chain.
    pub request: String,
    /// Its question, while it is kept.
    pub question: Option<String>,
    pub payer_id: String,
    pub payer_name: Option<String>,
    /// Whose agent did it.
    pub worker_id: String,
    pub worker_name: String,
    pub agent_name: Option<String>,
    pub provider: String,
    pub model: String,
    pub calls: i64,
    pub tokens_in: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub tokens_out: i64,
}

/// Calls since `since_rfc3339` made for someone else's request, by first
/// request, who pays, whose agent and model, the latest first: those `user`
/// pays for or did, or everyone's when `None`.
pub async fn chain_usage(
    pool: &SqlitePool,
    user: Option<UserId>,
    since_rfc3339: &str,
) -> Result<Vec<ChainUsage>> {
    let filter = if user.is_some() {
        "(cu.paid_by_user_id = ?2 OR (cu.user_id = ?2 AND cu.paid_by_user_id IS NOT NULL))"
    } else {
        "cu.paid_by_user_id IS NOT NULL"
    };
    let sql = format!(
        "SELECT cu.for_request AS request, r.question, cu.paid_by_user_id AS payer_id, \
                p.display_name AS payer_name, cu.user_id AS worker_id, \
                w.display_name AS worker_name, a.name AS agent_name, cu.provider, \
                CASE WHEN cu.asked_model != '' THEN cu.asked_model ELSE cu.model END AS model, \
                COUNT(*) AS calls, \
                COALESCE(SUM(cu.tokens_in), 0) AS tokens_in, \
                COALESCE(SUM(cu.cache_read_tokens), 0) AS cache_read, \
                COALESCE(SUM(cu.cache_write_tokens), 0) AS cache_write, \
                COALESCE(SUM(cu.tokens_out), 0) AS tokens_out \
         FROM credential_usages cu \
         JOIN users w ON w.id = cu.user_id \
         LEFT JOIN users p ON p.id = cu.paid_by_user_id \
         LEFT JOIN agents a ON a.id = cu.agent_id \
         LEFT JOIN person_requests r ON r.id = cu.for_request \
         WHERE {filter} AND cu.created_at >= ?1 \
         GROUP BY cu.for_request, cu.paid_by_user_id, cu.user_id, cu.agent_id, cu.provider, \
                  CASE WHEN cu.asked_model != '' THEN cu.asked_model ELSE cu.model END \
         ORDER BY MAX(cu.created_at) DESC"
    );
    let mut query = sqlx::query_as::<_, ChainUsage>(sqlx::AssertSqlSafe(sql)).bind(since_rfc3339);
    if let Some(user) = user {
        query = query.bind(user.to_string());
    }
    Ok(query.fetch_all(pool).await?)
}

/// How many calls agent `agent` made since `since_rfc3339` of a provider whose
/// name starts with `prefix`, those under way included.
pub async fn count_of_agent(
    pool: &SqlitePool,
    agent: AgentId,
    prefix: &str,
    since_rfc3339: &str,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM credential_usages \
         WHERE agent_id = ?1 AND created_at >= ?2 AND substr(provider, 1, length(?3)) = ?3",
    )
    .bind(agent.to_string())
    .bind(since_rfc3339)
    .bind(prefix)
    .fetch_one(pool)
    .await?)
}

/// Drop a reservation whose request did not reach the provider or failed.
pub async fn release(pool: &SqlitePool, id: &str) -> Result<()> {
    sqlx::query("DELETE FROM credential_usages WHERE id = ?1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Current totals for the windows [`reserve`] checks. Not atomic with a
/// reservation; used to explain a refused one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub credential_tokens: i64,
    pub user_tokens: i64,
    pub user_requests: i64,
    pub agent_tokens: i64,
}

/// `user_id` and `agent_id` are who pays: calls they pay for that others
/// made count, those others pay for that they made do not (issue #477).
pub async fn totals(
    pool: &SqlitePool,
    credential_id: Option<CredentialId>,
    user_id: UserId,
    agent_id: Option<AgentId>,
    day_start: &str,
    minute_start: &str,
) -> Result<Totals> {
    let (credential_tokens, user_tokens, user_requests, agent_tokens): (i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT \
               (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
                 WHERE credential_id = ?1 AND created_at >= ?4), \
               (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
                 WHERE credential_id = ?1 AND user_id = ?2 AND paid_by_user_id IS NULL \
                 AND created_at >= ?4) \
               + (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
                 WHERE paid_by_user_id = ?2 AND credential_id = ?1 AND created_at >= ?4), \
               (SELECT COUNT(*) FROM credential_usages \
                 WHERE credential_id = ?1 AND user_id = ?2 AND paid_by_user_id IS NULL \
                 AND created_at >= ?5) \
               + (SELECT COUNT(*) FROM credential_usages \
                 WHERE paid_by_user_id = ?2 AND credential_id = ?1 AND created_at >= ?5), \
               (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
                 WHERE agent_id = ?3 AND paid_by_user_id IS NULL AND created_at >= ?4) \
               + (SELECT COALESCE(SUM(tokens_in + tokens_out), 0) FROM credential_usages \
                 WHERE paid_by_agent_id = ?3 AND created_at >= ?4)",
        )
        .bind(credential_id.map(|c| c.to_string()))
        .bind(user_id.to_string())
        .bind(agent_id.map(|a| a.to_string()))
        .bind(day_start)
        .bind(minute_start)
        .fetch_one(pool)
        .await?;
    Ok(Totals {
        credential_tokens,
        user_tokens,
        user_requests,
        agent_tokens,
    })
}

/// Per-user token totals within a team since `since_rfc3339`. Drives
/// the dashboard's `/teams/:id/usage` view: one row per user, joined to
/// `users.display_name`, so the handler does no N+1 lookups.
#[derive(Debug, Clone)]
pub struct TeamUserUsage {
    pub user_id: UserId,
    pub display_name: String,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub call_count: i64,
}

/// Rollup query: the team's usage since `since_rfc3339`, per user. Counts
/// only calls made by one of the team's agents (`agents.team_id`, through
/// `credential_usages.agent_id`) or billed to one of the team's credentials
/// by a caller outside any other team (a personal agent or no agent), so a
/// call is counted for at most one team. A member's usage of their own
/// credentials on their own agents is not included. Every current member
/// gets a row (zero when unused); a
/// non-member appears when they used the team's resources (a former
/// member, or a cross-agent caller billed for a team agent's work).
///
/// Backs the admin usage view: usage per user / credential. Of CPU,
/// memory and token usage, token usage is the one recorded here.
pub async fn list_team_usage(
    pool: &SqlitePool,
    team_id: lanting_core::TeamId,
    since_rfc3339: &str,
) -> Result<Vec<TeamUserUsage>> {
    let rows: Vec<UsageRow> = sqlx::query_as::<_, UsageRow>(
        "WITH scoped AS ( \
             SELECT COALESCE(cu.paid_by_user_id, cu.user_id) AS user_id, \
                    cu.tokens_in, cu.tokens_out \
             FROM credential_usages cu \
             WHERE cu.created_at >= ?2 \
               AND (cu.agent_id IN (SELECT id FROM agents WHERE team_id = ?1) \
                    OR (cu.credential_id IN \
                           (SELECT id FROM credentials WHERE scope = 'team' AND scope_id = ?1) \
                        AND COALESCE((SELECT team_id FROM agents WHERE id = cu.agent_id), ?1) \
                            = ?1)) \
         ), people AS ( \
             SELECT user_id FROM team_memberships WHERE team_id = ?1 \
             UNION SELECT user_id FROM scoped \
         ) \
         SELECT u.id AS user_id, \
                u.display_name AS display_name, \
                COALESCE(SUM(s.tokens_in), 0)  AS tokens_in, \
                COALESCE(SUM(s.tokens_out), 0) AS tokens_out, \
                COUNT(s.user_id)               AS call_count \
         FROM people p \
         JOIN users u ON u.id = p.user_id \
         LEFT JOIN scoped s ON s.user_id = p.user_id \
         GROUP BY u.id, u.display_name \
         ORDER BY (tokens_in + tokens_out) DESC, u.display_name",
    )
    .bind(team_id.to_string())
    .bind(since_rfc3339)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(TeamUserUsage {
                user_id: UserId::from_uuid(crate::repo::parse_db_uuid(
                    &r.user_id,
                    "credential_usages.user_id",
                )?),
                display_name: r.display_name,
                tokens_in: r.tokens_in,
                tokens_out: r.tokens_out,
                call_count: r.call_count,
            })
        })
        .collect()
}

#[derive(Debug, sqlx::FromRow)]
struct UsageRow {
    user_id: String,
    display_name: String,
    tokens_in: i64,
    tokens_out: i64,
    call_count: i64,
}

/// One model's share of an agent's use: see [`agent_usage`].
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ModelUsage {
    pub model: String,
    pub calls: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
}

/// What agent `agent_id`'s model calls since `since_rfc3339` used, per
/// model, the most used first: its own, not those someone else pays for.
pub async fn agent_usage(
    pool: &SqlitePool,
    agent_id: AgentId,
    since_rfc3339: &str,
) -> Result<Vec<ModelUsage>> {
    Ok(sqlx::query_as::<_, ModelUsage>(
        "SELECT model, COUNT(*) AS calls, \
                COALESCE(SUM(tokens_in), 0) AS tokens_in, \
                COALESCE(SUM(tokens_out), 0) AS tokens_out \
         FROM credential_usages \
         WHERE agent_id = ?1 AND paid_by_user_id IS NULL AND created_at >= ?2 \
         GROUP BY model ORDER BY SUM(tokens_in + tokens_out) DESC, model",
    )
    .bind(agent_id.to_string())
    .bind(since_rfc3339)
    .fetch_all(pool)
    .await?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::connect_in_memory;
    use crate::repo::agents::{NewAgent, create as create_agent};
    use crate::repo::credentials::{CredentialScope, NewCredential, create as create_cred};

    const DAY: &str = "2000-01-01T00:00:00.000Z";
    const MINUTE: &str = "2000-01-01T00:00:00.000Z";

    struct Fixture {
        credential_id: CredentialId,
        user_id: UserId,
        agent_id: AgentId,
    }

    async fn fixture(pool: &SqlitePool) -> Fixture {
        let user_id = crate::repo::users::of_any_release(pool).await;
        let agent_id = create_agent(
            pool,
            NewAgent {
                owner_id: user_id,
                team_id: None,
                name: "a",
                config: serde_json::json!({}),
            },
        )
        .await
        .expect("agent")
        .id;
        let credential_id = create_cred(
            pool,
            NewCredential {
                scope: CredentialScope::User,
                scope_id: &user_id.to_string(),
                provider: "anthropic",
                name: None,
                api_key_ciphertext: b"k",
                priority: 1,
                limits: serde_json::json!({}),
            },
        )
        .await
        .expect("credential")
        .id;
        Fixture {
            credential_id,
            user_id,
            agent_id,
        }
    }

    fn reservation(f: &Fixture, tokens_in: i64, max_out: i64, caps: Caps) -> Reservation<'static> {
        Reservation {
            paid_by: None,
            credential_id: Some(f.credential_id),
            user_id: f.user_id,
            agent_id: Some(f.agent_id),
            provider: "anthropic",
            model: "claude-sonnet-4-6",
            tokens_in,
            max_tokens_out: max_out,
            min_tokens_out: max_out.min(10),
            caps,
            day_start: DAY,
            minute_start: MINUTE,
        }
    }

    async fn total(pool: &SqlitePool, f: &Fixture) -> Totals {
        totals(
            pool,
            Some(f.credential_id),
            f.user_id,
            Some(f.agent_id),
            DAY,
            MINUTE,
        )
        .await
        .expect("totals")
    }

    #[tokio::test]
    async fn reservation_is_settled_or_released() {
        let pool = connect_in_memory().await.expect("connect");
        let f = fixture(&pool).await;
        let r = reserve(&pool, reservation(&f, 10, 100, Caps::default()))
            .await
            .expect("reserve")
            .expect("granted");
        assert_eq!(r.tokens_out, 100);
        assert_eq!(total(&pool, &f).await.agent_tokens, 110);

        settle(
            &pool,
            &r.id,
            "claude-sonnet-4-6-20260101",
            Used {
                tokens_in: 7,
                tokens_out: 3,
                ..Used::default()
            },
        )
        .await
        .expect("settle");
        let t = total(&pool, &f).await;
        assert_eq!(
            (t.credential_tokens, t.agent_tokens, t.user_requests),
            (10, 10, 1)
        );
        let (model, agent): (String, Option<String>) =
            sqlx::query_as("SELECT model, agent_id FROM credential_usages WHERE id = ?1")
                .bind(&r.id)
                .fetch_one(&pool)
                .await
                .expect("row");
        assert_eq!(model, "claude-sonnet-4-6-20260101");
        assert_eq!(agent, Some(f.agent_id.to_string()));

        let r = reserve(&pool, reservation(&f, 10, 100, Caps::default()))
            .await
            .expect("reserve")
            .expect("granted");
        release(&pool, &r.id).await.expect("release");
        assert_eq!(total(&pool, &f).await.credential_tokens, 10);
    }

    #[tokio::test]
    async fn a_call_without_a_credential_counts_against_the_agent_only() {
        let pool = connect_in_memory().await.expect("connect");
        let f = fixture(&pool).await;
        let caps = Caps {
            agent_tokens: 150,
            ..Caps::default()
        };
        let keyless = Reservation {
            paid_by: None,
            credential_id: None,
            ..reservation(&f, 10, 100, caps)
        };
        reserve(&pool, keyless.clone())
            .await
            .expect("reserve")
            .expect("granted");
        let t = total(&pool, &f).await;
        assert_eq!((t.credential_tokens, t.agent_tokens), (0, 110));
        // The agent's budget holds across calls with and without one.
        let r = reserve(&pool, keyless)
            .await
            .expect("reserve")
            .expect("what is left");
        assert_eq!(r.tokens_out, 30);
        let days = usage_by_day(&pool, None, DAY).await.expect("days");
        assert_eq!(days.iter().map(|d| d.calls).sum::<i64>(), 2);
    }

    #[tokio::test]
    async fn usage_rows_and_their_indexes_survive_migration_0025() {
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        #[derive(Debug, PartialEq, sqlx::FromRow)]
        struct Row {
            id: String,
            credential_id: Option<String>,
            user_id: String,
            agent_id: Option<String>,
            provider: String,
            model: String,
            tokens_in: i64,
            tokens_out: i64,
            created_at: String,
            cache_read_tokens: i64,
            cache_write_tokens: i64,
            asked_model: String,
            settled: i64,
        }
        async fn all(pool: &SqlitePool) -> Vec<Row> {
            sqlx::query_as(
                "SELECT id, credential_id, user_id, agent_id, provider, model, tokens_in, \
                 tokens_out, created_at, cache_read_tokens, cache_write_tokens, asked_model, \
                 settled FROM credential_usages ORDER BY id",
            )
            .fetch_all(pool)
            .await
            .expect("rows")
        }

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .in_memory(true)
                    .foreign_keys(true),
            )
            .await
            .expect("connect");
        crate::MIGRATOR
            .run_to(24, &pool)
            .await
            .expect("migrate up to 0024");
        let f = fixture(&pool).await;
        // As the calls of that release wrote them: a settled one, and one
        // reserved.
        for (id, tokens, settled) in [("a", (40, 60, 30, 5), 1), ("b", (1, 2, 0, 0), 0)] {
            sqlx::query(
                "INSERT INTO credential_usages (id, credential_id, user_id, agent_id, provider, \
                 model, asked_model, tokens_in, tokens_out, cache_read_tokens, \
                 cache_write_tokens, settled) VALUES (?1, ?2, ?3, ?4, 'anthropic', 'm', 'm', \
                 ?5, ?6, ?7, ?8, ?9)",
            )
            .bind(id)
            .bind(f.credential_id.to_string())
            .bind(f.user_id.to_string())
            .bind(f.agent_id.to_string())
            .bind(tokens.0)
            .bind(tokens.1)
            .bind(tokens.2)
            .bind(tokens.3)
            .bind(settled)
            .execute(&pool)
            .await
            .expect("row");
        }
        let rows = all(&pool).await;
        assert_eq!(rows.len(), 2);

        crate::MIGRATOR.run(&pool).await.expect("migrate to latest");
        assert_eq!(all(&pool).await, rows);
        let indexes: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'index' \
             AND tbl_name = 'credential_usages' AND name LIKE 'idx_%' ORDER BY name",
        )
        .fetch_all(&pool)
        .await
        .expect("indexes");
        assert_eq!(
            indexes,
            [
                "idx_credusage_agent_time",
                "idx_credusage_credential_time",
                "idx_credusage_paid_agent",
                "idx_credusage_paid_user",
                "idx_credusage_time",
                "idx_credusage_user_time",
            ]
        );
        // And a call without a credential is recorded now.
        reserve(
            &pool,
            Reservation {
                paid_by: None,
                credential_id: None,
                ..reservation(&f, 1, 2, Caps::default())
            },
        )
        .await
        .expect("reserve")
        .expect("granted");
        assert_eq!(all(&pool).await.len(), 3);
    }

    #[tokio::test]
    async fn deleting_an_agent_keeps_its_usage() {
        let pool = connect_in_memory().await.expect("connect");
        let f = fixture(&pool).await;
        let r = reserve(&pool, reservation(&f, 10, 100, Caps::default()))
            .await
            .expect("reserve")
            .expect("granted");
        settle(
            &pool,
            &r.id,
            "m",
            Used {
                tokens_in: 40,
                tokens_out: 60,
                cache_read: 30,
                cache_write: 5,
            },
        )
        .await
        .expect("settle");
        // The model asked for is kept for pricing; the cache split too.
        let days = usage_by_day(&pool, None, DAY).await.expect("days");
        let row = days
            .iter()
            .find(|d| d.tokens_in == 40)
            .expect("the settled call");
        assert_eq!(
            (row.cache_read, row.cache_write, row.tokens_out),
            (30, 5, 60)
        );
        assert_ne!(
            row.model, "m",
            "the model asked for, not the one that answered"
        );
        crate::repo::agents::delete(&pool, f.agent_id)
            .await
            .expect("delete agent");
        let t = total(&pool, &f).await;
        assert_eq!((t.credential_tokens, t.user_tokens), (100, 100));
        let agent: Option<String> =
            sqlx::query_scalar("SELECT agent_id FROM credential_usages WHERE id = ?1")
                .bind(&r.id)
                .fetch_one(&pool)
                .await
                .expect("row");
        assert_eq!(agent, None);
    }

    #[tokio::test]
    async fn removing_a_credential_keeps_the_usage_made_with_it() {
        let pool = connect_in_memory().await.expect("connect");
        let f = fixture(&pool).await;
        let r = reserve(&pool, reservation(&f, 10, 100, Caps::default()))
            .await
            .expect("reserve")
            .expect("granted");
        settle(
            &pool,
            &r.id,
            "m",
            Used {
                tokens_in: 40,
                tokens_out: 60,
                cache_read: 0,
                cache_write: 0,
            },
        )
        .await
        .expect("settle");
        crate::repo::credentials::delete(&pool, f.credential_id)
            .await
            .expect("remove credential");
        // The call stays, with no credential, in the history and in the
        // agent's budget.
        let credential: Option<String> =
            sqlx::query_scalar("SELECT credential_id FROM credential_usages WHERE id = ?1")
                .bind(&r.id)
                .fetch_one(&pool)
                .await
                .expect("the row is kept");
        assert_eq!(credential, None);
        let days = usage_by_day(&pool, Some(f.user_id), DAY)
            .await
            .expect("days");
        assert_eq!(
            days.iter()
                .map(|d| (d.calls, d.tokens_in, d.tokens_out))
                .collect::<Vec<_>>(),
            [(1, 40, 60)]
        );
        let t = totals(&pool, None, f.user_id, Some(f.agent_id), DAY, MINUTE)
            .await
            .expect("totals");
        assert_eq!(t.agent_tokens, 100);
    }

    #[tokio::test]
    async fn each_cap_limits_the_grant() {
        let pool = connect_in_memory().await.expect("connect");
        let f = fixture(&pool).await;
        for caps in [
            Caps {
                credential_tokens: 60,
                ..Caps::default()
            },
            Caps {
                user_tokens: 60,
                ..Caps::default()
            },
            Caps {
                agent_tokens: 60,
                ..Caps::default()
            },
        ] {
            // 60 - 10 input leaves 50 of the 100 output tokens asked for.
            let r = reserve(&pool, reservation(&f, 10, 100, caps))
                .await
                .expect("reserve")
                .expect("granted");
            assert_eq!(r.tokens_out, 50, "{caps:?}");
            // The first reservation holds the whole cap.
            assert!(
                reserve(&pool, reservation(&f, 10, 100, caps))
                    .await
                    .expect("reserve")
                    .is_none(),
                "{caps:?}"
            );
            release(&pool, &r.id).await.expect("release");
        }
    }

    #[tokio::test]
    async fn per_minute_request_cap_counts_reservations() {
        let pool = connect_in_memory().await.expect("connect");
        let f = fixture(&pool).await;
        let caps = Caps {
            user_requests_per_minute: 2,
            ..Caps::default()
        };
        for _ in 0..2 {
            reserve(&pool, reservation(&f, 1, 1, caps))
                .await
                .expect("reserve")
                .expect("granted");
        }
        assert!(
            reserve(&pool, reservation(&f, 1, 1, caps))
                .await
                .expect("reserve")
                .is_none()
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_reservations_cannot_overspend() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pool = crate::connect(dir.path().join("lanting.db"))
            .await
            .expect("connect");
        let f = fixture(&pool).await;
        let caps = Caps {
            credential_tokens: 1_000,
            ..Caps::default()
        };
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..32 {
            let pool = pool.clone();
            let r = reservation(&f, 50, 100, caps);
            tasks.spawn(async move { reserve(&pool, r).await.expect("reserve") });
        }
        let mut granted = Vec::new();
        while let Some(result) = tasks.join_next().await {
            if let Some(r) = result.expect("join") {
                granted.push(r.tokens_out);
            }
        }
        granted.sort_unstable();
        // Six full reservations of 50 + 100 tokens, then one with the 50
        // output tokens that remain; everything after that is refused.
        assert_eq!(granted, vec![50, 100, 100, 100, 100, 100, 100]);
        assert_eq!(total(&pool, &f).await.credential_tokens, 1_000);
        pool.close().await;
    }

    #[tokio::test]
    async fn who_asked_first_pays_for_a_chain_and_it_is_counted_apart() {
        let pool = connect_in_memory().await.expect("pool");
        let f = fixture(&pool).await;
        let ada = crate::repo::users::create(
            &pool,
            crate::repo::users::NewUser {
                display_name: "ada",
            },
        )
        .await
        .expect("ada")
        .id;
        let hers = create_agent(
            &pool,
            NewAgent {
                owner_id: ada,
                team_id: None,
                name: "main",
                config: serde_json::json!({}),
            },
        )
        .await
        .expect("agent")
        .id;
        let payer = Payer {
            user: ada,
            agent: Some(hers),
            request: "first".into(),
        };
        let caps = Caps {
            agent_tokens: 1_000,
            user_tokens: 1_000,
            ..Caps::default()
        };
        // Bob's agent prepares Ada's answer: 600 on her.
        let mut r = reservation(&f, 100, 500, caps);
        r.paid_by = Some(&payer);
        let done = reserve(&pool, r).await.expect("reserve").expect("room");
        settle(
            &pool,
            &done.id,
            "m",
            Used {
                tokens_in: 100,
                tokens_out: 500,
                ..Used::default()
            },
        )
        .await
        .expect("settle");
        let theirs = totals(
            &pool,
            Some(f.credential_id),
            f.user_id,
            Some(f.agent_id),
            DAY,
            MINUTE,
        )
        .await
        .expect("totals");
        assert_eq!(
            (theirs.agent_tokens, theirs.user_tokens),
            (0, 0),
            "not Bob's"
        );
        let hers_now = totals(&pool, Some(f.credential_id), ada, Some(hers), DAY, MINUTE)
            .await
            .expect("totals");
        assert_eq!((hers_now.agent_tokens, hers_now.user_tokens), (600, 600));
        // Bob's own work fits his budget whole; more for Ada does not fit hers.
        let own = reserve(&pool, reservation(&f, 100, 800, caps))
            .await
            .expect("reserve");
        assert_eq!(own.map(|o| o.tokens_out), Some(800));
        let mut more = reservation(&f, 300, 500, caps);
        more.paid_by = Some(&payer);
        more.min_tokens_out = 200;
        assert!(
            reserve(&pool, more).await.expect("reserve").is_none(),
            "her budget is spent"
        );
        // Counted on Ada, by day; listed apart, for both.
        let of_bob = usage_by_day(&pool, Some(f.user_id), DAY)
            .await
            .expect("usage");
        assert!(of_bob.iter().all(|d| !d.for_others), "{of_bob:?}");
        let of_ada = usage_by_day(&pool, Some(ada), DAY).await.expect("usage");
        assert_eq!(of_ada.len(), 1);
        assert!(of_ada[0].for_others && of_ada[0].user_id == ada.to_string());
        assert_eq!(of_ada[0].tokens_in + of_ada[0].tokens_out, 600);
        for who in [ada, f.user_id] {
            let apart = chain_usage(&pool, Some(who), DAY).await.expect("chain");
            assert_eq!(apart.len(), 1);
            assert_eq!(
                (
                    apart[0].request.as_str(),
                    apart[0].payer_id.as_str(),
                    apart[0].worker_id.as_str()
                ),
                (
                    "first",
                    ada.to_string().as_str(),
                    f.user_id.to_string().as_str()
                )
            );
        }
        assert_eq!(chain_usage(&pool, None, DAY).await.expect("chain").len(), 1);
        // The agent's own use leaves out what it did for others.
        let own_use = agent_usage(&pool, f.agent_id, DAY).await.expect("own");
        assert_eq!(
            own_use
                .iter()
                .map(|m| m.tokens_in + m.tokens_out)
                .sum::<i64>(),
            900
        );
    }
}
