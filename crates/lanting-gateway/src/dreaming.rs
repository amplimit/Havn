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

use lanting_core::{AgentId, UserId};
use lanting_db::repo::{agents, audit};
use lanting_proto::{DataQuery, DreamingDue, OwnerSave, OwnerSet};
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
    use lanting_proto::{AdminOutcome, GatewayToAgent};
    use lanting_spawner::AgentHandle;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// Each dreaming question a runtime was asked: by whom, whether to
    /// start, when a pass is due, and what the owner set.
    type Asked = Arc<Mutex<Vec<(AgentId, bool, Option<DreamingDue>, OwnerSet)>>>;

    /// What a runtime answers: to a question that starts nothing, and to
    /// one that starts a pass.
    struct Answers {
        status: Value,
        start: Value,
    }

    fn due_and_starts() -> Answers {
        Answers {
            status: json!({"due": true, "running": false}),
            start: json!({"started": true}),
        }
    }

    /// An agent of `owner`'s with `config`, connected, whose runtime notes
    /// each dreaming question in `asked` and answers it with `answers`.
    async fn dreaming_agent(
        state: &AppState,
        owner: UserId,
        name: &str,
        config: Value,
        answers: Answers,
        asked: &Asked,
    ) -> AgentId {
        let agent = agents::create(
            &state.db,
            agents::NewAgent {
                owner_id: owner,
                team_id: None,
                name,
                config,
            },
        )
        .await
        .unwrap()
        .id;
        state.registry.register(AgentHandle::new(agent, 1)).await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        state.registry.attach(agent, tx).await.expect("attach");
        let rpc = state.admin_rpc.clone();
        let asked = Arc::clone(asked);
        tokio::spawn(async move {
            while let Some(frame) = rx.recv().await {
                let GatewayToAgent::DataRequest(req) = frame else {
                    continue;
                };
                let DataQuery::Dreaming {
                    start,
                    when_due,
                    owner_set,
                } = req.query
                else {
                    continue;
                };
                asked
                    .lock()
                    .unwrap()
                    .push((agent, start, when_due, owner_set));
                let details = if start {
                    answers.start.clone()
                } else {
                    answers.status.clone()
                };
                rpc.resolve(agent, &req.request_id, AdminOutcome::Ok { details })
                    .await;
            }
        });
        agent
    }

    /// The questions `agent` was asked: whether each starts a pass, and
    /// what the owner set sent with it.
    fn asked_of(asked: &Asked, agent: AgentId) -> Vec<(bool, OwnerSet)> {
        asked
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, ..)| *id == agent)
            .map(|(_, start, _, owner_set)| (*start, owner_set.clone()))
            .collect()
    }

    async fn started_audited(state: &AppState, agent: AgentId) -> Vec<audit::AuditEntry> {
        audit::of_agent(&state.db, agent, "memory.dreaming.started")
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_pass_starts_where_one_is_due_and_none_is_running() {
        let (state, owner) = crate::auth::tests::state_with(false).await;
        let someone = lanting_db::repo::users::create(
            &state.db,
            lanting_db::repo::users::NewUser {
                display_name: "someone",
            },
        )
        .await
        .unwrap()
        .id;
        let asked = Asked::default();
        let due = dreaming_agent(&state, owner, "due", json!({}), due_and_starts(), &asked).await;
        let rested = dreaming_agent(
            &state,
            owner,
            "rested",
            json!({}),
            Answers {
                status: json!({"due": false}),
                start: json!({"started": true}),
            },
            &asked,
        )
        .await;
        let running = dreaming_agent(
            &state,
            owner,
            "running",
            json!({}),
            Answers {
                status: json!({"due": true, "running": true}),
                start: json!({"started": true}),
            },
            &asked,
        )
        .await;
        // A runtime that does not say is taken as due; one that starts
        // nothing is not audited.
        let silent = dreaming_agent(
            &state,
            owner,
            "silent",
            json!({}),
            Answers {
                status: json!({}),
                start: json!({"started": false}),
            },
            &asked,
        )
        .await;
        let off = dreaming_agent(
            &state,
            owner,
            "off",
            json!({"dreaming": {"every_hours": 0}}),
            due_and_starts(),
            &asked,
        )
        .await;
        let stopped = agents::create(
            &state.db,
            agents::NewAgent {
                owner_id: owner,
                team_id: None,
                name: "stopped",
                config: json!({}),
            },
        )
        .await
        .unwrap()
        .id;
        state.registry.register(AgentHandle::new(stopped, 2)).await;

        for (by, action, details) in [
            (owner, "memory.saved", json!({"key": "user.name"})),
            (someone, "memory.saved", json!({"key": "user.city"})),
            (owner, "memory.undone", json!({"before": "row-0"})),
        ] {
            crate::audit::record_agent_action(&state.db, by, due, action, details).await;
        }

        tick_once(&state, 0).await;

        let when = Some(DreamingDue {
            every_hours: 24,
            idle_minutes: 60,
        });
        assert!(
            asked
                .lock()
                .unwrap()
                .iter()
                .all(|(_, _, when_due, _)| *when_due == when)
        );
        // What the owner set is sent with the start only.
        let of_due = asked_of(&asked, due);
        assert_eq!(of_due.len(), 2, "{of_due:?}");
        assert_eq!(of_due[0], (false, OwnerSet::default()));
        let (start, set) = &of_due[1];
        assert!(*start);
        assert_eq!(
            set.saved.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
            ["user.name"]
        );
        assert_eq!(set.brought_back, ["row-0"]);

        for agent in [rested, running] {
            assert_eq!(
                asked_of(&asked, agent),
                [(false, OwnerSet::default())],
                "{agent}"
            );
        }
        assert_eq!(
            asked_of(&asked, silent),
            [(false, OwnerSet::default()), (true, OwnerSet::default())]
        );
        for agent in [off, stopped] {
            assert!(asked_of(&asked, agent).is_empty(), "{agent}");
        }

        let audited = started_audited(&state, due).await;
        assert_eq!(audited.len(), 1);
        assert_eq!(audited[0].user_id, owner);
        assert_eq!(audited[0].details, json!({"by": "schedule"}));
        for agent in [rested, running, silent, off, stopped] {
            assert!(started_audited(&state, agent).await.is_empty(), "{agent}");
        }
    }

    #[tokio::test]
    async fn a_tick_starts_at_most_its_cap_and_each_round_starts_with_others() {
        let (state, owner) = crate::auth::tests::state_with(false).await;
        let asked = Asked::default();
        let mut all = Vec::new();
        for n in 0..MAX_STARTS_PER_TICK + 2 {
            all.push(
                dreaming_agent(
                    &state,
                    owner,
                    &format!("a{n}"),
                    json!({}),
                    due_and_starts(),
                    &asked,
                )
                .await,
            );
        }
        all.sort_unstable_by_key(ToString::to_string);
        let started = |asked: &Asked| -> Vec<AgentId> {
            asked
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, start, ..)| *start)
                .map(|(id, ..)| *id)
                .collect()
        };

        tick_once(&state, 0).await;
        assert_eq!(started(&asked), all[..MAX_STARTS_PER_TICK]);
        // Those past the cap wait for the next tick, not asked at all.
        for agent in &all[MAX_STARTS_PER_TICK..] {
            assert!(asked_of(&asked, *agent).is_empty(), "{agent}");
        }

        asked.lock().unwrap().clear();
        tick_once(&state, 1).await;
        let mut turn = all.clone();
        turn.rotate_left(MAX_STARTS_PER_TICK % all.len());
        assert_eq!(started(&asked), turn[..MAX_STARTS_PER_TICK]);
        // Those left out last round go first.
        assert_eq!(started(&asked)[..2], all[MAX_STARTS_PER_TICK..]);

        let mut audited = 0;
        for agent in &all {
            audited += started_audited(&state, *agent).await.len();
        }
        assert_eq!(audited, 2 * MAX_STARTS_PER_TICK);
    }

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
        let dir = std::env::temp_dir().join(format!("lanting-dreaming-{}", uuid::Uuid::now_v7()));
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
