//! The dreaming schedule (issue #336). Every [`TICK`], each running agent
//! whose `config.dreaming` does not turn it off is asked to start a
//! dreaming pass if one is due. The agent decides, as it knows when it last
//! ran one, when it last had a message, and whether the owner wrote since.
//!
//! `config.dreaming.every_hours`: how often at most, `0` for never;
//! [`DEFAULT_EVERY_HOURS`] when absent. `config.dreaming.idle_minutes`: how
//! long without a message first; [`DEFAULT_IDLE_MINUTES`] when absent.

use std::time::Duration;

use havn_db::repo::agents;
use havn_proto::{DataQuery, DreamingDue};
use tracing::{debug, info};

use crate::AppState;

/// How often running agents are asked.
pub const TICK: Duration = Duration::from_secs(15 * 60);
pub const DEFAULT_EVERY_HOURS: u32 = 24;
pub const DEFAULT_IDLE_MINUTES: u32 = 60;
/// The longest an owner may set either to: 30 days, and a week.
pub const MAX_EVERY_HOURS: u32 = 30 * 24;
pub const MAX_IDLE_MINUTES: u32 = 7 * 24 * 60;

/// When an agent with `config` is due a pass, or `None` when its passes
/// are turned off.
#[must_use]
pub fn due_of(config: &serde_json::Value) -> Option<DreamingDue> {
    let dreaming = config.get("dreaming");
    let number = |name: &str, default: u32, max: u32| {
        dreaming
            .and_then(|d| d.get(name))
            .and_then(serde_json::Value::as_u64)
            .map_or(default, |n| u32::try_from(n).unwrap_or(max).min(max))
    };
    let every_hours = number("every_hours", DEFAULT_EVERY_HOURS, MAX_EVERY_HOURS);
    (every_hours > 0).then(|| DreamingDue {
        every_hours,
        idle_minutes: number("idle_minutes", DEFAULT_IDLE_MINUTES, MAX_IDLE_MINUTES),
    })
}

/// Rejects a `config.dreaming` the schedule would not read as meant.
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

/// Ask running agents to start a pass when due, every [`TICK`].
pub async fn run(state: AppState) {
    let mut interval = tokio::time::interval(TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        tick_once(&state).await;
    }
}

async fn tick_once(state: &AppState) {
    let connected: Vec<_> = state
        .registry
        .list()
        .await
        .into_iter()
        .filter(|a| a.connected)
        .map(|a| a.agent_id)
        .collect();
    for agent_id in connected {
        let Ok(Some(agent)) = agents::find_by_id(&state.db, agent_id).await else {
            continue;
        };
        let Some(when) = due_of(&agent.config) else {
            continue;
        };
        let asked: Result<serde_json::Value, _> = crate::api::agents::agent_data(
            state,
            agent.owner_id,
            agent_id,
            DataQuery::Dreaming {
                start: true,
                when_due: Some(when),
            },
            false,
        )
        .await;
        match asked {
            Ok(status) if status.get("started") == Some(&serde_json::Value::Bool(true)) => {
                info!(%agent_id, "dreaming pass started on schedule");
            }
            Ok(_) => {}
            Err(e) => debug!(%agent_id, error = ?e, "could not ask the agent about dreaming"),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    #[test]
    fn passes_are_daily_after_an_hour_unless_set() {
        assert_eq!(
            due_of(&json!({})),
            Some(DreamingDue {
                every_hours: 24,
                idle_minutes: 60
            })
        );
        assert_eq!(due_of(&json!({"dreaming": {"every_hours": 0}})), None);
        assert_eq!(
            due_of(&json!({"dreaming": {"every_hours": 168, "idle_minutes": 0}})),
            Some(DreamingDue {
                every_hours: 168,
                idle_minutes: 0
            })
        );
        assert_eq!(
            due_of(&json!({"dreaming": {"every_hours": 100_000}})).map(|d| d.every_hours),
            Some(MAX_EVERY_HOURS)
        );
    }

    #[test]
    fn settings_are_checked() {
        assert!(check(None).is_ok());
        assert!(check(Some(&json!(null))).is_ok());
        assert!(check(Some(&json!({"every_hours": 72, "idle_minutes": 30}))).is_ok());
        assert!(check(Some(&json!({"every_hours": 0}))).is_ok());
        assert!(check(Some(&json!({"every_hours": -1}))).is_err());
        assert!(check(Some(&json!({"every_hours": 1.5}))).is_err());
        assert!(check(Some(&json!({"every_hours": MAX_EVERY_HOURS + 1}))).is_err());
        assert!(check(Some(&json!({"often": 1}))).is_err());
        assert!(check(Some(&json!("daily"))).is_err());
    }
}
