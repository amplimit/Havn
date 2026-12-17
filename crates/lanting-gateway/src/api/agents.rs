//! `/agents` REST endpoints.
//!
//! Lifecycle:
//! - `POST /agents` — create DB row + workspace dir. Status `created`.
//!   With `team_id`, the agent belongs to that team: the caller must be a
//!   member whose team role allows another agent (`max_agents`), and the
//!   agent then runs under that role's policy.
//! - `POST /agents/{id}/start` — spawn runtime process via the spawner,
//!   register the handle. Status `running` once the agent connects.
//! - `POST /agents/{id}/stop` — request graceful shutdown via socket frame,
//!   then SIGTERM/SIGKILL via spawner. The owner, or an admin of the
//!   agent's team, may stop it.
//! - `DELETE /agents/{id}` — stop if running, remove workspace, delete DB row.
//!
//! Status `running` doubles as "meant to be running": while it is set,
//! [`crate::supervisor`] restarts the agent when its process ends or goes
//! silent, and brings it back after a gateway restart. Starting and
//! stopping an agent's process is serialized per agent by
//! [`start_lock`].

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use lanting_core::{AgentId, TeamId};
use lanting_db::repo::agents::{self as repo, Agent, AgentStatus, NewAgent};
use lanting_proto::GatewayToAgent;
use lanting_spawner::AgentSpawnConfig;
use serde::{Deserialize, Serialize};
use std::str::FromStr as _;
use std::sync::Arc;
use tracing::{info, warn};

use crate::AppState;
use crate::api::ApiError;
use crate::audit;
use crate::auth::AuthedUser;
use crate::perm;
use crate::policy_resolver;
use crate::workspace;

#[derive(Debug, Deserialize)]
pub struct CreateAgentRequest {
    pub name: String,
    #[serde(default)]
    pub config: Option<serde_json::Value>,
    #[serde(default)]
    pub team_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PatchAgentRequest {
    #[serde(default)]
    pub name: Option<String>,
    /// Optional **partial** config patch. The handler reads the
    /// existing config and shallow-merges these keys on top. Pass
    /// `null` to clear a key, omit to leave it.
    #[serde(default)]
    pub config: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Serialize)]
pub struct AgentView {
    pub id: String,
    pub name: String,
    pub status: String,
    pub team_id: Option<String>,
    pub config: serde_json::Value,
    pub pid: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// `true` once the runtime process has completed the Hello/Welcome
    /// handshake on the agent socket. Distinct from `status = "running"`
    /// (which only means the process was spawned). The smoke test polls
    /// this to know when the WebSocket endpoint will accept connections.
    pub connected: bool,
    /// The one others reach its owner through (issue #463), in the list of
    /// agents.
    pub main: bool,
    /// While a running (or given up on) agent is not connected: the last
    /// lines its runtime wrote to stderr before it exited, which say why.
    pub failure: Option<String>,
}

impl AgentView {
    fn from_agent(a: Agent, connected: bool) -> Self {
        Self {
            failure: None,
            main: false,
            id: a.id.to_string(),
            name: a.name,
            status: a.status.as_str().into(),
            team_id: a.team_id.map(|t| t.to_string()),
            config: a.config,
            pid: a.pid,
            created_at: a.created_at,
            updated_at: a.updated_at,
            connected,
        }
    }
}

pub async fn list(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<Vec<AgentView>>, ApiError> {
    let agents = repo::list_for_owner(&state.db, user.id).await?;
    let main = lanting_db::repo::person_requests::main_agent(&state.db, user.id)
        .await?
        .map(|agent| agent.id);
    let mut views = Vec::with_capacity(agents.len());
    for a in agents {
        let connected = state.registry.is_connected(a.id).await;
        let failure = failure(&state, &a, connected).await;
        views.push(AgentView {
            failure,
            main: Some(a.id) == main,
            ..AgentView::from_agent(a, connected)
        });
    }
    Ok(Json(views))
}

/// Why agent `a` is not up, when it should be and its runtime said.
async fn failure(state: &AppState, a: &Agent, connected: bool) -> Option<String> {
    if connected || !matches!(a.status, AgentStatus::Running | AgentStatus::Error) {
        return None;
    }
    let stderr = state.supervisor.last_stderr(a.id).await;
    (!stderr.is_empty()).then(|| stderr.join("\n"))
}

pub async fn get(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<AgentView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    let connected = state.registry.is_connected(agent.id).await;
    let failure = failure(&state, &agent, connected).await;
    Ok(Json(AgentView {
        failure,
        ..AgentView::from_agent(agent, connected)
    }))
}

pub async fn create(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(req): Json<CreateAgentRequest>,
) -> Result<(StatusCode, Json<AgentView>), ApiError> {
    if req.name.trim().is_empty() {
        return Err(ApiError::BadRequest("name must be non-empty".into()));
    }
    if let Some(raw) = req.config.as_ref().and_then(|c| c.get("policy")) {
        check_policy_override(raw)?;
    }
    check_model(&state, req.config.as_ref().and_then(|c| c.get("model")))?;
    check_language(req.config.as_ref().and_then(|c| c.get("language")))?;
    check_heartbeat(req.config.as_ref().and_then(|c| c.get("heartbeat")))?;
    crate::dreaming::check(req.config.as_ref().and_then(|c| c.get("dreaming")))
        .map_err(ApiError::BadRequest)?;
    check_shell_env(req.config.as_ref().and_then(|c| c.get("shell_env")))?;
    check_protect_secrets(req.config.as_ref().and_then(|c| c.get("protect_secrets")))?;

    // Policy enforcement: max_agents is checked here, before INSERT.
    // policy_resolver::for_user is the single source of truth for "what
    // is this user allowed to do" (single-user returns a permissive
    // policy; team-aware role walk is Phase 3).
    let user_policy = policy_resolver::for_user(&state.db, user.id).await;
    let current_count = repo::count_for_owner(&state.db, user.id).await?;
    if current_count >= user_policy.max_agents {
        return Err(ApiError::Forbidden(format!(
            "agent quota exhausted: {current_count}/{} agents already created. Raise max_agents in your team role (or LANTING_MAX_AGENTS_PER_USER without teams) or remove an existing agent.",
            user_policy.max_agents
        )));
    }

    let (team_id, max_in_team) = match req.team_id.as_deref() {
        None => (None, 0),
        Some(raw) => {
            let team_id = TeamId::from_str(raw)
                .map_err(|_| ApiError::BadRequest("invalid team id".into()))?;
            perm::require_member(&state.db, user.id, team_id).await?;
            let role_policy = policy_resolver::for_team_member(&state.db, user.id, team_id).await;
            let in_team = repo::count_for_owner_in_team(&state.db, user.id, team_id).await?;
            if in_team >= role_policy.max_agents {
                return Err(ApiError::Forbidden(format!(
                    "your role in team {team_id} allows {} agents and you already have {in_team} there",
                    role_policy.max_agents
                )));
            }
            (Some(team_id), role_policy.max_agents)
        }
    };

    // The checks above give the specific message; this insert re-checks
    // both quotas atomically, so concurrent creates cannot exceed them.
    let agent = repo::create_within_quota(
        &state.db,
        NewAgent {
            owner_id: user.id,
            team_id,
            name: req.name.trim(),
            config: policy_resolver::with_default_egress(
                req.config.unwrap_or_else(|| serde_json::json!({})),
            ),
        },
        user_policy.max_agents,
        max_in_team,
    )
    .await?
    .ok_or_else(|| {
        ApiError::Forbidden("agent quota exhausted: a concurrent request used the last slot".into())
    })?;

    let workspace = workspace_for(&state, agent.id);
    workspace::ensure(&workspace)
        .await
        .map_err(|e| ApiError::Internal(format!("workspace: {e}")))?;

    info!(agent_id = %agent.id, name = %agent.name, owner = %user.id, "agent created");
    audit::record_agent_action(
        &state.db,
        user.id,
        agent.id,
        "agent.created",
        serde_json::json!({
            "name": agent.name,
            "team_id": agent.team_id.map(|t| t.to_string()),
        }),
    )
    .await;
    Ok((
        StatusCode::CREATED,
        Json(AgentView::from_agent(agent, false)),
    ))
}

/// `PUT /agents/{id}/main`: others reach the caller through this agent of
/// theirs (issue #463).
pub async fn make_main(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    if !lanting_db::repo::person_requests::set_main_agent(&state.db, user.id, agent.id).await? {
        return Err(ApiError::NotFound);
    }
    audit::record_agent_action(
        &state.db,
        user.id,
        agent.id,
        "agent.made_main",
        serde_json::json!({}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// An agent for `user`, shown as `display_name`, who has none: what their
/// account comes with, and what others reach them through (issue #463).
pub async fn first_agent(
    state: &AppState,
    user: lanting_core::UserId,
    display_name: &str,
) -> Result<(), ApiError> {
    if repo::count_for_owner(&state.db, user).await? > 0 {
        return Ok(());
    }
    let language = lanting_db::repo::users::language(&state.db, user).await?;
    let config = match language {
        Some(language) => serde_json::json!({ "language": language }),
        None => serde_json::json!({}),
    };
    let most = policy_resolver::for_user(&state.db, user).await.max_agents;
    let Some(agent) = repo::create_within_quota(
        &state.db,
        NewAgent {
            owner_id: user,
            team_id: None,
            name: display_name,
            config: policy_resolver::with_default_egress(config),
        },
        most,
        0,
    )
    .await?
    else {
        return Ok(());
    };
    workspace::ensure(&workspace_for(state, agent.id))
        .await
        .map_err(|e| ApiError::Internal(format!("workspace: {e}")))?;
    audit::record_agent_action(
        &state.db,
        user,
        agent.id,
        "agent.created",
        serde_json::json!({ "name": agent.name, "with_account": true }),
    )
    .await;
    Ok(())
}

/// `PATCH /agents/{id}` — rename + edit config (model, heartbeat,
/// per-agent policy override, …). Shallow-merges the `config` keys
/// the caller sent on top of the existing `agent.config` so a
/// settings UI doesn't have to round-trip the whole blob just to
/// flip one field.
///
/// If the agent is currently running, the new config takes effect
/// on the NEXT spawn — the running runtime keeps its frozen
/// system prompt and Welcome-snapshot policy (frozen-prompt
/// invariant). The handler logs but doesn't auto-restart; the user
/// can stop+next-message to apply, or just wait for an idle stop.
pub async fn patch(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<PatchAgentRequest>,
) -> Result<Json<AgentView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    let id = agent.id;

    if let Some(n) = &req.name {
        if n.trim().is_empty() {
            return Err(ApiError::BadRequest("name must be non-empty".into()));
        }
    }

    if let Some(raw) = req.config.as_ref().and_then(|c| c.get("policy")) {
        check_policy_override(raw)?;
    }
    check_model(&state, req.config.as_ref().and_then(|c| c.get("model")))?;
    check_language(req.config.as_ref().and_then(|c| c.get("language")))?;
    check_heartbeat(req.config.as_ref().and_then(|c| c.get("heartbeat")))?;
    crate::dreaming::check(req.config.as_ref().and_then(|c| c.get("dreaming")))
        .map_err(ApiError::BadRequest)?;
    check_shell_env(req.config.as_ref().and_then(|c| c.get("shell_env")))?;
    check_protect_secrets(req.config.as_ref().and_then(|c| c.get("protect_secrets")))?;

    let name = req.name.as_deref().map(str::trim);
    let updated = match &req.config {
        // Shallow-merge the config patch on top of the current config.
        Some(patch) => {
            let merged = repo::update_config(&state.db, id, name, |current| {
                let mut base = current.as_object().cloned().unwrap_or_default();
                for (k, v) in patch {
                    // null in the patch clears the key, otherwise overwrite.
                    if v.is_null() {
                        base.remove(k);
                    } else {
                        base.insert(k.clone(), v.clone());
                    }
                }
                Ok::<_, std::convert::Infallible>(serde_json::Value::Object(base))
            })
            .await?;
            let Ok(agent) = merged;
            agent
        }
        None => repo::patch(&state.db, id, name, None).await?,
    };
    audit::record_agent_action(
        &state.db,
        user.id,
        id,
        "agent.patched",
        serde_json::json!({
            "name": req.name,
            "config_keys": req.config.as_ref().map(|c| c.keys().collect::<Vec<_>>()),
        }),
    )
    .await;
    info!(agent_id = %id, by = %user.id, "agent patched");
    // The shell environment applies to the running agent's next command.
    if req
        .config
        .as_ref()
        .is_some_and(|c| c.contains_key("shell_env"))
    {
        state.secrets.push(&state.registry, id).await;
    }
    let connected = state.registry.is_connected(id).await;
    Ok(Json(AgentView::from_agent(updated, connected)))
}

fn check_model(state: &AppState, raw: Option<&serde_json::Value>) -> Result<(), ApiError> {
    match raw {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(serde_json::Value::String(id)) if state.models.load().get(id).is_some() => Ok(()),
        Some(serde_json::Value::String(id)) => Err(ApiError::BadRequest(format!(
            "config.model {id:?} is not in the gateway's model list ([[llm.models]])"
        ))),
        Some(_) => Err(ApiError::BadRequest(
            "config.model must be a provider:model string".into(),
        )),
    }
}

/// Rejects a `config.language` Lanting does not write in (issue #250).
fn check_language(raw: Option<&serde_json::Value>) -> Result<(), ApiError> {
    match raw {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(v) if serde_json::from_value::<lanting_core::Language>(v.clone()).is_ok() => Ok(()),
        Some(_) => Err(ApiError::BadRequest(
            "config.language must be \"en\" or \"zh\"".into(),
        )),
    }
}

/// Rejects a `config.heartbeat.deliver` that names no place a heartbeat's
/// result can go (issue #226): `"last"`, `"web"` or a channel.
fn check_heartbeat(raw: Option<&serde_json::Value>) -> Result<(), ApiError> {
    match raw.and_then(|h| h.get("deliver")) {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(serde_json::Value::String(to))
            if !to.is_empty()
                && to.len() <= 64
                && to.chars().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'
                }) =>
        {
            Ok(())
        }
        Some(_) => Err(ApiError::BadRequest(
            "config.heartbeat.deliver must be \"last\", \"web\" or a channel name".into(),
        )),
    }
}

/// Rejects a `config.protect_secrets` that is not true or false (issue
/// #233), and turning it off while every agent's secrets are protected.
fn check_protect_secrets(raw: Option<&serde_json::Value>) -> Result<(), ApiError> {
    match raw {
        None | Some(serde_json::Value::Null | serde_json::Value::Bool(true)) => Ok(()),
        Some(serde_json::Value::Bool(false)) if crate::secrets::protect_all() => {
            Err(ApiError::Conflict(
                "every agent's secrets are protected on this gateway; it cannot be turned off \
                 for one agent"
                    .into(),
            ))
        }
        Some(serde_json::Value::Bool(false)) => Ok(()),
        Some(_) => Err(ApiError::BadRequest(
            "config.protect_secrets must be true or false".into(),
        )),
    }
}

/// Rejects a `config.shell_env` the runtime would not use (issue #233).
fn check_shell_env(raw: Option<&serde_json::Value>) -> Result<(), ApiError> {
    match raw {
        None | Some(serde_json::Value::Null) => Ok(()),
        Some(env) => crate::secrets::read_shell_env(env)
            .map(|_| ())
            .map_err(|e| ApiError::BadRequest(format!("config.shell_env: {e}"))),
    }
}

/// Rejects a `config.policy` override that the policy resolver would
/// drop as malformed: dropping it would also drop its restrictions.
fn check_policy_override(raw: &serde_json::Value) -> Result<(), ApiError> {
    if raw.is_null() {
        return Ok(());
    }
    let policy = serde_json::from_value::<lanting_core::Policy>(raw.clone())
        .map_err(|e| ApiError::BadRequest(format!("config.policy: {e}")))?;
    policy.validate()?;
    Ok(())
}

pub async fn start(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<AgentView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    let id = agent.id;

    // Idempotent — explicit POST /start is now mostly redundant since
    // the WS handler auto-starts on chat connect (lifecycle
    // is preserved as data-model state, but most users never see it).
    // Operators who want to pre-warm an agent can still POST here. An
    // explicit start also gives an agent the supervisor gave up on a
    // fresh restart budget.
    state.supervisor.forget(id).await;
    ensure_running(&state, user.id, id).await?;

    let agent = repo::find_by_id(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let connected = state.registry.is_connected(id).await;
    Ok(Json(AgentView::from_agent(agent, connected)))
}

/// Per-agent lock held while an agent's process is started or stopped.
/// The map-of-mutexes pattern keeps each agent independent — slow agent A
/// doesn't block agent B.
pub(crate) async fn start_lock(state: &AppState, id: AgentId) -> Arc<tokio::sync::Mutex<()>> {
    let mut map = state.start_locks.lock().await;
    map.entry(id)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Who asks for an agent to run.
#[derive(Debug, Clone, Copy)]
pub(crate) enum StartBy {
    User(lanting_core::UserId),
    /// The supervisor bringing back an agent meant to be running; audited
    /// as its owner. Does nothing once the agent is no longer `running`.
    Supervisor(lanting_core::UserId),
}

#[derive(Debug)]
pub(crate) struct StartError {
    /// A process was spawned for this attempt (or one was already starting);
    /// its exit or silence is handled by the supervisor like any other.
    pub(crate) spawned: bool,
    pub(crate) error: ApiError,
}

impl From<StartError> for ApiError {
    fn from(e: StartError) -> Self {
        e.error
    }
}

/// Make `agent_id` runnable and connected. Idempotent and concurrency-
/// safe via per-agent start lock — multiple WS connects to the same
/// offline agent serialize through the lock; only the first spawns,
/// the rest wait for the existing handshake to complete.
///
/// Returns Ok when the agent finished its Hello/Welcome handshake.
/// Returns ApiError::Internal on spawn failure or handshake timeout, and
/// ApiError::AgentFailed, with what its runtime said, when the process
/// exits before its handshake.
pub async fn ensure_running(
    state: &AppState,
    by_user: lanting_core::UserId,
    id: AgentId,
) -> Result<(), ApiError> {
    Ok(start_agent(state, id, StartBy::User(by_user)).await?)
}

/// Steps:
/// 1. Fast path — if already connected, return.
/// 2. Acquire per-agent lock so we don't race a sibling start or a stop.
/// 3. Re-check connected (someone else may have raced ahead while we
///    were waiting on the lock); a supervisor start also re-checks that
///    the agent is still meant to run.
/// 4. Ensure workspace exists, resolve policy via for_session, spawn
///    runtime, set DB status, register handle, start watching for its
///    exit, write audit.
/// 5. Poll `is_connected` for up to `HANDSHAKE_TIMEOUT` so the
///    caller (typically the WS handler) can proceed knowing the
///    agent socket is live.
pub(crate) async fn start_agent(
    state: &AppState,
    id: AgentId,
    by: StartBy,
) -> Result<(), StartError> {
    use std::time::Duration;

    let not_spawned = |error: ApiError| StartError {
        spawned: false,
        error,
    };

    if state.registry.is_connected(id).await {
        return Ok(());
    }

    let agent_lock = start_lock(state, id).await;
    let _guard = agent_lock.lock().await;

    // Re-check after acquiring — a sibling start may have completed
    // while we waited on the lock.
    if state.registry.is_connected(id).await {
        return Ok(());
    }
    if state.supervisor.shutting_down() {
        return Err(not_spawned(ApiError::Conflict(
            "the gateway is shutting down".into(),
        )));
    }
    if let StartBy::Supervisor(_) = by {
        match repo::find_by_id(&state.db, id).await {
            Ok(Some(agent)) if agent.status == AgentStatus::Running => {}
            // Stopped or deleted while a restart was pending.
            Ok(_) => return Ok(()),
            Err(e) => return Err(not_spawned(e.into())),
        }
    }

    // If a handle is registered but the socket hasn't completed
    // handshake yet (a previous attempt is mid-flight), DON'T spawn
    // again — just fall through to the polling loop and wait. A dead
    // instance does not linger here: the supervisor deregisters it as
    // soon as its process exits.
    let mut spawned = state.registry.is_registered(id).await;
    if !spawned {
        let agent_row = repo::find_by_id(&state.db, id)
            .await
            .map_err(|e| not_spawned(e.into()))?
            .ok_or_else(|| not_spawned(ApiError::NotFound))?;
        if lanting_db::repo::users::find_by_id(&state.db, agent_row.owner_id)
            .await
            .map_err(|e| not_spawned(e.into()))?
            .is_some_and(|owner| owner.disabled)
        {
            return Err(not_spawned(ApiError::Forbidden(format!(
                "agent {id} does not start: its owner's account is disabled"
            ))));
        }
        if let Some(team_id) = agent_row.team_id
            && !lanting_db::repo::team_memberships::is_member(
                &state.db,
                agent_row.owner_id,
                team_id,
            )
            .await
            .map_err(|e| not_spawned(e.into()))?
        {
            return Err(not_spawned(ApiError::Forbidden(format!(
                "agent {id} belongs to team {team_id}, which its owner is no longer a member of"
            ))));
        }
        let workspace = workspace_for(state, id);
        workspace::ensure(&workspace)
            .await
            .map_err(|e| not_spawned(ApiError::Internal(format!("workspace: {e}"))))?;
        let host_id_slot = repo::host_id_slot(&state.db, id)
            .await
            .map_err(|e| not_spawned(e.into()))?;
        let link_slot = repo::link_slot(
            &state.db,
            id,
            lanting_spawner::network::preferred_slot(id),
            lanting_spawner::network::LINK_SLOTS,
        )
        .await
        .map_err(|e| not_spawned(e.into()))?;

        let cfg = AgentSpawnConfig {
            agent_id: id,
            workspace_dir: workspace,
            database_dir: database_for(state, id),
            runtime_binary: state.runtime_binary.clone(),
            init_binary: state.init_binary.clone(),
            gateway_socket: state.agent_socket_path.clone(),
            is_subagent: false,
            extra_mounts: state.extra_mounts.clone(),
            tmpfs_mounts: state.tmpfs_mounts.clone(),
            seccomp_allow_extra: state.seccomp_allow_extra.clone(),
            agent_dns: state.agent_dns.clone(),
            host_id_slot: Some(host_id_slot),
            link_slot: Some(link_slot),
        };
        let policy =
            policy_resolver::for_session(&state.db, &agent_row, state.trusted_proxies.is_some())
                .await;

        let handle = state.spawner.spawn(&cfg, &policy).await.map_err(|e| {
            tracing::error!(agent_id = %id, error = %e, "spawner.spawn failed");
            not_spawned(ApiError::Internal(format!("spawn: {e}")))
        })?;
        info!(agent_id = %id, pid = handle.pid, "agent spawned");

        // Status before the exit watch starts, so an instant crash is
        // judged against `running`.
        if let Err(e) = repo::set_status(&state.db, id, AgentStatus::Running).await {
            if let Err(stop) = state.spawner.stop(&handle).await {
                warn!(agent_id = %id, error = %stop, "spawner.stop failed");
            }
            return Err(not_spawned(e.into()));
        }
        spawned = true;
        let generation = state.registry.register(handle.clone()).await;
        // A shutdown that began while we spawned has already drained the
        // registry; this instance is ours to stop.
        if state.supervisor.shutting_down() {
            if state
                .registry
                .remove_generation(id, generation)
                .await
                .is_some()
                && let Err(e) = state.spawner.stop(&handle).await
            {
                warn!(agent_id = %id, error = %e, "spawner.stop failed");
            }
            return Err(StartError {
                spawned,
                error: ApiError::Conflict("the gateway is shutting down".into()),
            });
        }
        crate::supervisor::watch(state, handle, generation);
        let (actor, action, details) = match by {
            StartBy::User(user) => (user, "agent.started", serde_json::json!({})),
            StartBy::Supervisor(owner) => (
                owner,
                "agent.restarted",
                serde_json::json!({"by": "supervisor"}),
            ),
        };
        audit::record_agent_action(&state.db, actor, id, action, details).await;
    }

    // Poll for handshake. 200ms × 50 = 10s upper bound; subprocess
    // spawner gets there in ~100ms, namespace spawner can take longer
    // on cold cgroup setup.
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
    const POLL: Duration = Duration::from_millis(200);
    let start = std::time::Instant::now();
    while start.elapsed() < HANDSHAKE_TIMEOUT {
        if state.registry.is_connected(id).await {
            return Ok(());
        }
        if !state.registry.is_registered(id).await {
            let stderr = state.supervisor.last_stderr(id).await;
            let message = if stderr.is_empty() {
                "the agent exited before it connected".to_string()
            } else {
                format!(
                    "the agent exited before it connected:\n{}",
                    stderr.join("\n")
                )
            };
            return Err(StartError {
                spawned,
                error: ApiError::AgentFailed(message),
            });
        }
        tokio::time::sleep(POLL).await;
    }
    Err(StartError {
        spawned,
        error: ApiError::Internal(format!(
            "agent {id} did not complete its handshake within {}s",
            HANDSHAKE_TIMEOUT.as_secs()
        )),
    })
}

pub async fn stop(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<AgentView>, ApiError> {
    let agent = match resolve_agent(&id, &user, &state).await {
        Err(ApiError::NotFound) => team_agent_for_admin(&id, &user, &state).await?,
        other => other?,
    };
    let id = agent.id;
    stop_agent(&state, id, user.id, serde_json::json!({})).await?;

    let agent = repo::find_by_id(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let connected = state.registry.is_connected(id).await;
    Ok(Json(AgentView::from_agent(agent, connected)))
}

/// An agent `user` does not own but may manage as an admin of the agent's
/// team. `NotFound` otherwise, so existence does not leak.
async fn team_agent_for_admin(
    s: &str,
    user: &AuthedUser,
    state: &AppState,
) -> Result<Agent, ApiError> {
    let id = AgentId::from_str(s.trim()).map_err(|_| ApiError::NotFound)?;
    let agent = repo::find_by_id(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    match agent.team_id {
        Some(team_id) if perm::is_admin(&state.db, user.id, team_id).await? => Ok(agent),
        _ => Err(ApiError::NotFound),
    }
}

/// Stop `id` (graceful shutdown frame, then the spawner), mark it
/// `stopped` and audit `agent.stopped` by `by_user` with `details`.
/// Stopping an agent that is not running only updates its status. Every
/// stop goes through here, so the supervisor leaves the agent down.
pub(crate) async fn stop_agent(
    state: &AppState,
    id: AgentId,
    by_user: lanting_core::UserId,
    details: serde_json::Value,
) -> Result<(), ApiError> {
    {
        let agent_lock = start_lock(state, id).await;
        let _guard = agent_lock.lock().await;
        // Stopped first: from here on the supervisor leaves the agent
        // down, including a restart that is already pending.
        repo::set_status(&state.db, id, AgentStatus::Stopped).await?;
        state.supervisor.forget(id).await;
        state.supervisor.clear_stderr(id).await;

        // Best-effort graceful shutdown via socket; ignore if not connected.
        if state.registry.is_connected(id).await
            && let Err(e) = state.registry.send(id, GatewayToAgent::Shutdown).await
        {
            warn!(agent_id = %id, error = ?e, "shutdown frame send failed");
        }

        if let Some(handle) = state.registry.remove(id).await
            && let Err(e) = state.spawner.stop(&handle).await
        {
            warn!(agent_id = %id, error = %e, "spawner.stop failed; continuing");
        }
    }

    audit::record_agent_action(&state.db, by_user, id, "agent.stopped", details).await;
    info!(agent_id = %id, by = %by_user, "agent stopped");
    Ok(())
}

/// Stop every agent `owner` (or, with `None`, anyone) has in `team_id`.
/// The agents are kept. Used when a member leaves a team and before a team
/// is deleted.
pub(crate) async fn stop_team_agents(
    state: &AppState,
    team_id: TeamId,
    owner: Option<lanting_core::UserId>,
    by_user: lanting_core::UserId,
    reason: &str,
) -> Result<usize, ApiError> {
    let agents = repo::list_for_team(&state.db, team_id).await?;
    let mut stopped = 0;
    for agent in agents
        .into_iter()
        .filter(|a| owner.is_none_or(|o| a.owner_id == o))
    {
        if agent.status != AgentStatus::Running && !state.registry.is_registered(agent.id).await {
            continue;
        }
        stop_agent(
            state,
            agent.id,
            by_user,
            serde_json::json!({"reason": reason, "team_id": team_id.to_string()}),
        )
        .await?;
        stopped += 1;
    }
    Ok(stopped)
}

pub async fn delete(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<axum::http::StatusCode, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    let id = agent.id;

    // Stop first if running. Under the start lock, so no start or restart
    // spawns it again while it is being removed.
    let agent_lock = start_lock(&state, id).await;
    let _guard = agent_lock.lock().await;
    state.supervisor.forget(id).await;
    state.supervisor.clear_stderr(id).await;
    repo::set_status(&state.db, id, AgentStatus::Stopped).await?;
    if state.registry.is_connected(id).await {
        let _ = state.registry.send(id, GatewayToAgent::Shutdown).await;
    }
    if let Some(handle) = state.registry.remove(id).await
        && let Err(e) = state.spawner.stop(&handle).await
    {
        warn!(agent_id = %id, error = %e, "spawner.stop during delete failed");
    }
    // Kept while its sandbox still runs, so no process is left running
    // unknown to the gateway with its link handed to another agent.
    if state.spawner.lingers(id).await {
        warn!(agent_id = %id, "agent processes survived the stop; agent kept");
        return Err(ApiError::Internal(format!(
            "agent {id} was not deleted: processes of its sandbox still run. Try again in a \
             moment, or restart the gateway"
        )));
    }

    // Audit BEFORE delete so the FK SET NULL on agent_id doesn't lose
    // the breadcrumb. (We still pass `Some(id)` — the FK rewrites to
    // NULL on cascade, but the row exists; the audit page renders
    // "agent (deleted)" gracefully.)
    audit::record_agent_action(
        &state.db,
        user.id,
        id,
        "agent.deleted",
        serde_json::json!({}),
    )
    .await;
    repo::delete(&state.db, id).await?;
    // Its secrets went with the row.
    state.secrets.forget(id).await;

    let workspace = workspace_for(&state, id);
    if let Err(e) = tokio::fs::remove_dir_all(&workspace).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!(agent_id = %id, error = %e, "workspace removal failed");
    }
    if let Err(e) = tokio::fs::remove_dir_all(database_for(&state, id)).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!(agent_id = %id, error = %e, "database removal failed");
    }
    // The files it sent go with it.
    let outbox = crate::outbox::dir(&state.workspace_root, id);
    if let Err(e) = tokio::fs::remove_dir_all(&outbox).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!(agent_id = %id, error = %e, "outbox removal failed");
    }
    // And the images its tools showed.
    let kept = crate::llm_proxy::KeptImages::of(&state.workspace_root, id);
    if let Err(e) = tokio::fs::remove_dir_all(&kept.dir).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        warn!(agent_id = %id, error = %e, "kept images removal failed");
    }

    info!(agent_id = %id, "agent deleted");
    Ok(StatusCode::NO_CONTENT)
}

/// Resolve a path parameter (UUID or agent name) and verify ownership
/// in a single step. Name lookup is owner-scoped so it doubles as the
/// ownership check; UUID lookup needs an explicit owner_id comparison.
/// Returns 404 for non-existent agents AND for agents owned by someone
/// else — don't leak existence to non-owners.
pub(crate) async fn resolve_agent(
    s: &str,
    user: &AuthedUser,
    state: &AppState,
) -> Result<Agent, ApiError> {
    let s = s.trim();
    if let Ok(id) = AgentId::from_str(s) {
        let agent = repo::find_by_id(&state.db, id)
            .await?
            .ok_or(ApiError::NotFound)?;
        if agent.owner_id != user.id {
            // Don't leak existence to non-owners.
            return Err(ApiError::NotFound);
        }
        return Ok(agent);
    }
    // Name path: find_by_owner_and_name is already owner-scoped.
    repo::find_by_owner_and_name(&state.db, user.id, s)
        .await?
        .ok_or(ApiError::NotFound)
}

/// Read rows from an agent's own database for the dashboard. The agent's
/// runtime runs the query and returns the rows over its socket; the
/// gateway never opens agent.db, which the agent's runtime writes. A stopped
/// agent is started only when `start_if_stopped` (the chat view, which
/// starts it anyway); otherwise the read fails with 409, so looking at an
/// agent does not restart one the operator stopped.
pub(crate) async fn agent_data<T: serde::de::DeserializeOwned>(
    state: &AppState,
    by_user: lanting_core::UserId,
    id: AgentId,
    query: lanting_proto::DataQuery,
    start_if_stopped: bool,
) -> Result<T, ApiError> {
    // A freshly started runtime reads its first frame only after starting
    // MCP servers; the request waits in the socket until then.
    agent_data_within(
        state,
        by_user,
        id,
        query,
        start_if_stopped,
        std::time::Duration::from_secs(60),
    )
    .await
}

/// [`agent_data`], waiting at most `wait` for the agent's answer.
pub(crate) async fn agent_data_within<T: serde::de::DeserializeOwned>(
    state: &AppState,
    by_user: lanting_core::UserId,
    id: AgentId,
    query: lanting_proto::DataQuery,
    start_if_stopped: bool,
    wait: std::time::Duration,
) -> Result<T, ApiError> {
    use lanting_proto::{AdminOutcome, DataRequest, GatewayToAgent};
    if start_if_stopped {
        ensure_running(state, by_user, id).await?;
    } else if !state.registry.is_connected(id).await {
        return Err(ApiError::Conflict(
            "agent is not running; start it to see this".into(),
        ));
    }
    let request_id = uuid::Uuid::now_v7().to_string();
    let req = DataRequest {
        request_id: request_id.clone(),
        query,
    };
    let registry = state.registry.clone();
    let reply = state
        .admin_rpc
        .call(
            &request_id,
            id,
            || async move {
                registry
                    .send(id, GatewayToAgent::DataRequest(req))
                    .await
                    .map_err(|e| format!("send: {e}"))
            },
            wait,
        )
        .await
        .map_err(|e| ApiError::Internal(format!("agent did not answer: {e}")))?;
    match reply {
        AdminOutcome::Ok { details } => serde_json::from_value(details)
            .map_err(|e| ApiError::Internal(format!("unexpected reply from agent: {e}"))),
        AdminOutcome::Error { message } => Err(ApiError::Internal(message)),
        other => Err(ApiError::Internal(format!(
            "unexpected reply from agent: {other:?}"
        ))),
    }
}

pub(crate) fn workspace_for(state: &AppState, id: AgentId) -> std::path::PathBuf {
    state.workspace_root.join(id.to_string()).join("workspace")
}

/// The directory of the agent's own database, beside its workspace and
/// out of its tools' reach.
pub(crate) fn database_for(state: &AppState, id: AgentId) -> std::path::PathBuf {
    state.workspace_root.join(id.to_string()).join("db")
}

/// Whether a model titles the agent's new chats (issue #179).
#[derive(Debug, Serialize)]
pub struct TitlesView {
    pub enabled: bool,
    /// Off by the owner's role, which the agent cannot turn on.
    pub locked: bool,
    /// The model that writes them; empty for the agent's own.
    pub model: String,
}

async fn titles_view(state: &AppState, agent: &Agent) -> TitlesView {
    let multi_user =
        policy_resolver::clamps(&state.db, agent.owner_id, state.trusted_proxies.is_some()).await;
    let policy = policy_resolver::for_session(&state.db, agent, multi_user).await;
    let owner = policy_resolver::for_owner(&state.db, agent).await;
    TitlesView {
        enabled: policy.chat_titles.enabled,
        locked: multi_user && !owner.chat_titles.enabled,
        model: crate::agent_socket::title_model(&policy, &state.models.load()),
    }
}

/// `GET /agents/{id}/titles`.
pub async fn titles_get(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<TitlesView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    Ok(Json(titles_view(&state, &agent).await))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TitlesPut {
    pub enabled: bool,
}

/// `PUT /agents/{id}/titles`: turn titles on or off for the agent, in its
/// policy override. Applies on the agent's next start.
pub async fn titles_put(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<TitlesPut>,
) -> Result<Json<TitlesView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    if req.enabled && titles_view(&state, &agent).await.locked {
        return Err(ApiError::Forbidden(
            "your role has chat titles off; a team admin can turn them on".into(),
        ));
    }
    let updated = repo::update_config(&state.db, agent.id, None, |current| {
        let mut config = current.as_object().cloned().unwrap_or_default();
        let mut policy = config
            .get("policy")
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut titles = policy
            .get("chat_titles")
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        titles.insert("enabled".into(), serde_json::Value::Bool(req.enabled));
        policy.insert("chat_titles".into(), serde_json::Value::Object(titles));
        config.insert("policy".into(), serde_json::Value::Object(policy));
        Ok::<_, std::convert::Infallible>(serde_json::Value::Object(config))
    })
    .await?;
    let Ok(updated) = updated;
    audit::record_agent_action(
        &state.db,
        user.id,
        agent.id,
        "agent.chat_titles.changed",
        serde_json::json!({ "enabled": req.enabled }),
    )
    .await;
    Ok(Json(titles_view(&state, &updated).await))
}

/// One capability that costs model calls (issue #222).
#[derive(Debug, Serialize)]
pub struct Capability {
    pub enabled: bool,
    /// Off by the owner's role, which the agent cannot turn on.
    pub locked: bool,
}

/// What an agent may do beyond its own turn (issue #222): hand a task to a
/// subagent, and ask the owner's other agents.
#[derive(Debug, Serialize)]
pub struct CapabilitiesView {
    pub subagents: Capability,
    pub agent_queries: Capability,
}

async fn capabilities_view(state: &AppState, agent: &Agent) -> CapabilitiesView {
    let multi_user =
        policy_resolver::clamps(&state.db, agent.owner_id, state.trusted_proxies.is_some()).await;
    let policy = policy_resolver::for_session(&state.db, agent, multi_user).await;
    let owner = policy_resolver::for_owner(&state.db, agent).await;
    CapabilitiesView {
        subagents: Capability {
            enabled: policy.permissions.can_spawn_subagents,
            locked: multi_user && !owner.permissions.can_spawn_subagents,
        },
        agent_queries: Capability {
            enabled: policy.permissions.can_query_other_agents,
            locked: multi_user && !owner.permissions.can_query_other_agents,
        },
    }
}

/// `GET /agents/{id}/capabilities`.
pub async fn capabilities_get(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<CapabilitiesView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    Ok(Json(capabilities_view(&state, &agent).await))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesPut {
    #[serde(default)]
    pub subagents: Option<bool>,
    #[serde(default)]
    pub agent_queries: Option<bool>,
}

/// `PUT /agents/{id}/capabilities`: turn each named capability on or off
/// for the agent, in its policy override. Applies on the agent's next
/// start.
pub async fn capabilities_put(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<CapabilitiesPut>,
) -> Result<Json<CapabilitiesView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    let view = capabilities_view(&state, &agent).await;
    if req.subagents == Some(true) && view.subagents.locked {
        return Err(ApiError::Forbidden(
            "your role has subagents off; a team admin can turn them on".into(),
        ));
    }
    if req.agent_queries == Some(true) && view.agent_queries.locked {
        return Err(ApiError::Forbidden(
            "your role does not let agents ask each other; a team admin can allow it".into(),
        ));
    }
    let updated = repo::update_config(&state.db, agent.id, None, |current| {
        let mut config = current.as_object().cloned().unwrap_or_default();
        let mut policy = config
            .get("policy")
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut permissions = policy
            .get("permissions")
            .and_then(serde_json::Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (key, value) in [
            ("can_spawn_subagents", req.subagents),
            ("can_query_other_agents", req.agent_queries),
        ] {
            if let Some(value) = value {
                permissions.insert(key.into(), serde_json::Value::Bool(value));
            }
        }
        policy.insert("permissions".into(), serde_json::Value::Object(permissions));
        config.insert("policy".into(), serde_json::Value::Object(policy));
        Ok::<_, std::convert::Infallible>(serde_json::Value::Object(config))
    })
    .await?;
    let Ok(updated) = updated;
    audit::record_agent_action(
        &state.db,
        user.id,
        agent.id,
        "agent.capabilities.changed",
        serde_json::json!({
            "subagents": req.subagents,
            "agent_queries": req.agent_queries,
        }),
    )
    .await;
    Ok(Json(capabilities_view(&state, &updated).await))
}

/// What the owner always allows in a conversation not theirs (issue
/// #255): a tool's results (`input` empty) or one exact call, with their
/// rule for what not to say there.
#[derive(Debug, Serialize, Deserialize)]
pub struct Access {
    pub scope: String,
    pub tool: String,
    #[serde(default)]
    pub input: String,
    /// The channel, account and sender of `scope`, when it is a chat
    /// app's conversation.
    #[serde(default, skip_deserializing)]
    pub channel: Option<String>,
    #[serde(default, skip_deserializing)]
    pub account: Option<String>,
    #[serde(default, skip_deserializing)]
    pub sender: Option<String>,
    pub rule: String,
    pub allowed_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AccessView {
    pub allowed: Vec<Access>,
}

/// `GET /agents/{id}/access`.
pub async fn access_get(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<AccessView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    let mut view: AccessView = agent_data(
        &state,
        user.id,
        agent.id,
        lanting_proto::DataQuery::Access,
        false,
    )
    .await?;
    for access in &mut view.allowed {
        if let Some((channel, account, sender)) = crate::channel_id_codec::decode(&access.scope) {
            access.channel = Some(channel.to_string());
            access.account = Some(account.to_string());
            access.sender = Some(sender.to_string());
        }
    }
    Ok(Json(view))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessPut {
    pub scope: String,
    pub tool: String,
    #[serde(default)]
    pub input: String,
    /// The rule for what not to say there; `null` takes the permission
    /// back.
    pub rule: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Found {
    found: bool,
    /// Made now: a tool allowed in every conversation (issue #268).
    #[serde(default)]
    created: bool,
}

/// `PUT /agents/{id}/access`: change the rule of what is always allowed,
/// or, with `rule: null`, take it back.
pub async fn access_put(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<AccessPut>,
) -> Result<Json<AccessView>, ApiError> {
    let agent = resolve_agent(&id, &user, &state).await?;
    let found: Found = agent_data(
        &state,
        user.id,
        agent.id,
        lanting_proto::DataQuery::SetAccess {
            scope: req.scope.clone(),
            tool: req.tool.clone(),
            input: req.input.clone(),
            rule: req.rule.clone(),
        },
        true,
    )
    .await?;
    if !found.found {
        return Err(ApiError::NotFound);
    }
    audit::record_agent_action(
        &state.db,
        user.id,
        agent.id,
        match (&req.rule, found.created) {
            (Some(_), true) => "agent.tool_access.allowed",
            (Some(_), false) => "agent.tool_access.changed",
            (None, _) => "agent.tool_access.revoked",
        },
        serde_json::json!({ "scope": req.scope, "tool": req.tool }),
    )
    .await;
    access_get(State(state), user, Path(id)).await
}

#[cfg(test)]
mod tests {
    use super::{check_heartbeat, check_language, check_model, check_policy_override};

    #[test]
    fn only_a_language_lanting_writes_in_is_taken() {
        assert!(check_language(None).is_ok());
        assert!(check_language(Some(&json!(null))).is_ok());
        assert!(check_language(Some(&json!("zh"))).is_ok());
        assert!(check_language(Some(&json!("en"))).is_ok());
        assert!(check_language(Some(&json!("fr"))).is_err());
        assert!(check_language(Some(&json!(1))).is_err());
    }
    #[test]
    fn a_heartbeat_goes_only_somewhere_it_can() {
        assert!(check_heartbeat(None).is_ok());
        assert!(check_heartbeat(Some(&json!({"interval_seconds": 60}))).is_ok());
        for to in ["last", "web", "telegram"] {
            assert!(
                check_heartbeat(Some(&json!({"deliver": to}))).is_ok(),
                "{to}"
            );
        }
        for to in [
            json!(""),
            json!("Telegram"),
            json!("ch|telegram|bot|42"),
            json!(1),
        ] {
            assert!(
                check_heartbeat(Some(&json!({"deliver": to}))).is_err(),
                "{to}"
            );
        }
    }

    use serde_json::json;

    #[tokio::test]
    async fn the_model_must_be_listed() {
        let (state, _) = crate::auth::tests::state_with(false).await;
        state
            .models
            .store(std::sync::Arc::new(crate::model_catalog::ModelCatalog {
                default_model: None,
                title_model: None,
                models: vec![crate::model_catalog::ModelEntry {
                    id: "openai:gpt-5".into(),
                    label: None,
                    max_output_tokens: None,
                    vision: None,
                    video: None,
                    thinking: None,
                    context_window: None,
                    fallback: Vec::new(),
                    price: None,
                }],
            }));
        assert!(check_model(&state, None).is_ok());
        assert!(check_model(&state, Some(&json!(null))).is_ok());
        assert!(check_model(&state, Some(&json!("openai:gpt-5"))).is_ok());
        assert!(check_model(&state, Some(&json!("gpt-5"))).is_err());
        assert!(check_model(&state, Some(&json!("openai:gpt-4o"))).is_err());
        assert!(check_model(&state, Some(&json!(5))).is_err());
    }

    #[tokio::test]
    async fn a_deleted_agent_takes_its_workspace_outbox_and_kept_images() {
        let (mut state, owner) = crate::auth::tests::state_with(false).await;
        let root = tempfile::tempdir().unwrap();
        state.workspace_root = root.path().to_path_buf();
        let agent = lanting_db::repo::agents::create(
            &state.db,
            lanting_db::repo::agents::NewAgent {
                owner_id: owner,
                team_id: None,
                name: "gone",
                config: json!({}),
            },
        )
        .await
        .unwrap();
        let kept = crate::llm_proxy::KeptImages::of(root.path(), agent.id);
        for dir in [
            super::workspace_for(&state, agent.id),
            crate::outbox::dir(root.path(), agent.id),
            kept.dir.clone(),
        ] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("x"), b"x").unwrap();
        }
        let user = crate::auth::AuthedUser {
            id: owner,
            display_name: "owner".into(),
            operator: true,
        };
        super::delete(
            axum::extract::State(state.clone()),
            user,
            axum::extract::Path(agent.id.to_string()),
        )
        .await
        .unwrap();
        assert!(!super::workspace_for(&state, agent.id).exists());
        assert!(!crate::outbox::dir(root.path(), agent.id).exists());
        assert!(!kept.dir.exists());
    }

    #[test]
    fn policy_override_must_parse_and_validate() {
        assert!(check_policy_override(&json!(null)).is_ok());
        assert!(
            check_policy_override(&json!({
                "permissions": { "can_use_shell": false },
                "hooks": { "pre_tool_use": [{ "tool": "shell", "deny": ["^echo"] }] }
            }))
            .is_ok()
        );
        for bad in [
            json!({ "permissions": { "can_use_shell": "no" } }),
            json!({ "hooks": { "pre_tool_use": [{ "tool": "shell", "deny": ["[unclosed"] }] } }),
            json!({ "hooks": { "pre_tool_use": [{ "tool": "", "deny": ["x"] }] } }),
        ] {
            assert!(check_policy_override(&bad).is_err(), "{bad}");
        }
    }
}
