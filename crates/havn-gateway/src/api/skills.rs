//! `/agents/:id/skills`, `/agents/:id/curator/reports`, and the
//! pin/unpin endpoints (spec §9.3, §9.5).
//!
//! Skill rows are read by the agent's runtime from its own agent.db
//! (started if needed); the gateway never opens the file. Pin / unpin route through the agent socket as
//! [`havn_proto::SkillPinRequest`] frames so `skills_index` stays
//! single-writer (spec §5.2). The dashboard surfaces "agent must be
//! running" if the runtime is offline (HTTP 409).

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use havn_db::agent::skills_index::{CuratableSkill, SkillProblem, Source};
use havn_proto::{AdminOutcome, GatewayToAgent, SkillPinRequest};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use uuid::Uuid;

use crate::AppState;
use crate::admin_rpc::{AdminRpcCallError, RpcError};
use crate::api::ApiError;
use crate::audit;
use crate::auth::AuthedUser;
use crate::skill_install;

const DEFAULT_LIMIT: u32 = 200;

#[derive(Debug, Serialize)]
pub struct SkillView {
    pub name: String,
    pub description: String,
    pub source: String,
    pub pinned: bool,
    pub use_count: i64,
    pub last_used_at: Option<DateTime<Utc>>,
    /// Its directory under the workspace's `skills/`.
    pub dir: Option<String>,
}

impl From<CuratableSkill> for SkillView {
    fn from(s: CuratableSkill) -> Self {
        Self {
            name: s.name,
            description: s.description,
            source: match s.source {
                Source::Bundled => "bundled",
                Source::Workspace => "workspace",
            }
            .into(),
            pinned: s.pinned,
            use_count: s.use_count,
            last_used_at: s.last_used_at,
            dir: s.dir,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ListResponse {
    pub agent_id: String,
    pub active: Vec<SkillView>,
    pub archived: Vec<SkillView>,
    /// Directories of `skills/` whose skill is not used, and why.
    pub problems: Vec<SkillProblem>,
    pub uninitialised: bool,
}

pub async fn list(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<ListResponse>, ApiError> {
    let agent = crate::api::agents::resolve_agent(&id, &user, &state).await?;
    let agent_id = agent.id;
    #[derive(serde::Deserialize)]
    struct Rows {
        active: Vec<CuratableSkill>,
        archived: Vec<CuratableSkill>,
        // Not sent by a runtime before 0.3.4.
        #[serde(default)]
        problems: Vec<SkillProblem>,
    }
    let Rows {
        active,
        archived,
        problems,
    } = crate::api::agents::agent_data(
        &state,
        user.id,
        agent_id,
        havn_proto::DataQuery::Skills {
            limit: DEFAULT_LIMIT,
        },
        false,
    )
    .await?;
    Ok(Json(ListResponse {
        agent_id: agent_id.to_string(),
        active: active.into_iter().map(SkillView::from).collect(),
        archived: archived.into_iter().map(SkillView::from).collect(),
        problems,
        uninitialised: false,
    }))
}

/// Agent `id` when `user` may install skills in it: its owner, where the
/// policy lets skills be installed. And its workspace.
async fn installs_in(
    state: &AppState,
    user: &AuthedUser,
    id: &str,
) -> Result<(havn_core::AgentId, std::path::PathBuf), ApiError> {
    let agent = crate::api::agents::resolve_agent(id, user, state).await?;
    if agent.owner_id != user.id {
        return Err(ApiError::Forbidden(
            "only the agent's owner installs its skills".into(),
        ));
    }
    let policy =
        crate::policy_resolver::for_session(&state.db, &agent, state.trusted_proxies.is_some())
            .await;
    if !policy.permissions.can_install_skills {
        return Err(ApiError::Forbidden(
            "this agent's policy does not let skills be installed (can_install_skills)".into(),
        ));
    }
    let workspace = crate::api::agents::workspace_for(state, agent.id);
    Ok((agent.id, workspace))
}

/// Packages unpacked at once, across all agents: each is held in memory.
static UNPACKING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// How long a package may take to be sent.
const UPLOAD_TIME: Duration = Duration::from_secs(120);

async fn staged(
    user: &AuthedUser,
    agent: havn_core::AgentId,
    workspace: std::path::PathBuf,
    name: String,
    bytes: Vec<u8>,
    within: Option<String>,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    crate::workspace::ensure(&workspace)
        .await
        .map_err(|e| ApiError::Internal(format!("workspace: {e}")))?;
    let user = user.id;
    tokio::task::spawn_blocking(move || {
        skill_install::stage(user, agent, &workspace, &name, &bytes, within.as_deref())
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .map(Json)
    .map_err(ApiError::BadRequest)
}

#[derive(Debug, Deserialize)]
pub struct PackageQuery {
    pub name: String,
}

/// `POST /agents/:id/skills/packages?name=`: a .md, .zip or .tar.gz file to
/// install skills from (issue #442); they are shown, and not installed yet.
pub async fn package_upload(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Query(q): Query<PackageQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    if headers.get(crate::api::files::UPLOAD_HEADER).is_none() {
        return Err(ApiError::Forbidden(format!(
            "an upload carries the {} header",
            crate::api::files::UPLOAD_HEADER
        )));
    }
    let (agent, workspace) = installs_in(&state, &user, &id).await?;
    let _turn = UNPACKING
        .acquire()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let most = skill_install::MAX_PACKED_BYTES;
    let bytes = tokio::time::timeout(UPLOAD_TIME, axum::body::to_bytes(body, most))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or_else(|| {
            ApiError::BadRequest(format!(
                "the upload broke off, or the file is over {} MB",
                most / (1024 * 1024)
            ))
        })?;
    staged(&user, agent, workspace, q.name, bytes.to_vec(), None).await
}

#[derive(Debug, Deserialize)]
pub struct PackageUrl {
    pub url: String,
}

/// `POST /agents/:id/skills/packages/fetch`: the same from an address.
pub async fn package_fetch(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(from): Json<PackageUrl>,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    let (agent, workspace) = installs_in(&state, &user, &id).await?;
    let source = skill_install::source(&from.url).map_err(ApiError::BadRequest)?;
    let _turn = UNPACKING
        .acquire()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let bytes = skill_install::download(source.url)
        .await
        .map_err(ApiError::BadRequest)?;
    staged(&user, agent, workspace, source.name, bytes, source.within).await
}

#[derive(Debug, Deserialize)]
pub struct InstallRequest {
    pub skills: Vec<skill_install::Chosen>,
}

/// `POST /agents/:id/skills/packages/:package/install`: install some of the
/// skills shown, as they were shown; what became of each.
pub async fn package_install(
    State(state): State<AppState>,
    user: AuthedUser,
    Path((id, package)): Path<(String, String)>,
    Json(wanted): Json<InstallRequest>,
) -> Result<Json<Vec<skill_install::Outcome>>, ApiError> {
    let (agent, workspace) = installs_in(&state, &user, &id).await?;
    let by = user.id;
    let done = tokio::task::spawn_blocking(move || {
        skill_install::install(by, agent, &workspace, &package, &wanted.skills)
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .ok_or_else(|| {
        ApiError::Conflict("that was too long ago; send the file or the address again".into())
    })?;
    for (name, dir) in done.iter().filter_map(|o| o.installed.as_ref()) {
        audit::record_agent_action(
            &state.db,
            user.id,
            agent,
            "skill.installed",
            serde_json::json!({"name": name, "dir": dir}),
        )
        .await;
    }
    Ok(Json(done))
}

/// `DELETE /agents/:id/skills/packages/:package`: forget one shown.
pub async fn package_dismiss(
    user: AuthedUser,
    Path((_, package)): Path<(String, String)>,
) -> StatusCode {
    skill_install::dismiss(user.id, &package);
    StatusCode::NO_CONTENT
}

/// `DELETE /agents/:id/skills/dirs/:dir`: take a skill out of use, its
/// directory moved from `skills/` to `.archive/`.
pub async fn remove(
    State(state): State<AppState>,
    user: AuthedUser,
    Path((id, dir)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let (agent, workspace) = installs_in(&state, &user, &id).await?;
    let name = dir.clone();
    let there = tokio::task::spawn_blocking(move || skill_install::remove(&workspace, &name))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("removing the skill: {e}")))?;
    if !there {
        return Err(ApiError::NotFound);
    }
    audit::record_agent_action(
        &state.db,
        user.id,
        agent,
        "skill.removed",
        serde_json::json!({"dir": dir}),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
pub struct CuratorReportFile {
    /// Filename (e.g. `20260503T143007Z.md`); the dashboard renders
    /// the body inline so we don't expose absolute paths to the API.
    pub name: String,
    pub size_bytes: u64,
    pub modified_at: Option<DateTime<Utc>>,
    pub body: String,
}

#[derive(Debug, Serialize)]
pub struct CuratorReportsResponse {
    pub agent_id: String,
    pub reports: Vec<CuratorReportFile>,
    pub uninitialised: bool,
}

pub async fn curator_reports(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<CuratorReportsResponse>, ApiError> {
    let agent = crate::api::agents::resolve_agent(&id, &user, &state).await?;
    let agent_id = agent.id;
    let workspace = state
        .workspace_root
        .join(agent_id.to_string())
        .join("workspace");
    // The workspace is agent-writable: open it and `.curator` without
    // following symlinks and read only regular files.
    let found = tokio::task::spawn_blocking(move || read_curator_reports(&workspace))
        .await
        .map_err(|e| ApiError::Internal(format!("curator reports task: {e}")))?;
    let Some(mut reports) = found else {
        return Ok(Json(CuratorReportsResponse {
            agent_id: agent_id.to_string(),
            reports: Vec::new(),
            uninitialised: true,
        }));
    };
    // Newest first.
    reports.sort_by(|a, b| b.name.cmp(&a.name));
    Ok(Json(CuratorReportsResponse {
        agent_id: agent_id.to_string(),
        reports,
        uninitialised: false,
    }))
}

/// Caps on one curator report, on how many are returned and on their
/// total size.
const MAX_REPORT_BYTES: u64 = 1024 * 1024;
const MAX_REPORTS: usize = 200;
/// How many report files are looked at to find the newest ones.
const MAX_REPORTS_SCANNED: usize = 5000;
const MAX_REPORTS_TOTAL_BYTES: usize = 8 * 1024 * 1024;

/// `None` when the workspace or its `.curator` directory does not exist.
fn read_curator_reports(workspace: &std::path::Path) -> Option<Vec<CuratorReportFile>> {
    let ws = crate::agent_files::WorkspaceDir::open(workspace).ok()?;
    let dir = ws.subdir(".curator").ok().flatten()?;
    let mut files = dir
        .regular_files(|name| name.ends_with(".md"), MAX_REPORTS_SCANNED)
        .unwrap_or_default();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.truncate(MAX_REPORTS);
    let mut total = 0usize;
    let reports = files
        .into_iter()
        .map(|(name, metadata)| {
            let body = if total >= MAX_REPORTS_TOTAL_BYTES {
                "(omitted: report size limit reached)".into()
            } else {
                match dir.read_text(&name, MAX_REPORT_BYTES) {
                    Ok(Some(text)) => text,
                    _ => "(failed to read report)".into(),
                }
            };
            total += body.len();
            CuratorReportFile {
                size_bytes: metadata.len(),
                modified_at: metadata.modified().ok().and_then(|t| {
                    let dur = t.duration_since(std::time::UNIX_EPOCH).ok()?;
                    DateTime::<Utc>::from_timestamp(
                        i64::try_from(dur.as_secs()).ok()?,
                        dur.subsec_nanos(),
                    )
                }),
                name,
                body,
            }
        })
        .collect();
    Some(reports)
}

/// `POST /agents/:id/skills/:name/pin` and `.../unpin` — flip the
/// `pinned` flag on a workspace skill via the agent socket. Pinned
/// skills are immune to the curator (spec §9.5). Same status-code
/// shape as `memory::forget` (spec §5.2 single-writer).
pub async fn pin(
    State(state): State<AppState>,
    user: AuthedUser,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    set_pinned(state, user, &id, &name, true).await
}

pub async fn unpin(
    State(state): State<AppState>,
    user: AuthedUser,
    Path((id, name)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    set_pinned(state, user, &id, &name, false).await
}

async fn set_pinned(
    state: AppState,
    user: AuthedUser,
    id: &str,
    name: &str,
    pinned: bool,
) -> Result<StatusCode, ApiError> {
    let agent = crate::api::agents::resolve_agent(id, &user, &state).await?;
    let agent_id = agent.id;
    if !state.registry.is_connected(agent_id).await {
        return Err(ApiError::Conflict(
            "agent is not running — start it to apply skill edits (spec §5.2 single-writer)".into(),
        ));
    }
    // Defence in depth — keep prompt-injection-supplied skill names
    // away from any future filesystem op the runtime might add to the
    // pin path. Same shape as `skill_manage::validate_name`.
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(ApiError::BadRequest(
            "skill name must be kebab-case (lowercase, digits, '-', '_' only, ≤ 64 chars)".into(),
        ));
    }

    let request_id = Uuid::now_v7().to_string();
    let req = SkillPinRequest {
        request_id: request_id.clone(),
        name: name.into(),
        pinned,
    };
    let registry = state.registry.clone();
    let agent_for_send = agent_id;
    let result = state
        .admin_rpc
        .call(
            &request_id,
            agent_id,
            || async move {
                registry
                    .send(agent_for_send, GatewayToAgent::SkillPinRequest(req))
                    .await
                    .map_err(|e| format!("send: {e}"))
            },
            Duration::from_secs(10),
        )
        .await;

    match result {
        Ok(AdminOutcome::Ok { .. }) => {
            audit::record_agent_action(
                &state.db,
                user.id,
                agent_id,
                if pinned {
                    "skill.pinned"
                } else {
                    "skill.unpinned"
                },
                serde_json::json!({"name": name}),
            )
            .await;
            Ok(StatusCode::NO_CONTENT)
        }
        Ok(AdminOutcome::NotFound) => Err(ApiError::NotFound),
        Ok(AdminOutcome::Error { message }) => Err(ApiError::Internal(message)),
        Err(AdminRpcCallError::Send(e)) => Err(ApiError::Internal(format!("rpc send: {e}"))),
        Err(AdminRpcCallError::Rpc(RpcError::Timeout(_))) => Err(ApiError::Internal(
            "agent runtime did not reply to skill.pin within 10s".into(),
        )),
        Err(AdminRpcCallError::Rpc(RpcError::ChannelClosed)) => Err(ApiError::Conflict(
            "agent disconnected before reply arrived; retry once the agent reconnects".into(),
        )),
    }
}
