//! Cron jobs + cron runs.
//!
//! Phase 1 schedule grammar — kept narrow on purpose so callers can extend
//! it later without breaking stored values:
//!
//! - `interval:<N>` — recurring every N seconds.
//! - `at:<RFC 3339 timestamp>` — one-shot at the given instant; the job
//!   self-disables once it runs.
//! - `cron:<IANA zone> <five-field expression>` — calendar schedule in a
//!   time zone (see [`lanting_core::calendar`]), such as
//!   `cron:Asia/Shanghai 0 8 * * *` for 08:00 Shanghai time every day.
//!
//! After every run [`advance_after_run`] computes the next `next_run_at`
//! (or disables the job for the one-shot case), so the scheduler only ever
//! has to call `list_due(now)` to find what to fire.

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use lanting_core::{AgentId, CronJobId};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::repo::parse_db_uuid;
use crate::{DbError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Schedule {
    /// Recurring; every `seconds` from `next_run_at`.
    Interval { seconds: i64 },
    /// One-shot at the given instant. `enabled` is cleared once it fires.
    At { instant: DateTime<Utc> },
    /// Calendar times in a time zone.
    Calendar(lanting_core::calendar::Calendar),
}

impl Schedule {
    pub fn encode(&self) -> String {
        match self {
            Self::Interval { seconds } => format!("interval:{seconds}"),
            Self::At { instant } => format!("at:{}", instant.to_rfc3339()),
            Self::Calendar(c) => format!("cron:{} {}", c.zone(), c.expr()),
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        if let Some(rest) = raw.strip_prefix("interval:") {
            let seconds: i64 = rest.parse().map_err(|_| DbError::InvalidValue {
                column: "cron_jobs.schedule",
                message: format!("interval value not a number: {rest:?}"),
            })?;
            if seconds < 1 {
                return Err(DbError::InvalidValue {
                    column: "cron_jobs.schedule",
                    message: "interval must be >= 1 second".into(),
                });
            }
            return Ok(Self::Interval { seconds });
        }
        if let Some(rest) = raw.strip_prefix("at:") {
            let instant = DateTime::parse_from_rfc3339(rest)
                .map_err(|e| DbError::InvalidValue {
                    column: "cron_jobs.schedule",
                    message: format!("at value not RFC3339: {e}"),
                })?
                .with_timezone(&Utc);
            return Ok(Self::At { instant });
        }
        if let Some(rest) = raw.strip_prefix("cron:") {
            let (zone, expr) = rest.split_once(' ').unwrap_or((rest, ""));
            return lanting_core::calendar::Calendar::parse(zone, expr)
                .map(Self::Calendar)
                .map_err(|message| DbError::InvalidValue {
                    column: "cron_jobs.schedule",
                    message,
                });
        }
        Err(DbError::InvalidValue {
            column: "cron_jobs.schedule",
            message: format!("unknown schedule grammar {raw:?}"),
        })
    }

    /// The `next_run_at` after a run that was due at `scheduled` and fired at
    /// `now`: the first slot of the interval grid through `scheduled` that is
    /// later than `now`. Advancing from the slot rather than the firing time
    /// keeps the job on its interval however late the scheduler noticed it,
    /// and slots missed while the gateway was down are skipped, not replayed.
    /// Returns `None` for one-shot schedules, and for an interval whose next
    /// slot is past the range of a timestamp — the job is finished and should
    /// be disabled.
    pub fn advance_from(
        &self,
        scheduled: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        match self {
            Self::Interval { seconds } => {
                let behind = (now - scheduled).num_seconds().max(0);
                let slots = behind / seconds + 1;
                let step = ChronoDuration::try_seconds(slots.checked_mul(*seconds)?)?;
                scheduled.checked_add_signed(step)
            }
            Self::At { .. } => None,
            // Runs missed while the gateway was down are skipped.
            Self::Calendar(c) => c.next_after(now.max(scheduled)),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CronJob {
    pub id: CronJobId,
    pub agent_id: AgentId,
    pub name: String,
    pub prompt: String,
    pub schedule: Schedule,
    pub next_run_at: DateTime<Utc>,
    pub wake_check: Option<String>,
    pub deliver: String,
    pub enabled_toolsets: Vec<String>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    /// The chat it was created in, which its results go to.
    pub chat: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewCronJob<'a> {
    pub agent_id: AgentId,
    pub name: &'a str,
    pub prompt: &'a str,
    pub schedule: &'a Schedule,
    pub next_run_at: DateTime<Utc>,
    pub wake_check: Option<&'a str>,
    pub deliver: &'a str,
    pub enabled_toolsets: &'a [String],
    pub chat: Option<&'a str>,
}

pub async fn create(pool: &SqlitePool, new: NewCronJob<'_>) -> Result<CronJob> {
    let id = CronJobId::new();
    let toolsets =
        serde_json::to_string(new.enabled_toolsets).map_err(|e| DbError::InvalidValue {
            column: "cron_jobs.enabled_toolsets",
            message: e.to_string(),
        })?;
    sqlx::query(
        "INSERT INTO cron_jobs (id, agent_id, name, prompt, schedule, next_run_at, wake_check, \
                                deliver, enabled_toolsets, chat) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(id.to_string())
    .bind(new.agent_id.to_string())
    .bind(new.name)
    .bind(new.prompt)
    .bind(new.schedule.encode())
    .bind(new.next_run_at.to_rfc3339())
    .bind(new.wake_check)
    .bind(new.deliver)
    .bind(toolsets)
    .bind(new.chat)
    .execute(pool)
    .await?;
    find_by_id(pool, id).await?.ok_or(DbError::NotFound)
}

pub async fn find_by_id(pool: &SqlitePool, id: CronJobId) -> Result<Option<CronJob>> {
    let row: Option<CronJobRow> = sqlx::query_as::<_, CronJobRow>(SELECT_FIELDS_SQL)
        .bind(id.to_string())
        .fetch_optional(pool)
        .await?;
    row.map(CronJob::try_from).transpose()
}

const SELECT_FIELDS_SQL: &str = "SELECT id, agent_id, name, prompt, schedule, next_run_at, \
                                        wake_check, deliver, enabled_toolsets, enabled, created_at, chat \
                                 FROM cron_jobs WHERE id = ?1";

pub async fn list_for_agent(pool: &SqlitePool, agent_id: AgentId) -> Result<Vec<CronJob>> {
    let rows: Vec<CronJobRow> = sqlx::query_as::<_, CronJobRow>(
        "SELECT id, agent_id, name, prompt, schedule, next_run_at, wake_check, deliver, \
                enabled_toolsets, enabled, created_at, chat \
         FROM cron_jobs WHERE agent_id = ?1 ORDER BY created_at",
    )
    .bind(agent_id.to_string())
    .fetch_all(pool)
    .await?;
    Ok(readable(rows))
}

/// The jobs of `rows` that can be read; a job whose stored values do not
/// parse (a time zone a later tz database dropped, say) is logged and
/// left out, so it cannot stop every other job.
fn readable(rows: Vec<CronJobRow>) -> Vec<CronJob> {
    rows.into_iter()
        .filter_map(|row| {
            let id = row.id.clone();
            CronJob::try_from(row)
                .map_err(|e| tracing::warn!(job_id = %id, error = %e, "skipping a cron job that cannot be read"))
                .ok()
        })
        .collect()
}

/// Jobs whose `next_run_at <= now` and that are still enabled. Bounded result
/// set to keep one busy tenant from monopolising a tick. Not those of someone
/// whose account is disabled: their agents do not run, and neither do their
/// scripts on the host.
pub async fn list_due(pool: &SqlitePool, now: DateTime<Utc>, limit: u32) -> Result<Vec<CronJob>> {
    let rows: Vec<CronJobRow> = sqlx::query_as::<_, CronJobRow>(
        "SELECT id, agent_id, name, prompt, schedule, next_run_at, wake_check, deliver, \
                enabled_toolsets, enabled, created_at, chat \
         FROM cron_jobs \
         WHERE enabled = 1 AND next_run_at <= ?1 \
           AND NOT EXISTS (SELECT 1 FROM agents a JOIN users u ON u.id = a.owner_id \
                           WHERE a.id = cron_jobs.agent_id AND u.disabled_at IS NOT NULL) \
         ORDER BY next_run_at LIMIT ?2",
    )
    .bind(now.to_rfc3339())
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(readable(rows))
}

/// Apply the post-run state transition: advance `next_run_at` for recurring
/// schedules (see [`Schedule::advance_from`]), or set `enabled = 0` for
/// completed one-shot jobs.
pub async fn advance_after_run(pool: &SqlitePool, job: &CronJob, now: DateTime<Utc>) -> Result<()> {
    if let Some(next) = job.schedule.advance_from(job.next_run_at, now) {
        sqlx::query("UPDATE cron_jobs SET next_run_at = ?1 WHERE id = ?2")
            .bind(next.to_rfc3339())
            .bind(job.id.to_string())
            .execute(pool)
            .await?;
    } else {
        sqlx::query("UPDATE cron_jobs SET enabled = 0 WHERE id = ?1")
            .bind(job.id.to_string())
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Mark one-shot `id` as run at `at`: its time becomes `at` and it is
/// disabled, so it is done (issue #236), as one that ran at its time is.
pub async fn finish_one_shot(pool: &SqlitePool, id: CronJobId, at: DateTime<Utc>) -> Result<()> {
    let schedule = Schedule::At { instant: at };
    sqlx::query("UPDATE cron_jobs SET schedule = ?1, next_run_at = ?2, enabled = 0 WHERE id = ?3")
        .bind(schedule.encode())
        .bind(at.to_rfc3339())
        .bind(id.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn set_enabled(pool: &SqlitePool, id: CronJobId, enabled: bool) -> Result<()> {
    let res = sqlx::query("UPDATE cron_jobs SET enabled = ?1 WHERE id = ?2")
        .bind(i32::from(enabled))
        .bind(id.to_string())
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// Deliver `agent_id`'s jobs made in `chat` to `deliver` from now on (a
/// chat moved to the web: `webchat`).
pub async fn redeliver_chat(
    pool: &SqlitePool,
    agent_id: AgentId,
    chat: &str,
    deliver: &str,
) -> Result<u64> {
    let res = sqlx::query("UPDATE cron_jobs SET deliver = ?3 WHERE agent_id = ?1 AND chat = ?2")
        .bind(agent_id.to_string())
        .bind(chat)
        .bind(deliver)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

/// Unlink `agent_id`'s jobs from `chat`, which was deleted.
pub async fn forget_chat(pool: &SqlitePool, agent_id: AgentId, chat: &str) -> Result<()> {
    sqlx::query("UPDATE cron_jobs SET chat = NULL WHERE agent_id = ?1 AND chat = ?2")
        .bind(agent_id.to_string())
        .bind(chat)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete(pool: &SqlitePool, id: CronJobId) -> Result<()> {
    let res = sqlx::query("DELETE FROM cron_jobs WHERE id = ?1")
        .bind(id.to_string())
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

#[derive(Debug, sqlx::FromRow)]
struct CronJobRow {
    id: String,
    agent_id: String,
    name: String,
    prompt: String,
    schedule: String,
    next_run_at: DateTime<Utc>,
    wake_check: Option<String>,
    deliver: String,
    enabled_toolsets: String,
    enabled: i32,
    created_at: DateTime<Utc>,
    chat: Option<String>,
}

impl TryFrom<CronJobRow> for CronJob {
    type Error = DbError;
    fn try_from(r: CronJobRow) -> Result<Self> {
        let toolsets: Vec<String> =
            serde_json::from_str(&r.enabled_toolsets).map_err(|e| DbError::InvalidValue {
                column: "cron_jobs.enabled_toolsets",
                message: e.to_string(),
            })?;
        Ok(Self {
            id: CronJobId::from_uuid(parse_db_uuid(&r.id, "cron_jobs.id")?),
            agent_id: AgentId::from_uuid(parse_db_uuid(&r.agent_id, "cron_jobs.agent_id")?),
            name: r.name,
            prompt: r.prompt,
            schedule: Schedule::parse(&r.schedule)?,
            next_run_at: r.next_run_at,
            wake_check: r.wake_check,
            deliver: r.deliver,
            enabled_toolsets: toolsets,
            enabled: r.enabled != 0,
            created_at: r.created_at,
            chat: r.chat,
        })
    }
}

// ---- cron_runs ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Success,
    Skipped,
    Error,
}

impl RunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Skipped => "skipped",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CronRun {
    pub job_id: CronJobId,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub output_path: String,
    pub silent: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewCronRun<'a> {
    pub job_id: CronJobId,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub output_path: &'a str,
    pub silent: bool,
    pub error: Option<&'a str>,
}

pub async fn record_run(pool: &SqlitePool, new: NewCronRun<'_>) -> Result<()> {
    sqlx::query(
        "INSERT INTO cron_runs (id, job_id, started_at, finished_at, output_path, silent, error) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )
    .bind(uuid::Uuid::now_v7().to_string())
    .bind(new.job_id.to_string())
    .bind(new.started_at.to_rfc3339())
    .bind(new.finished_at.map(|t| t.to_rfc3339()))
    .bind(new.output_path)
    .bind(i32::from(new.silent))
    .bind(new.error)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn list_runs_for_job(
    pool: &SqlitePool,
    job_id: CronJobId,
    limit: u32,
) -> Result<Vec<CronRun>> {
    let rows: Vec<CronRunRow> = sqlx::query_as::<_, CronRunRow>(
        "SELECT job_id, started_at, finished_at, output_path, silent, error \
         FROM cron_runs WHERE job_id = ?1 ORDER BY started_at DESC LIMIT ?2",
    )
    .bind(job_id.to_string())
    .bind(limit)
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(CronRun::try_from).collect()
}

#[derive(Debug, sqlx::FromRow)]
struct CronRunRow {
    job_id: String,
    started_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    output_path: String,
    silent: i32,
    error: Option<String>,
}

impl TryFrom<CronRunRow> for CronRun {
    type Error = DbError;
    fn try_from(r: CronRunRow) -> Result<Self> {
        Ok(Self {
            job_id: CronJobId::from_uuid(parse_db_uuid(&r.job_id, "cron_runs.job_id")?),
            started_at: r.started_at,
            finished_at: r.finished_at,
            output_path: r.output_path,
            silent: r.silent != 0,
            error: r.error,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn calendar_schedules_round_trip_and_advance() {
        let raw = "cron:Asia/Shanghai 0 8 * * *";
        let s = Schedule::parse(raw).expect("parse");
        assert_eq!(s.encode(), raw);
        let at = |t: &str| t.parse::<DateTime<Utc>>().unwrap();
        // Due 08:00 local (00:00 UTC), fired late: the next run is tomorrow.
        assert_eq!(
            s.advance_from(at("2026-11-15T00:00:00Z"), at("2026-11-15T00:03:00Z")),
            Some(at("2026-11-16T00:00:00Z"))
        );
        // Down for two days: the missed runs are skipped.
        assert_eq!(
            s.advance_from(at("2026-11-15T00:00:00Z"), at("2026-11-17T05:00:00Z")),
            Some(at("2026-11-18T00:00:00Z"))
        );
        assert!(Schedule::parse("cron:Nowhere 0 8 * * *").is_err());
        assert!(Schedule::parse("cron:UTC 0 8 * *").is_err());
    }
    use crate::connect_in_memory;
    use crate::repo::agents::{NewAgent, create as create_agent};
    use crate::repo::users::{NewUser, create as create_user};

    async fn fixture() -> (SqlitePool, AgentId) {
        let pool = connect_in_memory().await.expect("db");
        let user = create_user(&pool, NewUser { display_name: "u" })
            .await
            .expect("user");
        let agent = create_agent(
            &pool,
            NewAgent {
                owner_id: user.id,
                team_id: None,
                name: "alpha",
                config: serde_json::json!({}),
            },
        )
        .await
        .expect("agent");
        (pool, agent.id)
    }

    #[test]
    fn schedule_parse_round_trip() {
        for s in [
            Schedule::Interval { seconds: 300 },
            Schedule::At {
                instant: DateTime::parse_from_rfc3339("2026-12-01T09:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            },
        ] {
            let encoded = s.encode();
            let parsed = Schedule::parse(&encoded).expect("parse");
            assert_eq!(parsed, s);
        }
    }

    #[test]
    fn schedule_rejects_zero_interval() {
        let err = Schedule::parse("interval:0").expect_err("should fail");
        assert!(err.to_string().contains(">= 1"));
    }

    #[test]
    fn schedule_rejects_bad_at_format() {
        assert!(Schedule::parse("at:not-a-date").is_err());
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn advance_interval_adds_seconds() {
        let s = Schedule::Interval { seconds: 90 };
        let slot = at("2026-05-01T12:00:00Z");
        assert_eq!(s.advance_from(slot, slot), Some(at("2026-05-01T12:01:30Z")));
    }

    #[test]
    fn a_late_run_keeps_the_job_on_its_interval() {
        // A 60 s job noticed by a tick 59.9 s after its slot must be due at
        // the next tick, not a minute after it.
        let s = Schedule::Interval { seconds: 60 };
        let slot = at("2026-05-01T12:00:00Z");
        let fired = at("2026-05-01T12:00:59.900Z");
        assert_eq!(
            s.advance_from(slot, fired),
            Some(at("2026-05-01T12:01:00Z"))
        );
    }

    #[test]
    fn a_slot_that_came_due_after_the_run_is_skipped() {
        // Only the scheduler's tick time keeps this from happening to a
        // delayed dispatch (see the gateway's `dispatch`).
        let s = Schedule::Interval { seconds: 60 };
        let slot = at("2026-05-01T12:00:00Z");
        let fired = at("2026-05-01T12:01:00.200Z");
        assert_eq!(
            s.advance_from(slot, fired),
            Some(at("2026-05-01T12:02:00Z"))
        );
    }

    #[test]
    fn an_interval_past_the_timestamp_range_ends_the_job() {
        let s = Schedule::Interval {
            seconds: i64::MAX / 2,
        };
        let slot = at("2026-05-01T12:00:00Z");
        assert_eq!(s.advance_from(slot, slot), None);
    }

    #[test]
    fn slots_missed_while_down_are_skipped() {
        let s = Schedule::Interval { seconds: 3600 };
        let slot = at("2026-05-01T12:00:00Z");
        let fired = at("2026-05-01T15:30:00Z");
        assert_eq!(
            s.advance_from(slot, fired),
            Some(at("2026-05-01T16:00:00Z"))
        );
        // Exactly on a later slot: that slot has run, the next one follows.
        let fired = at("2026-05-01T15:00:00Z");
        assert_eq!(
            s.advance_from(slot, fired),
            Some(at("2026-05-01T16:00:00Z"))
        );
    }

    #[test]
    fn a_slot_in_the_future_still_advances_one_interval() {
        // The run is never earlier than its slot, but the clock can step back.
        let s = Schedule::Interval { seconds: 60 };
        let slot = at("2026-05-01T12:00:00Z");
        let fired = at("2026-05-01T11:59:00Z");
        assert_eq!(
            s.advance_from(slot, fired),
            Some(at("2026-05-01T12:01:00Z"))
        );
    }

    #[test]
    fn advance_at_returns_none() {
        let s = Schedule::At {
            instant: at("2026-05-01T12:00:00Z"),
        };
        assert!(s.advance_from(Utc::now(), Utc::now()).is_none());
    }

    #[tokio::test]
    async fn create_then_find() {
        let (pool, agent_id) = fixture().await;
        let now = Utc::now();
        let job = create(
            &pool,
            NewCronJob {
                chat: None,
                agent_id,
                name: "morning email",
                prompt: "summarise unread emails",
                schedule: &Schedule::Interval { seconds: 3600 },
                next_run_at: now,
                wake_check: None,
                deliver: "broadcast",
                enabled_toolsets: &[],
            },
        )
        .await
        .expect("create");
        assert_eq!(job.name, "morning email");
        let found = find_by_id(&pool, job.id)
            .await
            .expect("find")
            .expect("some");
        assert_eq!(found.id, job.id);
    }

    #[tokio::test]
    async fn nothing_is_due_of_someone_who_left() {
        let (pool, _) = fixture().await;
        let left = create_user(
            &pool,
            NewUser {
                display_name: "left",
            },
        )
        .await
        .expect("user")
        .id;
        let agent_id = create_agent(
            &pool,
            NewAgent {
                owner_id: left,
                team_id: None,
                name: "theirs",
                config: serde_json::json!({}),
            },
        )
        .await
        .expect("agent")
        .id;
        create(
            &pool,
            NewCronJob {
                chat: None,
                agent_id,
                name: "theirs",
                prompt: "p",
                schedule: &Schedule::Interval { seconds: 60 },
                next_run_at: Utc::now() - ChronoDuration::seconds(60),
                wake_check: Some("curl example.com"),
                deliver: "broadcast",
                enabled_toolsets: &[],
            },
        )
        .await
        .unwrap();
        assert_eq!(list_due(&pool, Utc::now(), 10).await.unwrap().len(), 1);
        crate::repo::logins::set_disabled(&pool, left, true, false)
            .await
            .unwrap();
        assert!(list_due(&pool, Utc::now(), 10).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn list_due_filters_by_time_and_enabled() {
        let (pool, agent_id) = fixture().await;
        let past = Utc::now() - ChronoDuration::seconds(60);
        let future = Utc::now() + ChronoDuration::seconds(3600);

        let due = create(
            &pool,
            NewCronJob {
                chat: None,
                agent_id,
                name: "due",
                prompt: "p",
                schedule: &Schedule::Interval { seconds: 60 },
                next_run_at: past,
                wake_check: None,
                deliver: "broadcast",
                enabled_toolsets: &[],
            },
        )
        .await
        .unwrap();
        let _not_yet = create(
            &pool,
            NewCronJob {
                chat: None,
                agent_id,
                name: "later",
                prompt: "p",
                schedule: &Schedule::Interval { seconds: 60 },
                next_run_at: future,
                wake_check: None,
                deliver: "broadcast",
                enabled_toolsets: &[],
            },
        )
        .await
        .unwrap();

        let hits = list_due(&pool, Utc::now(), 100).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, due.id);
    }

    #[tokio::test]
    async fn advance_after_run_updates_recurring_disables_one_shot() {
        let (pool, agent_id) = fixture().await;
        let now = Utc::now();

        let recurring = create(
            &pool,
            NewCronJob {
                chat: None,
                agent_id,
                name: "rec",
                prompt: "p",
                schedule: &Schedule::Interval { seconds: 60 },
                next_run_at: now,
                wake_check: None,
                deliver: "broadcast",
                enabled_toolsets: &[],
            },
        )
        .await
        .unwrap();
        advance_after_run(&pool, &recurring, now + ChronoDuration::seconds(30))
            .await
            .unwrap();
        let after = find_by_id(&pool, recurring.id).await.unwrap().unwrap();
        assert!(after.enabled);
        assert_eq!(
            after.next_run_at.timestamp_millis(),
            (recurring.next_run_at + ChronoDuration::seconds(60)).timestamp_millis(),
            "advanced from the slot, not from the run"
        );

        let one_shot = create(
            &pool,
            NewCronJob {
                chat: None,
                agent_id,
                name: "one",
                prompt: "p",
                schedule: &Schedule::At { instant: now },
                next_run_at: now,
                wake_check: None,
                deliver: "broadcast",
                enabled_toolsets: &[],
            },
        )
        .await
        .unwrap();
        advance_after_run(&pool, &one_shot, now).await.unwrap();
        let after = find_by_id(&pool, one_shot.id).await.unwrap().unwrap();
        assert!(!after.enabled, "one-shot should be disabled after firing");
    }

    #[tokio::test]
    async fn record_run_then_list() {
        let (pool, agent_id) = fixture().await;
        let job = create(
            &pool,
            NewCronJob {
                chat: None,
                agent_id,
                name: "n",
                prompt: "p",
                schedule: &Schedule::Interval { seconds: 60 },
                next_run_at: Utc::now(),
                wake_check: None,
                deliver: "broadcast",
                enabled_toolsets: &[],
            },
        )
        .await
        .unwrap();

        let started = Utc::now();
        record_run(
            &pool,
            NewCronRun {
                job_id: job.id,
                started_at: started,
                finished_at: Some(started + ChronoDuration::seconds(2)),
                output_path: "/tmp/cron-output.md",
                silent: false,
                error: None,
            },
        )
        .await
        .unwrap();
        record_run(
            &pool,
            NewCronRun {
                job_id: job.id,
                started_at: started + ChronoDuration::seconds(60),
                finished_at: None,
                output_path: "",
                silent: true,
                error: Some("timed out"),
            },
        )
        .await
        .unwrap();

        let runs = list_runs_for_job(&pool, job.id, 10).await.unwrap();
        assert_eq!(runs.len(), 2);
        // DESC by started_at: timed-out run is more recent.
        assert!(runs[0].error.is_some());
        assert!(runs[1].error.is_none());
    }
}
