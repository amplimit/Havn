//! The dreaming schedule (issue #336). Every [`TICK`], each running agent
//! whose passes are not off is asked to start a dreaming pass if one is
//! due. The agent decides, as it knows when it last ran one, when it last
//! had a message, and whether the owner wrote since.
//!
//! How often at most (`every_hours`, `0` for never) and after how long
//! without a message (`idle_minutes`): the agent's `config.dreaming`, each
//! one it sets, else the gateway's `[dreaming]`, which the dashboard's
//! settings page changes ([`Defaults`]).
//!
//! What the audit log shows the owner set in the agent's memory is read,
//! and sent, only when the agent says a pass is due (issue #412).

use std::collections::BTreeMap;
use std::time::Duration;

use havn_core::{AgentId, UserId};
use havn_db::repo::{agents, audit};
use havn_proto::{DataQuery, DreamingDue, OwnerSave, OwnerSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::SqlitePool;
use tracing::{info, warn};

use crate::AppState;

/// How often running agents are asked.
pub const TICK: Duration = Duration::from_secs(15 * 60);
/// Passes the schedule starts in one tick, at most.
pub const MAX_STARTS_PER_TICK: usize = 4;
/// How long one agent is waited for: a stuck one does not hold up the rest.
const ASK_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest either may be set to: 30 days, and a week.
pub const MAX_EVERY_HOURS: u32 = 30 * 24;
pub const MAX_IDLE_MINUTES: u32 = 7 * 24 * 60;

/// `[dreaming]`: passes' defaults for agents that set none.
///
/// ```toml
/// [dreaming]
/// every_hours = 24   # 0: no passes unless an agent sets its own
/// idle_minutes = 60
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Defaults {
    pub every_hours: u32,
    pub idle_minutes: u32,
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            every_hours: 24,
            idle_minutes: 60,
        }
    }
}

impl Defaults {
    /// Within the longest allowed.
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            every_hours: self.every_hours.min(MAX_EVERY_HOURS),
            idle_minutes: self.idle_minutes.min(MAX_IDLE_MINUTES),
        }
    }

    pub fn check(self) -> Result<(), String> {
        if self.every_hours > MAX_EVERY_HOURS {
            return Err(format!("every_hours is at most {MAX_EVERY_HOURS}"));
        }
        if self.idle_minutes > MAX_IDLE_MINUTES {
            return Err(format!("idle_minutes is at most {MAX_IDLE_MINUTES}"));
        }
        Ok(())
    }
}

/// When an agent with `config` is due a pass, each setting its own or
/// `defaults`', or `None` when its passes are off.
#[must_use]
pub fn due_of(config: &serde_json::Value, defaults: Defaults) -> Option<DreamingDue> {
    let dreaming = config.get("dreaming");
    let number = |name: &str, default: u32, max: u32| {
        dreaming
            .and_then(|d| d.get(name))
            .and_then(serde_json::Value::as_u64)
            .map_or(default, |n| u32::try_from(n).unwrap_or(max))
            .min(max)
    };
    let every_hours = number("every_hours", defaults.every_hours, MAX_EVERY_HOURS);
    (every_hours > 0).then(|| DreamingDue {
        every_hours,
        idle_minutes: number("idle_minutes", defaults.idle_minutes, MAX_IDLE_MINUTES),
    })
}

/// Rejects an agent's `config.dreaming` the schedule would not read as
/// meant. A setting left out is the gateway's.
pub fn check(raw: Option<&serde_json::Value>) -> Result<(), String> {
    let Some(raw) = raw else {
        return Ok(());
    };
    if raw.is_null() {
        return Ok(());
    }
    let Some(fields) = raw.as_object() else {
        return Err("config.dreaming must be an object".into());
    };
    for (name, value) in fields {
        let max = match name.as_str() {
            "every_hours" => MAX_EVERY_HOURS,
            "idle_minutes" => MAX_IDLE_MINUTES,
            _ => return Err(format!("config.dreaming.{name} is not a setting")),
        };
        if !value.as_u64().is_some_and(|n| n <= u64::from(max)) {
            return Err(format!(
                "config.dreaming.{name} must be a whole number from 0 to {max}"
            ));
        }
    }
    Ok(())
}

/// What the audit log shows `owner` set in the memory of agent `agent_id`
/// (issue #408): the keys they saved, each with its last save, and the
/// entries they brought back. Sent with each start, so that what they set
/// before the runtime noted it itself is left alone too; `None` when the
/// log cannot be read, and then no pass starts.
pub async fn owner_set(db: &SqlitePool, agent_id: AgentId, owner: UserId) -> Option<OwnerSet> {
    let rows = |action: &'static str| async move {
        match audit::of_agent(db, agent_id, action).await {
            Ok(rows) => Some(
                rows.into_iter()
                    .filter(|r| r.user_id == owner)
                    .collect::<Vec<_>>(),
            ),
            Err(e) => {
                warn!(%agent_id, error = %e, action, "dreaming: could not read the audit log");
                None
            }
        }
    };
    let mut saved = BTreeMap::new();
    for row in rows("memory.saved").await? {
        if let Some(key) = row.details.get("key").and_then(serde_json::Value::as_str) {
            saved.insert(key.to_string(), row.created_at);
        }
    }
    let brought_back = rows("memory.undone")
        .await?
        .into_iter()
        .filter_map(|row| Some(row.details.get("before")?.as_str()?.to_string()))
        .collect();
    Some(OwnerSet {
        saved: saved
            .into_iter()
            .map(|(key, at)| OwnerSave { key, at })
            .collect(),
        brought_back,
    })
}

/// Ask running agents to start a pass when due, every [`TICK`].
pub async fn run(state: AppState) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut round: usize = 0;
    loop {
        interval.tick().await;
        tick_once(&state, round).await;
        round = round.wrapping_add(1);
    }
}

/// Round `round`: each starts with another agent, so that the cap does
/// not keep giving its slots to the same ones.
async fn tick_once(state: &AppState, round: usize) {
    let defaults = **state.dreaming.load();
    let mut started = 0;
    let mut connected: Vec<_> = state
        .registry
        .list()
        .await
        .into_iter()
        .filter(|a| a.connected)
        .map(|a| a.agent_id)
        .collect();
    connected.sort_unstable_by_key(ToString::to_string);
    if !connected.is_empty() {
        let len = connected.len();
        connected.rotate_left(round.wrapping_mul(MAX_STARTS_PER_TICK) % len);
    }
    for agent_id in connected {
        // The others wait for the next tick, so that agents due at once
        // (after an upgrade, say) do not all call their models together.
        if started == MAX_STARTS_PER_TICK {
            break;
        }
        let Ok(Some(agent)) = agents::find_by_id(&state.db, agent_id).await else {
            continue;
        };
        let Some(when) = due_of(&agent.config, defaults) else {
            continue;
        };
        let ask = |start: bool, owner_set: OwnerSet| {
            crate::api::agents::agent_data_within::<Value>(
                state,
                agent.owner_id,
                agent_id,
                DataQuery::Dreaming {
                    start,
                    when_due: Some(when),
                    owner_set,
                },
                false,
                ASK_TIMEOUT,
            )
        };
        // Whether one is due first: what the owner set is read and sent
        // only then. A runtime that does not say is taken as due.
        match ask(false, OwnerSet::default()).await {
            Ok(status)
                if status.get("due") == Some(&Value::Bool(false))
                    || status.get("running") == Some(&Value::Bool(true)) =>
            {
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                warn!(%agent_id, error = ?e, "could not ask the agent about dreaming");
                continue;
            }
        }
        let Some(owner_set) = owner_set(&state.db, agent_id, agent.owner_id).await else {
            continue;
        };
        match ask(true, owner_set).await {
            Ok(status) if status.get("started") == Some(&Value::Bool(true)) => {
                started += 1;
                info!(%agent_id, "dreaming pass started on schedule");
                crate::audit::record_agent_action(
                    &state.db,
                    agent.owner_id,
                    agent_id,
                    "memory.dreaming.started",
                    serde_json::json!({ "by": "schedule" }),
                )
                .await;
            }
            Ok(_) => {}
            Err(e) => warn!(%agent_id, error = ?e, "could not ask the agent about dreaming"),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    #[test]
    fn an_agent_s_settings_override_the_gateway_s_one_by_one() {
        let daily = Defaults::default();
        assert_eq!(
            due_of(&json!({}), daily),
            Some(DreamingDue {
                every_hours: 24,
                idle_minutes: 60
            })
        );
        assert_eq!(
            due_of(&json!({"dreaming": {"every_hours": 0}}), daily),
            None
        );
        assert_eq!(
            due_of(&json!({"dreaming": {"idle_minutes": 0}}), daily),
            Some(DreamingDue {
                every_hours: 24,
                idle_minutes: 0
            })
        );
        let off = Defaults {
            every_hours: 0,
            idle_minutes: 30,
        };
        assert_eq!(due_of(&json!({}), off), None);
        assert_eq!(
            due_of(&json!({"dreaming": {"every_hours": 168}}), off),
            Some(DreamingDue {
                every_hours: 168,
                idle_minutes: 30
            })
        );
        assert_eq!(
            due_of(&json!({"dreaming": {"every_hours": 100_000}}), daily).map(|d| d.every_hours),
            Some(MAX_EVERY_HOURS)
        );
    }

    #[test]
    fn settings_are_checked() {
        assert!(check(None).is_ok());
        assert!(check(Some(&json!(null))).is_ok());
        assert!(check(Some(&json!({"every_hours": 72, "idle_minutes": 30}))).is_ok());
        assert!(check(Some(&json!({"every_hours": 0}))).is_ok());
        assert!(check(Some(&json!({}))).is_ok());
        assert!(check(Some(&json!({"every_hours": -1}))).is_err());
        assert!(check(Some(&json!({"every_hours": 1.5}))).is_err());
        assert!(check(Some(&json!({"every_hours": MAX_EVERY_HOURS + 1}))).is_err());
        assert!(check(Some(&json!({"often": 1}))).is_err());
        assert!(check(Some(&json!("daily"))).is_err());
        assert!(
            Defaults {
                every_hours: MAX_EVERY_HOURS + 1,
                idle_minutes: 0
            }
            .check()
            .is_err()
        );
        assert_eq!(
            Defaults {
                every_hours: MAX_EVERY_HOURS + 1,
                idle_minutes: MAX_IDLE_MINUTES + 1
            }
            .clamped(),
            Defaults {
                every_hours: MAX_EVERY_HOURS,
                idle_minutes: MAX_IDLE_MINUTES
            }
        );
    }

    #[test]
    fn the_defaults_are_written_to_the_config_file_and_read_back() {
        let dir = std::env::temp_dir().join(format!("havn-dreaming-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("config.toml");
        std::fs::write(&path, "listen = \"127.0.0.1:8080\"\n").expect("write");
        let set = Defaults {
            every_hours: 72,
            idle_minutes: 30,
        };
        crate::config::write_dreaming(&path, set).expect("write dreaming");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("listen = \"127.0.0.1:8080\""), "{text}");
        let read: toml::Value = toml::from_str(&text).expect("toml");
        let back: Defaults = read
            .get("dreaming")
            .cloned()
            .expect("[dreaming]")
            .try_into()
            .expect("defaults");
        assert_eq!(back, set);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
