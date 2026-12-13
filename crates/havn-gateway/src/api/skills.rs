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
use crate::shared_skills::{self, Gate};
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
    /// What the rules on skills tell it by.
    pub sha256: Option<String>,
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
            sha256: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ListResponse {
    pub agent_id: String,
    pub active: Vec<SkillView>,
    pub archived: Vec<SkillView>,
    /// Directories of `skills/` whose skill is not used, and why.
    pub problems: Vec<ProblemView>,
    /// Whether the caller may install and remove skills.
    pub installs: bool,
    pub uninitialised: bool,
}

/// A [`SkillProblem`], and the hash of its SKILL.md when that is a skill: one
/// the rules keep out can be let in by it.
#[derive(Debug, Serialize)]
pub struct ProblemView {
    #[serde(flatten)]
    pub problem: SkillProblem,
    pub sha256: Option<String>,
}

pub async fn list(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<ListResponse>, ApiError> {
    let agent = crate::api::agents::resolve_agent(&id, &user, &state).await?;
    let agent_id = agent.id;
    let installs = why_not(&state, &user, &agent).await.is_none();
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
    let mut active: Vec<SkillView> = active.into_iter().map(SkillView::from).collect();
    let dirs: Vec<Option<String>> = active
        .iter()
        .map(|s| s.dir.clone().filter(|_| s.source == "workspace"))
        .collect();
    let count = dirs.len();
    let dirs: Vec<Option<String>> = dirs
        .into_iter()
        .chain(problems.iter().map(|p| Some(p.dir.clone())))
        .collect();
    let workspace = crate::api::agents::workspace_for(&state, agent_id);
    let mut hashes = tokio::task::spawn_blocking(move || shared_skills::hashes(&workspace, &dirs))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let of_problems = hashes.split_off(count);
    for (skill, sha256) in active.iter_mut().zip(hashes) {
        skill.sha256 = sha256;
    }
    let problems = problems
        .into_iter()
        .zip(of_problems)
        .map(|(problem, sha256)| ProblemView { problem, sha256 })
        .collect();
    Ok(Json(ListResponse {
        agent_id: agent_id.to_string(),
        active,
        archived: archived.into_iter().map(SkillView::from).collect(),
        problems,
        installs,
        uninitialised: false,
    }))
}

/// Why `user` may not install skills in `agent`: it takes its owner, and a
/// policy that lets skills be installed.
async fn why_not(
    state: &AppState,
    user: &AuthedUser,
    agent: &havn_db::repo::agents::Agent,
) -> Option<&'static str> {
    if agent.owner_id != user.id {
        return Some("only the agent's owner installs its skills");
    }
    let policy =
        crate::policy_resolver::for_session(&state.db, agent, state.trusted_proxies.is_some())
            .await;
    (!policy.permissions.can_install_skills)
        .then_some("this agent's policy does not let skills be installed (can_install_skills)")
}

/// Where skills are installed.
#[derive(Clone)]
struct Place {
    /// `None` for those for every agent.
    agent: Option<havn_core::AgentId>,
    /// The workspace, or the directory of those.
    root: std::path::PathBuf,
    /// The directory of those.
    shared: std::path::PathBuf,
}

impl Place {
    /// What is let into it, as the rules are now. Blocks.
    fn gate(&self) -> Gate {
        Gate::of(&self.shared, self.agent.is_none())
    }

    /// Record `action` on it by `user`.
    async fn audit(
        &self,
        state: &AppState,
        user: havn_core::UserId,
        action: &str,
        details: serde_json::Value,
    ) {
        match self.agent {
            Some(agent) => {
                audit::record_agent_action(&state.db, user, agent, action, details).await;
            }
            None => {
                let action = format!("shared_{action}");
                audit::record_user_action(&state.db, user, &action, details).await;
            }
        }
    }
}

/// The skills for every agent, when `user` may change them: no one but the
/// host's operator is above the teams of a gateway behind a proxy.
fn for_all(state: &AppState) -> Result<Place, ApiError> {
    if state.trusted_proxies.is_some() {
        return Err(ApiError::Forbidden(format!(
            "skills for every agent, and the rules on skills, are gateway-wide; with trust_header \
             enabled they can only be changed on the host, in {}",
            state.shared_skills.display()
        )));
    }
    Ok(Place {
        agent: None,
        root: state.shared_skills.as_ref().clone(),
        shared: state.shared_skills.as_ref().clone(),
    })
}

/// Agent `id` when `user` may install skills in it.
async fn installs_in(state: &AppState, user: &AuthedUser, id: &str) -> Result<Place, ApiError> {
    let agent = crate::api::agents::resolve_agent(id, user, state).await?;
    if let Some(why) = why_not(state, user, &agent).await {
        return Err(ApiError::Forbidden(why.into()));
    }
    Ok(Place {
        agent: Some(agent.id),
        root: crate::api::agents::workspace_for(state, agent.id),
        shared: state.shared_skills.as_ref().clone(),
    })
}

/// Packages sent or downloaded at once, and unpacked at once, across all
/// agents: each is held in memory.
static COMING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);
static UNPACKING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// How long a package may take to be sent.
const UPLOAD_TIME: Duration = Duration::from_secs(120);

/// A package of a person's on its way: one at a time, until it is unpacked,
/// though its request ends before.
struct Coming {
    _mine: crate::transcribe::UserCall,
    _room: tokio::sync::SemaphorePermit<'static>,
}

impl Coming {
    async fn take(user: &AuthedUser) -> Result<Self, ApiError> {
        let mine =
            crate::transcribe::UserCall::take("skill_package", user.id).ok_or_else(|| {
                ApiError::Conflict("another package of yours is being read; wait for it".into())
            })?;
        let room = COMING
            .acquire()
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        Ok(Self {
            _mine: mine,
            _room: room,
        })
    }
}

/// What came: the name that says what it is, and where it is from.
struct Package {
    name: String,
    from: String,
    bytes: Vec<u8>,
    within: Option<String>,
}

async fn staged(
    user: &AuthedUser,
    coming: Coming,
    place: Place,
    package: Package,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    if place.agent.is_some() {
        crate::workspace::ensure(&place.root)
            .await
            .map_err(|e| ApiError::Internal(format!("workspace: {e}")))?;
    }
    let user = user.id;
    let turn = UNPACKING
        .acquire()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    // Before, as it goes on though its request ends.
    tokio::spawn(async {
        tokio::time::sleep(skill_install::STAGED_FOR + Duration::from_secs(60)).await;
        skill_install::expire();
    });
    let shown = tokio::task::spawn_blocking(move || {
        let _held = (coming, turn);
        let Package {
            name,
            from,
            bytes,
            within,
        } = package;
        skill_install::stage(
            user,
            place.agent,
            &place.root,
            &place.gate(),
            &name,
            &from,
            &bytes,
            within.as_deref(),
        )
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .map_err(ApiError::BadRequest)?;
    Ok(Json(shown))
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
    let place = installs_in(&state, &user, &id).await?;
    upload(&user, place, q, &headers, body).await
}

/// `POST /skills/packages?name=`: the same for every agent (issue #447).
pub async fn shared_upload(
    State(state): State<AppState>,
    user: AuthedUser,
    Query(q): Query<PackageQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    upload(&user, for_all(&state)?, q, &headers, body).await
}

async fn upload(
    user: &AuthedUser,
    place: Place,
    q: PackageQuery,
    headers: &HeaderMap,
    body: Body,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    if headers.get(crate::api::files::UPLOAD_HEADER).is_none() {
        return Err(ApiError::Forbidden(format!(
            "an upload carries the {} header",
            crate::api::files::UPLOAD_HEADER
        )));
    }
    let coming = Coming::take(user).await?;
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
    let package = Package {
        from: q.name.clone(),
        name: q.name,
        bytes: Vec::from(bytes),
        within: None,
    };
    staged(user, coming, place, package).await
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
    let place = installs_in(&state, &user, &id).await?;
    fetch(&user, place, from).await
}

/// `POST /skills/packages/fetch`: the same for every agent.
pub async fn shared_fetch(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(from): Json<PackageUrl>,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    fetch(&user, for_all(&state)?, from).await
}

async fn fetch(
    user: &AuthedUser,
    place: Place,
    from: PackageUrl,
) -> Result<Json<skill_install::StagedView>, ApiError> {
    let source = skill_install::source(&from.url).map_err(ApiError::BadRequest)?;
    let at = place.clone();
    let gate = tokio::task::spawn_blocking(move || at.gate())
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let coming = Coming::take(user).await?;
    // For the audit log: a query may hold what opens it.
    let mut from = source.url.clone();
    from.set_query(None);
    from.set_fragment(None);
    let bytes = skill_install::download(source.url, &gate)
        .await
        .map_err(ApiError::BadRequest)?;
    let package = Package {
        name: source.name,
        from: from.into(),
        bytes,
        within: source.within,
    };
    staged(user, coming, place, package).await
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
    let place = installs_in(&state, &user, &id).await?;
    install(state, user.id, place, package, wanted).await
}

/// `POST /skills/packages/:package/install`: the same for every agent.
pub async fn shared_install(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(package): Path<String>,
    Json(wanted): Json<InstallRequest>,
) -> Result<Json<Vec<skill_install::Outcome>>, ApiError> {
    let place = for_all(&state)?;
    install(state, user.id, place, package, wanted).await
}

async fn install(
    state: AppState,
    by: havn_core::UserId,
    place: Place,
    package: String,
    wanted: InstallRequest,
) -> Result<Json<Vec<skill_install::Outcome>>, ApiError> {
    // On its own: what is installed is audited though the page is gone.
    let (done, _) = tokio::spawn(async move {
        let at = place.clone();
        let installed = tokio::task::spawn_blocking(move || {
            let gate = at.gate();
            skill_install::install(by, at.agent, &at.root, &gate, &package, &wanted.skills)
        })
        .await;
        if let Ok(Some(Ok((done, origin)))) = &installed {
            for outcome in done {
                let Some((name, dir)) = &outcome.installed else {
                    continue;
                };
                place
                    .audit(
                        &state,
                        by,
                        "skill.installed",
                        serde_json::json!({
                            "name": name,
                            "dir": dir,
                            "replaced": outcome.replaced,
                            "from": origin.from,
                            "package_sha256": origin.sha256,
                        }),
                    )
                    .await;
            }
        }
        installed
    })
    .await
    .and_then(|installed| installed)
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .ok_or_else(|| {
        ApiError::Conflict("that was too long ago; send the file or the address again".into())
    })?
    .map_err(ApiError::BadRequest)?;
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

/// `DELETE /skills/packages/:package`: the same.
pub async fn shared_dismiss(user: AuthedUser, Path(package): Path<String>) -> StatusCode {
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
    let place = installs_in(&state, &user, &id).await?;
    take_out(state, user.id, place, dir).await
}

/// `DELETE /skills/dirs/:dir`: the same for every agent.
pub async fn shared_remove(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(dir): Path<String>,
) -> Result<StatusCode, ApiError> {
    let place = for_all(&state)?;
    take_out(state, user.id, place, dir).await
}

async fn take_out(
    state: AppState,
    by: havn_core::UserId,
    place: Place,
    dir: String,
) -> Result<StatusCode, ApiError> {
    let there = tokio::spawn(async move {
        let (root, name) = (place.root.clone(), dir.clone());
        let there = tokio::task::spawn_blocking(move || skill_install::remove(&root, &name)).await;
        if let Ok(Ok(true)) = &there {
            place
                .audit(&state, by, "skill.removed", serde_json::json!({"dir": dir}))
                .await;
        }
        there
    })
    .await
    .and_then(|there| there)
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .map_err(|e| ApiError::Internal(format!("removing the skill: {e}")))?;
    if !there {
        return Err(ApiError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The skills for every agent, and the rules on skills.
#[derive(Debug, Serialize)]
pub struct SharedView {
    /// Where they are on the host.
    pub dir: String,
    pub editable: bool,
    pub skills: Vec<shared_skills::SharedSkill>,
    pub rules: havn_core::skill::Rules,
    /// Of the rules, to change them by.
    pub version: String,
    /// Why the rules cannot be read; agents use no skill of their own then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// What of it agents that run as other users cannot read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed: Option<String>,
}

/// `GET /skills`: what every agent is given, and what is kept out of them
/// (issue #447), for anyone signed in: each has them in their agents.
pub async fn shared(
    State(state): State<AppState>,
    _user: AuthedUser,
) -> Result<Json<SharedView>, ApiError> {
    let editable = state.trusted_proxies.is_none();
    let dir = std::sync::Arc::clone(&state.shared_skills);
    let view = tokio::task::spawn_blocking(move || {
        let (rules, problem) = match shared_skills::rules(&dir) {
            Ok(rules) => (rules, None),
            Err(why) => (Default::default(), Some(why)),
        };
        SharedView {
            dir: dir.display().to_string(),
            editable,
            skills: shared_skills::list(&dir),
            rules: rules.0,
            version: rules.1,
            problem,
            closed: shared_skills::closed(&dir),
        }
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(view))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RulesPut {
    pub version: String,
    pub rules: havn_core::skill::Rules,
}

/// `PUT /skills/rules`: which skills agents may use, from their next message
/// on.
pub async fn set_rules(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(put): Json<RulesPut>,
) -> Result<Json<SharedView>, ApiError> {
    let place = for_all(&state)?;
    let details = serde_json::json!({
        "only_allowed": put.rules.only_allowed,
        "blocked": put.rules.blocked,
        "allowed": put.rules.allowed,
    });
    let written = tokio::task::spawn_blocking(move || {
        shared_skills::set_rules(&place.shared, &put.version, put.rules)
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?
    .map_err(ApiError::BadRequest)?;
    if !written {
        return Err(ApiError::Conflict(
            "the rules changed since they were read; load them again and retry".into(),
        ));
    }
    audit::record_user_action(&state.db, user.id, "skill_rules.updated", details).await;
    shared(State(state), user).await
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
