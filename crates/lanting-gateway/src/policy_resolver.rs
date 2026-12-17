//! Per-agent policy resolution.
//!
//! `for_user` derives a user's policy from their team roles (or the
//! single-user default when they belong to no team); `for_team_member`
//! is the user's role policy in one team, which governs agents created in
//! that team. `for_session` adds the per-agent override
//! (`Agent.config["policy"]`): laid over the owner's policy, so it changes
//! only the keys it sets, and clamped to the owner's policy in multi-user
//! mode.
//!
//! The snapshot shipped to the runtime in the `Welcome` frame (and the
//! sandbox set up at spawn) is resolved once per agent connection, so
//! mid-session policy edits do not change the running runtime's tools or
//! sandbox. Gateway-side checks on each request (queries, LLM calls)
//! resolve the policy again and therefore see edits immediately.

use std::sync::OnceLock;

use lanting_core::policy::union;
use lanting_core::{Policy, TeamId, UserId};
use lanting_db::repo::agents::Agent;
use sqlx::SqlitePool;
use tracing::{info, warn};

/// The operator's `[network] blocked_domains`.
static OPERATOR_BLOCKED_DOMAINS: OnceLock<Vec<String>> = OnceLock::new();

/// Add `domains` to every agent's blocked domains, where no user, role or
/// override can remove them. Set once, at startup.
pub fn set_operator_blocked_domains(domains: Vec<String>) {
    let _ = OPERATOR_BLOCKED_DOMAINS.set(domains);
}

/// The operator's `[network] default_egress`.
static DEFAULT_EGRESS: OnceLock<String> = OnceLock::new();

pub fn set_default_egress(mode: String) {
    let _ = DEFAULT_EGRESS.set(mode);
}

/// `config` of a new agent with the operator's default network access
/// set in its policy override, unless the config sets egress itself.
#[must_use]
pub fn with_default_egress(config: serde_json::Value) -> serde_json::Value {
    with_egress_mode(config, DEFAULT_EGRESS.get().map_or("off", String::as_str))
}

fn with_egress_mode(mut config: serde_json::Value, mode: &str) -> serde_json::Value {
    if config
        .pointer("/policy/network_policy/egress_allowed")
        .is_some()
    {
        return config;
    }
    let (allowed, proxy) = match mode {
        "allowlist" => (true, true),
        "all" => (true, false),
        _ => return config,
    };
    if !config.is_object() {
        config = serde_json::json!({});
    }
    let network = config
        .as_object_mut()
        .map(|c| c.entry("policy").or_insert_with(|| serde_json::json!({})))
        .and_then(serde_json::Value::as_object_mut)
        .map(|p| {
            p.entry("network_policy")
                .or_insert_with(|| serde_json::json!({}))
        })
        .and_then(serde_json::Value::as_object_mut);
    if let Some(network) = network {
        network.insert("egress_allowed".into(), serde_json::Value::Bool(allowed));
        network
            .entry("egress_proxy")
            .or_insert(serde_json::Value::Bool(proxy));
    }
    config
}

#[must_use]
pub fn operator_blocked_domains() -> &'static [String] {
    OPERATOR_BLOCKED_DOMAINS.get().map_or(&[], Vec::as_slice)
}

/// The operator's `[mcp]`.
static OPERATOR_MCP: OnceLock<crate::config::McpConfig> = OnceLock::new();

/// Set once, at startup.
pub fn set_operator_mcp(mcp: crate::config::McpConfig) {
    let _ = OPERATOR_MCP.set(mcp);
}

/// The operator's `[mcp]`, its defaults when it was not set.
pub fn operator_mcp() -> crate::config::McpConfig {
    OPERATOR_MCP.get().cloned().unwrap_or_default()
}

/// Why the operator does not let agents use the remote MCP server `server`,
/// when it is one they do not. `operator`: the agent is an operator's own.
#[must_use]
pub fn operator_refuses(server: &lanting_core::McpServerConfig, operator: bool) -> Option<String> {
    if !server.is_remote() {
        return None;
    }
    match server.remote_host() {
        Some(host) => operator_mcp().refusal(&host, operator),
        None => Some("its URL does not parse".into()),
    }
}

/// Resolve the effective policy for a user (independent of any one
/// agent — used to enforce `max_agents`, `can_bind_channels`,
/// `can_schedule_cron`, etc. *before* an agent is created or a
/// channel/cron is added).
///
/// Without team memberships this is `Policy::default()` with `max_agents`
/// lifted to a single-user cap (50, or `LANTING_MAX_AGENTS_PER_USER`). The
/// Policy struct's own default of 1 is the conservative spec default for an
/// *unauthorized* user.
///
/// Walks `team_memberships → roles → policy` for `user_id`. When the
/// user belongs to one or more teams, returns the most-permissive
/// combination of their role policies themselves ([`Policy::widen_with`]),
/// so a role's restrictions hold (hook deny rules are the exception: every
/// role's rules are kept); `LANTING_MAX_AGENTS_PER_USER` caps
/// `max_agents`. When the user belongs to no team, returns the single-user
/// default. Lookup failures fall back to a restrictive policy.
///
/// The "max wins" merge is deliberate for the user's own (team-less)
/// agents: a user who is admin of team A and a viewer of team B gets the
/// union of capabilities, because they're the same human. An agent created
/// in a team is governed by [`for_team_member`] instead.
pub async fn for_user(db: &SqlitePool, user_id: UserId) -> Policy {
    let mut base = Policy::default();
    let env_cap = max_agents_env_cap();
    base.max_agents = env_cap.unwrap_or(50);

    let memberships = match lanting_db::repo::team_memberships::list_for_user(db, user_id).await {
        Ok(m) => m,
        Err(e) => {
            warn!(%user_id, error = %e, "team membership lookup failed; using the most restrictive policy");
            return restrictive_fallback();
        }
    };
    if memberships.is_empty() {
        return base;
    }
    let mut merged: Option<Policy> = None;
    for m in memberships {
        match lanting_db::repo::roles::find_by_id(db, m.role_id).await {
            Ok(Some(role)) => {
                merged = Some(match merged {
                    Some(acc) => acc.widen_with(&role.policy),
                    None => role.policy,
                });
            }
            Ok(None) => {
                warn!(%user_id, role_id = %m.role_id, "membership references a missing role")
            }
            Err(e) => warn!(%user_id, role_id = %m.role_id, error = %e, "role lookup failed"),
        }
    }
    let Some(mut policy) = merged else {
        warn!(%user_id, "no role policy could be loaded; using the most restrictive policy");
        return restrictive_fallback();
    };
    if let Some(cap) = env_cap {
        policy.max_agents = policy.max_agents.min(cap);
    }
    policy
}

/// The policy of `user_id`'s role in `team_id`, with
/// `LANTING_MAX_AGENTS_PER_USER` capping `max_agents`. A user who is not a
/// member (for example, removed after creating a team agent), or whose role
/// cannot be loaded, gets the most restrictive policy.
pub async fn for_team_member(db: &SqlitePool, user_id: UserId, team_id: TeamId) -> Policy {
    let membership = match lanting_db::repo::team_memberships::find(db, user_id, team_id).await {
        Ok(Some(m)) => m,
        Ok(None) => {
            warn!(%user_id, %team_id, "not a member of the team; using the most restrictive policy");
            return restrictive_fallback();
        }
        Err(e) => {
            warn!(%user_id, %team_id, error = %e, "team membership lookup failed; using the most restrictive policy");
            return restrictive_fallback();
        }
    };
    let mut policy = match lanting_db::repo::roles::find_by_id(db, membership.role_id).await {
        Ok(Some(role)) => role.policy,
        Ok(None) => {
            warn!(%user_id, role_id = %membership.role_id, "membership references a missing role");
            return restrictive_fallback();
        }
        Err(e) => {
            warn!(%user_id, role_id = %membership.role_id, error = %e, "role lookup failed");
            return restrictive_fallback();
        }
    };
    if let Some(cap) = max_agents_env_cap() {
        policy.max_agents = policy.max_agents.min(cap);
    }
    policy
}

fn max_agents_env_cap() -> Option<u32> {
    std::env::var("LANTING_MAX_AGENTS_PER_USER")
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .filter(|&n| n > 0)
}

fn restrictive_fallback() -> Policy {
    let mut p = Policy::default();
    p.max_agents = 0;
    p.permissions.can_install_skills = false;
    p.permissions.can_access_network = false;
    p.permissions.can_use_shell = false;
    p.permissions.can_schedule_cron = false;
    p.permissions.can_search_web = false;
    p.permissions.can_fetch_web = false;
    p.permissions.can_transcribe = Some(false);
    p.permissions.can_watch_video = Some(false);
    p.permissions.can_generate_images = Some(false);
    p
}

/// Keys of a policy whose value is replaced as a whole by an override,
/// not merged entry by entry: each entry is a complete setting.
const REPLACED_WHOLE: [&str; 2] = ["mcp_servers", "context_toolsets"];

/// The agent's `config.policy` laid over `owner` — pure / sync. The keys
/// the override sets replace the owner's, objects merging key by key, so
/// an override that names only `permissions.can_search_web` changes only
/// that; everything else stays the owner's. Returns `None` when the agent
/// has no `config.policy` field or when the result is malformed (logged;
/// the chain then falls through to the owner's policy). `PATCH
/// /agents/{id}` rejects a malformed override, so the latter only happens
/// for config written another way. Public for tests; production code
/// should use [`for_session`] which folds this into the full chain.
pub fn override_for(agent: &Agent, owner: &Policy) -> Option<Policy> {
    let raw = agent.config.get("policy")?;
    let mut merged = match serde_json::to_value(owner) {
        Ok(v) => v,
        Err(e) => {
            warn!(agent_id = %agent.id, error = %e, "could not serialize the owner's policy");
            return None;
        }
    };
    lay_over(&mut merged, raw, true);
    match serde_json::from_value::<Policy>(merged) {
        Ok(p) => Some(p),
        Err(e) => {
            warn!(
                agent_id = %agent.id,
                error = %e,
                "agent.config.policy is malformed; falling through to user/team chain"
            );
            None
        }
    }
}

fn lay_over(base: &mut serde_json::Value, over: &serde_json::Value, top: bool) {
    match (base, over) {
        (serde_json::Value::Object(base), serde_json::Value::Object(over)) => {
            for (key, value) in over {
                match base.get_mut(key) {
                    Some(slot) if !(top && REPLACED_WHOLE.contains(&key.as_str())) => {
                        lay_over(slot, value, false);
                    }
                    _ => {
                        base.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, over) => *base = over.clone(),
    }
}

/// One-time upgrade of overrides stored by gateways before v0.2.0, which
/// migration 0011 marks with a row in `policy_overrides_upgrade`. Those
/// gateways gave the keys an override left out their defaults; each such
/// override is rewritten as that full policy, so it keeps its meaning now
/// that overrides are laid over the owner's policy. Malformed overrides,
/// which were ignored, are left as they are.
pub async fn upgrade_stored_overrides(db: &SqlitePool) -> anyhow::Result<()> {
    let pending: Option<(i64,)> = sqlx::query_as("SELECT id FROM policy_overrides_upgrade")
        .fetch_optional(db)
        .await?;
    if pending.is_none() {
        return Ok(());
    }
    let mut tx = db.begin().await?;
    let agents: Vec<(String, String)> = sqlx::query_as("SELECT id, config FROM agents")
        .fetch_all(&mut *tx)
        .await?;
    let mut rewritten = 0usize;
    for (id, raw) in agents {
        let Ok(mut config) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(stored) = config.get("policy").filter(|p| p.is_object()) else {
            continue;
        };
        let Ok(full) = serde_json::from_value::<Policy>(stored.clone()) else {
            continue;
        };
        config["policy"] = serde_json::to_value(&full)?;
        sqlx::query("UPDATE agents SET config = ? WHERE id = ?")
            .bind(config.to_string())
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        rewritten += 1;
    }
    sqlx::query("DELETE FROM policy_overrides_upgrade")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if rewritten > 0 {
        info!(
            agents = rewritten,
            "per-agent policy overrides rewritten as the full policies they stood for"
        );
    }
    Ok(())
}

/// The policy `agent` gets from its owner: their role policy (in the
/// agent's team, if any), with the owner's own domain lists and the
/// operator's blocked domains added.
pub async fn for_owner(db: &SqlitePool, agent: &Agent) -> Policy {
    owner_policy(db, agent).await.0
}

/// [`for_owner`], and whether the owner's domain lists could be read.
async fn owner_policy(db: &SqlitePool, agent: &Agent) -> (Policy, bool) {
    let mut lists_read = true;
    let mut policy = match agent.team_id {
        Some(team_id) => for_team_member(db, agent.owner_id, team_id).await,
        None => for_user(db, agent.owner_id).await,
    };
    let personal = match lanting_db::repo::users::domains(db, agent.owner_id).await {
        Ok(lists) => lists,
        Err(e) => {
            // Without the user's blocked domains, reading the web and
            // network egress are off rather than unguarded.
            warn!(user_id = %agent.owner_id, error = %e, "domain list lookup failed; turning web_fetch and egress off");
            lists_read = false;
            unguarded(&mut policy);
            lanting_db::repo::users::UserDomains::default()
        }
    };
    let net = &mut policy.network_policy;
    net.allowed_domains = union(&net.allowed_domains, &personal.allowed_domains);
    net.blocked_domains = union(
        &union(&net.blocked_domains, &personal.blocked_domains),
        operator_blocked_domains(),
    );
    (policy, lists_read)
}

/// Reading the web and network egress off, for a policy whose domain
/// lists are missing.
fn unguarded(policy: &mut Policy) {
    policy.permissions.can_fetch_web = false;
    policy.network_policy.egress_allowed = false;
}

/// Whether the agents of `owner` are held to their policy: where a proxy says
/// who is calling, everyone's are, and otherwise those of everyone but the
/// gateway's operators (issue #453). When this cannot be told, they are.
pub async fn clamps(db: &SqlitePool, owner: UserId, multi_user: bool) -> bool {
    multi_user
        || !lanting_db::repo::logins::is_operator(db, owner)
            .await
            .unwrap_or_else(|e| {
                warn!(%owner, error = %e, "could not tell whether a user is an operator");
                false
            })
}

/// Full per-session resolution chain: the owner's policy
/// ([`for_owner`]), with the per-agent override applied on top (clamped
/// to the owner's policy when [`clamps`] says so). In both modes the owner's
/// hook rules are kept, so an override can add hooks but not remove them.
///
/// This is what *both* the spawn-time path (cgroup limits) and the
/// Welcome handshake (runtime tool registry) consult, so the agent
/// process gets one consistent policy snapshot. Earlier drafts had
/// the spawner use `Policy::default()` while the runtime got the
/// override-only resolver — meaning a member with a team role
/// granting `memory_mb: 1024` saw the override in their tool
/// registry but their cgroup was still capped at the system default
/// 512 MiB. Drift fix.
pub async fn for_session(db: &SqlitePool, agent: &Agent, multi_user: bool) -> Policy {
    let multi_user = clamps(db, agent.owner_id, multi_user).await;
    let (mut owner, lists_read) = owner_policy(db, agent).await;
    // On a single-user gateway the agents may hand tasks to subagents
    // (issue #222) and ask each other (issue #460) unless their own policy
    // turns it off: what they cost, and what they know, is the one user's.
    if !multi_user {
        owner.permissions.can_spawn_subagents = true;
        owner.permissions.can_query_other_agents = true;
        // Their scripts run on a host that is theirs.
        owner.permissions.can_run_wake_checks = true;
    }
    let mut policy = match override_for(agent, &owner) {
        Some(p) if multi_user => p.clamp_to(&owner),
        Some(mut p) => {
            p.hooks = p.hooks.union(&owner.hooks);
            // An override's lists add to the owner's, as when clamped.
            let (net, own) = (&mut p.network_policy, &owner.network_policy);
            net.allowed_domains = union(&net.allowed_domains, &own.allowed_domains);
            net.blocked_domains = union(&net.blocked_domains, &own.blocked_domains);
            p
        }
        None => owner,
    };
    // An unclamped override must not turn them back on.
    if !lists_read {
        unguarded(&mut policy);
    }
    // Remote MCP servers the operator does not allow are not the agent's,
    // whoever set them.
    policy
        .mcp_servers
        .retain(|_, server| operator_refuses(server, !multi_user).is_none());
    // Protected secrets reach their hosts only through the egress proxy,
    // which puts their values in (issue #233).
    if crate::secrets::protected(&agent.config) && policy.network_policy.egress_allowed {
        policy.network_policy.egress_proxy = true;
    }
    policy
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use chrono::Utc;
    use lanting_core::AgentId;
    use lanting_db::repo::agents::AgentStatus;
    use serde_json::json;

    fn agent_with(config: serde_json::Value) -> Agent {
        Agent {
            id: AgentId::new(),
            owner_id: lanting_core::UserId::new(),
            team_id: None,
            name: "test".into(),
            status: AgentStatus::Created,
            host: None,
            pid: None,
            config,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn missing_policy_key_yields_no_override() {
        // No `config.policy` field → None. The full chain (`for_session`)
        // would then fall through to `for_user`, but the override-only
        // helper returns None here.
        let p = override_for(&agent_with(json!({})), &Policy::default());
        assert!(p.is_none());
    }

    #[test]
    fn an_override_changes_only_the_keys_it_sets() {
        let mut owner = Policy::default();
        owner.permissions.can_spawn_subagents = true;
        owner.permissions.can_install_skills = false;
        owner.network_policy.egress_allowed = true;
        owner.resource_limits.memory_mb = 1024;
        owner.mcp_servers.insert(
            "fs".into(),
            serde_json::from_value(json!({"binary": "fs"})).expect("server"),
        );
        let p = override_for(
            &agent_with(json!({
                "policy": {
                    "permissions": {
                        "can_use_shell": false,
                        "can_search_web": false,
                    },
                    "network_policy": { "blocked_domains": ["example.com"] }
                }
            })),
            &owner,
        )
        .expect("override present");
        assert!(!p.permissions.can_use_shell);
        assert!(!p.permissions.can_search_web);
        assert_eq!(
            p.network_policy.blocked_domains,
            vec!["example.com".to_string()]
        );
        // Everything the override does not name stays the owner's.
        assert!(p.permissions.can_spawn_subagents);
        assert!(!p.permissions.can_install_skills);
        assert!(p.network_policy.egress_allowed);
        assert_eq!(p.resource_limits.memory_mb, 1024);
        assert!(p.mcp_servers.contains_key("fs"));

        // A server map in the override replaces the owner's, entry by entry
        // being whole settings.
        let p = override_for(&agent_with(json!({"policy": {"mcp_servers": {}}})), &owner)
            .expect("override present");
        assert!(p.mcp_servers.is_empty());
    }

    #[test]
    fn malformed_policy_falls_through_to_chain() {
        // can_use_shell is supposed to be a bool — a string here is malformed.
        // Override returns None so for_session falls through to for_user.
        let p = override_for(
            &agent_with(json!({
                "policy": { "permissions": { "can_use_shell": "yes" } }
            })),
            &Policy::default(),
        );
        assert!(
            p.is_none(),
            "malformed override should fall through, not silently apply"
        );
    }

    #[test]
    fn context_toolsets_round_trip() {
        let p = override_for(
            &agent_with(json!({
                "policy": {
                    "context_toolsets": {
                        "cron": { "disabled": ["shell", "web_fetch"] }
                    }
                }
            })),
            &Policy::default(),
        )
        .expect("override present");
        let cron = p.context_toolsets.0.get("cron").expect("cron entry");
        assert_eq!(
            cron.disabled,
            vec!["shell".to_string(), "web_fetch".to_string()]
        );
    }

    #[tokio::test]
    async fn stored_partial_overrides_keep_their_meaning_after_upgrade() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let user = lanting_db::repo::users::ensure_default(&db)
            .await
            .expect("user");
        let insert = |name: &'static str, config: serde_json::Value| {
            let db = db.clone();
            async move {
                let id = AgentId::new();
                sqlx::query("INSERT INTO agents (id, owner_id, name, config) VALUES (?, ?, ?, ?)")
                    .bind(id.to_string())
                    .bind(user.id.to_string())
                    .bind(name)
                    .bind(config.to_string())
                    .execute(&db)
                    .await
                    .expect("agent");
                id
            }
        };
        let partial = insert(
            "p",
            json!({"model": "m", "policy": {"permissions": {"can_use_mcp": true}}}),
        )
        .await;
        let malformed = insert(
            "b",
            json!({"policy": {"permissions": {"can_use_shell": "yes"}}}),
        )
        .await;
        let plain = insert("n", json!({"model": "m"})).await;
        sqlx::query("INSERT INTO policy_overrides_upgrade (id) VALUES (1)")
            .execute(&db)
            .await
            .expect("mark");

        upgrade_stored_overrides(&db).await.expect("upgrade");

        let config = |id: AgentId| {
            let db = db.clone();
            async move {
                let (raw,): (String,) = sqlx::query_as("SELECT config FROM agents WHERE id = ?")
                    .bind(id.to_string())
                    .fetch_one(&db)
                    .await
                    .expect("row");
                serde_json::from_str::<serde_json::Value>(&raw).expect("json")
            }
        };
        let expanded = config(partial).await;
        assert_eq!(expanded["model"], "m");
        assert_eq!(expanded["policy"]["permissions"]["can_use_mcp"], true);
        // Keys the old override left out are now written as the defaults
        // they stood for, so a permissive owner no longer fills them in.
        assert_eq!(
            expanded["policy"]["network_policy"]["egress_allowed"],
            false
        );
        assert_eq!(
            expanded["policy"]["permissions"]["can_spawn_subagents"],
            false
        );
        let mut owner = Policy::default();
        owner.network_policy.egress_allowed = true;
        let agent = agent_with(expanded);
        let p = override_for(&agent, &owner).expect("override");
        assert!(!p.network_policy.egress_allowed);
        assert!(p.permissions.can_use_mcp);

        assert_eq!(
            config(malformed).await,
            json!({"policy": {"permissions": {"can_use_shell": "yes"}}}),
            "malformed overrides are left as they are"
        );
        assert_eq!(config(plain).await, json!({"model": "m"}));
        let left: Option<(i64,)> = sqlx::query_as("SELECT id FROM policy_overrides_upgrade")
            .fetch_optional(&db)
            .await
            .expect("marker");
        assert!(left.is_none(), "the upgrade runs once");
    }

    fn widening_override() -> Agent {
        agent_with(json!({
            "policy": {
                "permissions": { "can_spawn_subagents": true, "can_use_mcp": true },
                "resource_limits": { "memory_mb": 4096, "pids_max": 4096 }
            }
        }))
    }

    /// `agent`, of the only user there is in `db`.
    async fn of_the_operator(db: &SqlitePool, mut agent: Agent) -> Agent {
        let user = lanting_db::repo::users::ensure_default(db).await;
        agent.owner_id = user.expect("user").id;
        agent
    }

    #[tokio::test]
    async fn single_user_agents_may_use_subagents_and_each_other_unless_turned_off() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let theirs = of_the_operator(&db, agent_with(json!({}))).await;
        let p = for_session(&db, &theirs, false).await;
        assert!(p.permissions.can_spawn_subagents);
        assert!(p.permissions.can_query_other_agents);
        let off = agent_with(json!({
            "policy": { "permissions": { "can_spawn_subagents": false } }
        }));
        let off = of_the_operator(&db, off).await;
        assert!(
            !for_session(&db, &off, false)
                .await
                .permissions
                .can_spawn_subagents
        );
        let p = for_session(&db, &theirs, true).await;
        assert!(!p.permissions.can_spawn_subagents, "a team's role decides");
    }

    #[tokio::test]
    async fn anyone_but_the_operator_is_held_to_their_policy_without_a_proxy_too() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let mut agent = of_the_operator(&db, widening_override()).await;
        let other = lanting_core::UserId::new();
        lanting_db::repo::users::create_with_id(&db, other, "Bob", Some("bob"))
            .await
            .expect("bob");
        agent.owner_id = other;
        let p = for_session(&db, &agent, false).await;
        assert!(!p.permissions.can_spawn_subagents && !p.permissions.can_use_mcp);
        assert!(p.resource_limits.memory_mb < 4096);
        lanting_db::repo::logins::set_operator(&db, other, true)
            .await
            .expect("operator");
        let p = for_session(&db, &agent, false).await;
        assert_eq!(p.resource_limits.memory_mb, 4096);
    }

    #[tokio::test]
    async fn multi_user_override_cannot_exceed_owner_policy() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let p = for_session(&db, &widening_override(), true).await;
        assert!(!p.permissions.can_spawn_subagents);
        assert!(!p.permissions.can_use_mcp);
        assert_eq!(p.resource_limits.memory_mb, 512);
        assert_eq!(p.resource_limits.pids_max, 64);
    }

    async fn user_in_roles(db: &SqlitePool, roles: &[&str]) -> lanting_core::UserId {
        use lanting_db::repo::{roles as role_repo, team_memberships, teams, users};
        let user = users::create(db, users::NewUser { display_name: "m" })
            .await
            .expect("user");
        for (i, name) in roles.iter().enumerate() {
            let team = teams::create(
                db,
                teams::NewTeam {
                    name: &format!("team-{i}"),
                },
            )
            .await
            .expect("team");
            let role = role_repo::find_by_team_and_name(db, None, name)
                .await
                .expect("lookup")
                .expect("seeded role");
            team_memberships::add(db, user.id, team.id, role.id)
                .await
                .expect("membership");
        }
        user.id
    }

    #[tokio::test]
    async fn member_role_restrictions_apply() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let uid = user_in_roles(&db, &["member"]).await;
        let p = for_user(&db, uid).await;
        assert!(!p.permissions.can_use_shell);
        assert!(!p.permissions.can_spawn_subagents);
        assert_eq!(p.max_agents, 5);
        assert_eq!(p.budget.max_tokens_per_day, 1_000_000);
        assert_eq!(
            p.context_toolsets.0["cron"].disabled,
            vec!["shell".to_string()]
        );
    }

    #[tokio::test]
    async fn member_override_cannot_enable_shell_or_raise_limits() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let mut agent = agent_with(json!({
            "policy": {
                "permissions": { "can_use_shell": true },
                "resource_limits": { "memory_mb": 4096 },
                "budget": { "max_tokens_per_day": 0 }
            }
        }));
        agent.owner_id = user_in_roles(&db, &["member"]).await;
        let p = for_session(&db, &agent, true).await;
        assert!(!p.permissions.can_use_shell);
        assert_eq!(p.resource_limits.memory_mb, 512);
        assert_eq!(p.budget.max_tokens_per_day, 1_000_000);
    }

    #[tokio::test]
    async fn multiple_roles_combine_to_the_most_permissive() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let uid = user_in_roles(&db, &["member", "admin"]).await;
        let p = for_user(&db, uid).await;
        assert!(p.permissions.can_use_shell);
        assert_eq!(p.resource_limits.memory_mb, 1024);
        assert_eq!(p.budget.max_tokens_per_day, 0);
        assert!(
            p.context_toolsets
                .0
                .get("cron")
                .is_none_or(|c| c.disabled.is_empty())
        );
    }

    #[tokio::test]
    async fn team_agent_gets_the_owners_role_in_that_team() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let uid = user_in_roles(&db, &["member", "admin"]).await;
        let teams = lanting_db::repo::team_memberships::list_for_user(&db, uid)
            .await
            .expect("teams");
        let team_of = |name: &str| {
            teams
                .iter()
                .find(|t| t.team_name == name)
                .expect("team")
                .team_id
        };
        let mut agent = agent_with(json!({}));
        agent.owner_id = uid;

        agent.team_id = Some(team_of("team-0"));
        let p = for_session(&db, &agent, true).await;
        assert!(!p.permissions.can_use_shell, "member role in team-0");
        assert_eq!(p.max_agents, 5);

        agent.team_id = Some(team_of("team-1"));
        let p = for_session(&db, &agent, true).await;
        assert!(p.permissions.can_use_shell, "admin role in team-1");

        let other = lanting_db::repo::teams::create(
            &db,
            lanting_db::repo::teams::NewTeam { name: "elsewhere" },
        )
        .await
        .expect("team");
        agent.team_id = Some(other.id);
        let p = for_session(&db, &agent, true).await;
        assert_eq!(p.max_agents, 0, "a non-member owner is restricted");
        assert!(!p.permissions.can_use_shell);
    }

    #[tokio::test]
    async fn override_mcp_servers_need_a_role_grant() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let mut agent = agent_with(json!({
            "policy": {
                "permissions": { "can_use_mcp": true },
                "mcp_servers": { "fs": { "binary": "fs", "extra_paths_rw": ["/"] } }
            }
        }));
        agent.owner_id = user_in_roles(&db, &["admin"]).await;
        let p = for_session(&db, &agent, true).await;
        assert!(!p.permissions.can_use_mcp);
        assert!(p.mcp_servers.is_empty());
    }

    async fn user_in_role_denying_echo(db: &SqlitePool) -> lanting_core::UserId {
        use lanting_db::repo::{roles as role_repo, team_memberships, teams, users};
        let user = users::create(db, users::NewUser { display_name: "m" })
            .await
            .expect("user");
        let team = teams::create(db, teams::NewTeam { name: "hooks" })
            .await
            .expect("team");
        let mut policy = Policy::default();
        policy.hooks.pre_tool_use.push(lanting_core::ToolHookRule {
            tool: "shell".into(),
            deny: vec!["^echo".into()],
            ask: Vec::new(),
        });
        let role = role_repo::create(
            db,
            role_repo::NewRole {
                team_id: Some(team.id),
                name: "guarded",
                policy: &policy,
            },
        )
        .await
        .expect("role");
        team_memberships::add(db, user.id, team.id, role.id)
            .await
            .expect("membership");
        user.id
    }

    fn denies_echo(p: &Policy) -> bool {
        p.hooks
            .pre_tool_use
            .iter()
            .any(|r| r.tool == "shell" && r.deny.iter().any(|d| d == "^echo"))
    }

    #[tokio::test]
    async fn override_cannot_remove_role_hooks() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let owner = user_in_role_denying_echo(&db).await;
        for config in [
            json!({ "policy": { "hooks": { "pre_tool_use": [] } } }),
            json!({ "policy": { "permissions": { "can_use_shell": "yes" } } }),
        ] {
            let mut agent = agent_with(config.clone());
            agent.owner_id = owner;
            for multi_user in [true, false] {
                let p = for_session(&db, &agent, multi_user).await;
                assert!(denies_echo(&p), "{config} multi_user={multi_user}");
            }
        }
    }

    #[tokio::test]
    async fn team_agent_keeps_its_roles_hooks() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let owner = user_in_role_denying_echo(&db).await;
        let team = lanting_db::repo::team_memberships::list_for_user(&db, owner)
            .await
            .expect("teams")[0]
            .team_id;
        for config in [
            json!({}),
            json!({ "policy": { "hooks": { "pre_tool_use": [] } } }),
        ] {
            let mut agent = agent_with(config.clone());
            agent.owner_id = owner;
            agent.team_id = Some(team);
            for multi_user in [true, false] {
                let p = for_session(&db, &agent, multi_user).await;
                assert!(denies_echo(&p), "{config} multi_user={multi_user}");
            }
        }
    }

    #[tokio::test]
    async fn single_user_override_applies_as_written() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let p = for_session(&db, &of_the_operator(&db, widening_override()).await, false).await;
        assert!(p.permissions.can_spawn_subagents);
        assert!(p.permissions.can_use_mcp);
        assert_eq!(p.resource_limits.memory_mb, 4096);
    }

    #[test]
    fn new_agents_get_the_default_egress_unless_their_config_sets_it() {
        let fresh = with_egress_mode(json!({"model": "m"}), "allowlist");
        assert_eq!(fresh["policy"]["network_policy"]["egress_allowed"], true);
        assert_eq!(fresh["policy"]["network_policy"]["egress_proxy"], true);
        let chosen = json!({"policy": {"network_policy": {"egress_allowed": false}}});
        assert_eq!(with_egress_mode(chosen.clone(), "allowlist"), chosen);
        assert_eq!(with_egress_mode(json!({}), "off"), json!({}));
        let direct = json!({"policy": {"network_policy": {"egress_proxy": false}}});
        let expanded = with_egress_mode(direct, "allowlist");
        assert_eq!(expanded["policy"]["network_policy"]["egress_allowed"], true);
        assert_eq!(expanded["policy"]["network_policy"]["egress_proxy"], false);
    }

    #[tokio::test]
    async fn domain_lists_add_up_from_owner_and_override() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let owner = lanting_db::repo::users::create(
            &db,
            lanting_db::repo::users::NewUser { display_name: "o" },
        )
        .await
        .expect("user")
        .id;
        lanting_db::repo::users::set_domains(
            &db,
            owner,
            &lanting_db::repo::users::UserDomains {
                allowed_domains: vec!["mine.example".into()],
                blocked_domains: vec!["noisy.example".into()],
            },
        )
        .await
        .expect("set");
        let mut agent = agent_with(json!({
            "policy": {"network_policy": {
                "allowed_domains": ["agent.example"],
                "blocked_domains": []
            }}
        }));
        agent.owner_id = owner;
        for multi_user in [false, true] {
            let p = for_session(&db, &agent, multi_user).await;
            let net = &p.network_policy;
            assert!(
                net.allowed_domains.contains(&"agent.example".to_string()),
                "{multi_user}"
            );
            assert!(
                net.allowed_domains.contains(&"mine.example".to_string()),
                "{multi_user}"
            );
            assert!(
                net.blocked_domains.contains(&"noisy.example".to_string()),
                "an override's empty list does not remove the owner's ({multi_user})"
            );
        }
    }
}
