//! MCP (Model Context Protocol) client integration.
//!
//! Operator-installed MCP server binaries under
//! `/usr/share/lanting/mcp-servers/<name>` are spawned as agent-runtime
//! child processes (decision #4: inherit namespace + landlock + seccomp
//! + cgroup). Each spawn does the standard MCP `initialize` handshake,
//!   lists the server's tools, and registers each as
//!   `mcp__<server>__<tool>` in the runtime's `ToolRegistry` (when
//!   `policy.permissions.can_use_mcp` is true and the server is in the
//!   policy whitelist).
//!
//! v1 scope (decisions locked above the implementation):
//! - **Tools only.** Resources / Prompts deferred — Resources fight
//!   with the frozen-system-prompt invariant and Prompts
//!   overlap with `SKILL.md`.
//! - **stdio, or remote.** A server with a `url` is remote (issue #234):
//!   Streamable HTTP or HTTP+SSE through the agent's network egress
//!   ([`remote`]); its OAuth is the gateway's.
//! - **No agent-side install.** Binaries are operator-managed; agents
//!   can only invoke whitelisted ones. Same posture as "no
//!   marketplace, no skill registry."
//!
//! Failure mode is fail-soft: a server that doesn't start, doesn't
//! handshake, or doesn't list tools just doesn't register — the
//! agent boots without it and logs the reason. We do NOT crash the
//! agent for one broken MCP server. How each started goes to the
//! gateway ([`lanting_proto::McpStatus`]) for the agent's settings page.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use lanting_core::{McpServerConfig, Policy};
use lanting_proto::{AgentToGateway, McpServerStatus, McpStatus};
use rmcp::RoleClient;
use rmcp::ServiceExt as _;
use rmcp::model::{CallToolRequestParams, CallToolResult, Tool as McpTool};
use rmcp::service::{RunningService, ServiceError};
use rmcp::transport::child_process::TokioChildProcess;
use serde_json::json;
use sqlx::SqlitePool;
use std::os::fd::AsRawFd as _;
use std::os::unix::net::UnixStream;
use tokio::process::Command;
use tokio::sync::mpsc;
use tracing::{info, warn};

pub mod remote;
pub mod tool;

/// How the agent's MCP servers are, as last sent to the gateway.
static STATUS: Mutex<Vec<McpServerStatus>> = Mutex::new(Vec::new());
/// Where [`STATUS`] goes.
static REPORT: OnceLock<mpsc::Sender<AgentToGateway>> = OnceLock::new();

/// Send how the servers started to the gateway through `writer`, and later
/// changes too.
pub fn report_to(writer: mpsc::Sender<AgentToGateway>) {
    let _ = REPORT.set(writer);
    send_status();
}

fn send_status() {
    let Some(writer) = REPORT.get() else {
        return;
    };
    let servers = STATUS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if writer
        .try_send(AgentToGateway::McpStatus(McpStatus { servers }))
        .is_err()
    {
        warn!("the MCP servers' status could not be sent to the gateway");
    }
}

/// `error` as a status keeps it: the agent's secrets redacted, cut.
fn status_error(error: &str) -> String {
    let redacted = crate::secrets::redact(error);
    if redacted.chars().count() <= lanting_proto::MAX_MCP_ERROR_CHARS {
        return redacted;
    }
    let cut: String = redacted
        .chars()
        .take(lanting_proto::MAX_MCP_ERROR_CHARS)
        .collect();
    format!("{cut}…")
}

/// A call to `server` failed on its connection: its status says so.
fn call_failed(server: &str, error: &str) {
    {
        let mut status = STATUS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(entry) = status.iter_mut().find(|s| s.name == server) else {
            return;
        };
        let error = status_error(error);
        if entry.error.as_deref() == Some(error.as_str()) {
            return;
        }
        entry.error = Some(error);
    }
    send_status();
}

/// On-host directory where operators place MCP server binaries.
/// Inside the agent namespace this path resolves through the existing
/// `/usr` bind mount (spawner ns_setup), so no extra mount logic is
/// needed for v1 — operators put binaries at
/// `/usr/share/lanting/mcp-servers/<binary>` on the host and they're
/// automatically visible (and Landlock-allowed via the `/usr` rule)
/// inside the agent.
pub const MCP_SERVERS_DIR: &str = "/usr/share/lanting/mcp-servers";

/// The servers the agent's own settings define as they run (from
/// `Welcome`): only theirs resolve `secret:<name>` in `env`. A server a
/// role supplies, which a team admin writes, never gets the owner's
/// secrets (issue #233).
static OWN_SERVERS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Set once, from `Welcome`.
pub fn set_own_servers(names: Vec<String>) {
    let _ = OWN_SERVERS.set(names);
}

fn is_own(name: &str) -> bool {
    OWN_SERVERS
        .get()
        .is_some_and(|own| own.iter().any(|n| n == name))
}

/// Live handles to every successfully-spawned MCP server for this
/// agent session. Read by `McpToolHandle::execute` to forward
/// `tools/call`. Held in an `Arc` so the registry can clone cheaply
/// across many `McpToolHandle` instances (one per server tool).
pub struct McpServers {
    clients: HashMap<String, Arc<McpClient>>,
}

#[allow(clippy::missing_fields_in_debug)]
impl std::fmt::Debug for McpServers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServers")
            .field("server_count", &self.clients.len())
            .field("server_names", &self.clients.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// One live MCP server connection.
pub struct McpClient {
    /// Server name as it appears in `policy.mcp_servers` — used to
    /// build the `mcp__<server>__<tool>` registry name.
    pub server_name: String,
    /// Tools the server reported via `tools/list` at handshake time.
    pub tools: Vec<McpTool>,
    /// rmcp service handle. Kept behind a mutex-free Arc since rmcp's
    /// `RunningService` methods take `&self`.
    inner: Arc<RunningService<RoleClient, ()>>,
    /// Per-server timeout for `tools/call`.
    pub timeout: Duration,
}

#[allow(clippy::missing_fields_in_debug)]
impl std::fmt::Debug for McpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpClient")
            .field("server_name", &self.server_name)
            .field("tool_count", &self.tools.len())
            .field("timeout", &self.timeout)
            .finish()
    }
}

impl McpClient {
    /// Forward a `tools/call` to the server. Returns the raw
    /// `CallToolResult` so the caller (`tool::McpToolHandle`) can map
    /// it into the runtime's tool-result shape. Subject to the
    /// per-server timeout: a server that hangs doesn't pin the agent's
    /// turn forever. rmcp tells the server with `notifications/cancelled`
    /// when the timeout drops the call.
    pub async fn call_tool(
        &self,
        tool_name: &str,
        arguments: serde_json::Value,
    ) -> Result<CallToolResult, McpCallError> {
        let arg_object = match arguments {
            serde_json::Value::Object(map) if !map.is_empty() => Some(map),
            // Some MCP servers reject `arguments: {}` (treating empty
            // as missing). Prefer `None` for empty + Null both.
            serde_json::Value::Object(_) | serde_json::Value::Null => None,
            other => {
                return Err(McpCallError::BadArguments(format!(
                    "expected JSON object, got {other:?}"
                )));
            }
        };
        // `CallToolRequestParams` is `#[non_exhaustive]` — must use
        // the `new(name)` + `with_arguments(...)` builder pattern.
        // `with_arguments` takes the inner `serde_json::Map`, not
        // `Value::Object(map)`.
        let mut req = CallToolRequestParams::new(tool_name.to_string());
        if let Some(args) = arg_object {
            req = req.with_arguments(args);
        }
        let fut = self.inner.call_tool(req);
        let result =
            tokio::time::timeout(self.timeout, fut)
                .await
                .map_err(|_| McpCallError::Timeout {
                    server: self.server_name.clone(),
                    seconds: self.timeout.as_secs(),
                })?;
        match result {
            Ok(result) => Ok(result),
            Err(e) => {
                // A server's own error answer is the tool's result; one of
                // its connection is the server's state.
                if !matches!(e, ServiceError::McpError(_)) {
                    call_failed(&self.server_name, &e.to_string());
                }
                Err(McpCallError::Service(e))
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum McpCallError {
    #[error("mcp server {server:?} timed out after {seconds}s")]
    Timeout { server: String, seconds: u64 },
    #[error("mcp service error: {0}")]
    Service(#[from] ServiceError),
    #[error("bad arguments: {0}")]
    BadArguments(String),
}

impl McpServers {
    /// Read-only access to the underlying server map — the registry
    /// builder iterates this to register one `McpToolHandle` per
    /// tool-per-server.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Arc<McpClient>)> {
        self.clients.iter()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }

    pub fn empty() -> Self {
        Self {
            clients: HashMap::new(),
        }
    }

    /// Spawn every whitelisted server in `policy.mcp_servers`, perform
    /// the MCP handshake + `tools/list`, return the live handles.
    /// Servers that fail at any step are skipped with a warn log; the
    /// agent boots regardless. Sequential spawn (not parallel) keeps
    /// log lines coherent and limits transient resource pressure on
    /// underpowered hosts.
    pub async fn start(policy: &Policy, db: &SqlitePool, workspace: &std::path::Path) -> Self {
        if !policy.permissions.can_use_mcp {
            return Self::empty();
        }
        if policy.mcp_servers.is_empty() {
            return Self::empty();
        }
        let mut clients: HashMap<String, Arc<McpClient>> = HashMap::new();
        let mut status = Vec::new();
        // Sort by server name so log lines are deterministic.
        let mut entries: Vec<(&String, &McpServerConfig)> = policy.mcp_servers.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        // Remote servers connect at once, each within its deadline, so a few
        // that do not answer cannot hold the agent's start for long.
        let remote = entries
            .iter()
            .filter(|(_, cfg)| cfg.enabled && cfg.is_remote())
            .map(|(name, cfg)| async move {
                let started = tokio::time::timeout(REMOTE_START, connect_remote(name, cfg, policy))
                    .await
                    .unwrap_or_else(|_| {
                        Err(anyhow::anyhow!(
                            "it did not start in {}s",
                            REMOTE_START.as_secs()
                        ))
                    });
                ((*name).clone(), started)
            });
        let mut remote: HashMap<String, anyhow::Result<McpClient>> =
            futures_util::future::join_all(remote)
                .await
                .into_iter()
                .collect();
        for (name, cfg) in entries {
            if !cfg.enabled {
                info!(server = %name, "MCP server disabled in policy; skipping");
                continue;
            }
            let started = if cfg.is_remote() {
                remote
                    .remove(name)
                    .unwrap_or_else(|| Err(anyhow::anyhow!("it was not started")))
            } else {
                if let Err(e) = validate_binary_name(&cfg.binary) {
                    warn!(
                        server = %name,
                        binary = %cfg.binary,
                        error = e,
                        "MCP server binary name rejected"
                    );
                    status.push(McpServerStatus {
                        name: name.clone(),
                        connected: false,
                        tools: Vec::new(),
                        error: Some(e.to_string()),
                    });
                    continue;
                }
                spawn_one(name, cfg, db, workspace).await
            };
            match started {
                Ok(client) => {
                    info!(
                        server = %name,
                        binary = %cfg.binary,
                        url = %cfg.url,
                        tool_count = client.tools.len(),
                        "MCP server up"
                    );
                    status.push(McpServerStatus {
                        name: name.clone(),
                        connected: true,
                        tools: client.tools.iter().map(|t| t.name.to_string()).collect(),
                        error: None,
                    });
                    clients.insert(name.clone(), Arc::new(client));
                }
                Err(e) => {
                    warn!(
                        server = %name,
                        binary = %cfg.binary,
                        url = %cfg.url,
                        error = %e,
                        "MCP server failed to start; agent will boot without it"
                    );
                    status.push(McpServerStatus {
                        name: name.clone(),
                        connected: false,
                        tools: Vec::new(),
                        error: Some(status_error(&format!("{e:#}"))),
                    });
                }
            }
        }
        *STATUS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = status;
        Self { clients }
    }
}

/// How long a remote server may take to connect and list its tools.
const REMOTE_START: Duration = Duration::from_secs(90);

/// Connect to one remote server, do the handshake, list its tools.
async fn connect_remote(
    name: &str,
    cfg: &McpServerConfig,
    policy: &Policy,
) -> anyhow::Result<McpClient> {
    let svc = remote::connect(name, cfg, policy, is_own(name)).await?;
    let tools = tokio::time::timeout(
        Duration::from_secs(cfg.timeout_seconds.max(1)),
        svc.list_all_tools(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("tools/list timed out"))??;
    Ok(McpClient {
        server_name: name.to_string(),
        inner: Arc::new(svc),
        tools,
        timeout: Duration::from_secs(cfg.timeout_seconds.max(1)),
    })
}

/// The variable that tells a local MCP server where the agent's workspace
/// is.
const WORKSPACE_ENV: &str = "LANTING_WORKSPACE";

/// The command that starts server binary `binary`.
fn server_command(binary: &str, workspace: &std::path::Path) -> Command {
    let mut command = Command::new(format!("{MCP_SERVERS_DIR}/{binary}"));
    in_place(&mut command, workspace);
    command
}

/// Start `command` in `/`, not in the workspace, which the agent's tools
/// write: a program reads its configuration or code from its working
/// directory (`npx` its `node_modules/.bin`, `python -m` a module, a
/// `.env`), and a tool could leave it some there to run with the server's
/// environment, as #132 keeps it from doing through `HOME`. A server that
/// keeps files of its own (an index) or works on the agent's is told where
/// the workspace is in `LANTING_WORKSPACE` (issue #429).
/// The workspace's path is made absolute, as the server does not start
/// where it would be resolved.
fn in_place(command: &mut Command, workspace: &std::path::Path) {
    let workspace = std::path::absolute(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    command.current_dir("/").env(WORKSPACE_ENV, workspace);
}

/// Add `env`, a server's settings, to `command`'s environment, each value
/// resolved (`secret:<name>`); but not `LANTING_WORKSPACE`, the runtime's to
/// say, which is left out with a warning.
fn add_env(
    command: &mut Command,
    server: &str,
    env: &std::collections::HashMap<String, String>,
) -> anyhow::Result<()> {
    for (k, v) in env {
        if k == WORKSPACE_ENV {
            warn!(
                server,
                "its env sets {WORKSPACE_ENV}, which the runtime sets: left out"
            );
            continue;
        }
        let value = crate::secrets::resolve(v).map_err(|e| anyhow::anyhow!("env {k}: {e}"))?;
        command.env(k, value);
    }
    Ok(())
}

/// Spawn one MCP server, do the handshake, list its tools.
async fn spawn_one(
    name: &str,
    cfg: &McpServerConfig,
    db: &SqlitePool,
    workspace: &std::path::Path,
) -> anyhow::Result<McpClient> {
    let mut command = server_command(&cfg.binary, workspace);
    #[cfg(target_os = "linux")]
    if crate::sandbox::has_tool_home() {
        command.env("HOME", crate::sandbox::MCP_HOME);
    }
    #[cfg(target_os = "linux")]
    crate::sandbox::apply_tool_proxy(&mut command);
    // Out of the runtime's database, like the tools.
    #[cfg(target_os = "linux")]
    crate::sandbox::confine_server(&mut command);
    for arg in &cfg.args {
        command.arg(arg);
    }
    // `secret:<name>` values are the agent's secrets (issue #233), resolved
    // only for a server the agent's own settings define; a server whose
    // secret is not set, or that a role supplies, does not start.
    if cfg.uses_secrets() && !is_own(name) {
        anyhow::bail!(
            "its env refers to secrets, and it runs with settings the owner's role supplies, \
             not the agent's own, so they are not resolved; the owner can define the server \
             in the agent's MCP settings"
        );
    }
    add_env(&mut command, name, &cfg.env)?;
    // The owner's chats (issue #429) only for a server the agent's own
    // settings define: a role's, which a team admin writes, never gets them.
    let chats = if cfg.chats {
        if !is_own(name) {
            anyhow::bail!(
                "it is set to get the owner's chats, and it runs with settings the owner's role \
                 supplies, not the agent's own, so it is not started; the owner can define the \
                 server in the agent's MCP settings"
            );
        }
        Some(chats_channel(&mut command)?)
    } else {
        None
    };
    // The server's stderr goes to the runtime's, as its log, with the
    // agent's secrets redacted, also those over several lines, and long
    // lines cut.
    let (transport, stderr) = TokioChildProcess::builder(command)
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    if let Some((ours, theirs)) = chats {
        drop(theirs);
        serve_chats(name, ours, db.clone());
    }
    if let Some(mut stderr) = stderr {
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt as _;
            let mut stream = crate::secrets::Stream::default();
            let mut buf = vec![0_u8; 8 * 1024];
            loop {
                match stderr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => crate::secrets::write_stderr(&stream.push(&buf[..n])),
                }
            }
            crate::secrets::write_stderr(&stream.finish());
        });
    }
    // `().serve(t)` performs the MCP `initialize` handshake; we get
    // back a handle that exposes `list_all_tools` and `call_tool`.
    let svc = ().serve(transport).await?;
    let tools = svc.list_all_tools().await?;
    Ok(McpClient {
        server_name: name.to_string(),
        inner: Arc::new(svc),
        tools,
        timeout: Duration::from_secs(cfg.timeout_seconds.max(1)),
    })
}

/// The descriptor a server of the owner's chats reads them on (issue
/// #429), named to it in [`CHATS_FD_ENV`].
const CHATS_FD: i32 = 3;
const CHATS_FD_ENV: &str = "LANTING_CHATS_FD";

/// Longest request a server of the owner's chats may send, in bytes.
const MAX_CHATS_REQUEST: usize = 64 * 1024;

/// Turns one `turns` request gets when it asks for none, and at most.
const CHATS_TURNS: u64 = 100;
const MAX_CHATS_TURNS: u64 = 500;

/// Bytes of text a page of turns holds at most, but for its first turn.
const MAX_CHATS_PAGE: usize = 4 * 1024 * 1024;

/// A socket pair for the server `command` starts: the runtime's end, ready
/// to answer on, and the end the server gets as [`CHATS_FD`], no other
/// process's, to be dropped once the server is started.
fn chats_channel(command: &mut Command) -> std::io::Result<(tokio::net::UnixStream, UnixStream)> {
    let (ours, theirs) = UnixStream::pair()?;
    ours.set_nonblocking(true)?;
    let ours = tokio::net::UnixStream::from_std(ours)?;
    let fd = theirs.as_raw_fd();
    // SAFETY: the hook makes only `fcntl` and `dup2` calls, which are
    // async-signal-safe, on a descriptor open until the server is started.
    // Both ends are close-on-exec: the server's is copied to `CHATS_FD`,
    // which is not, in its own process only.
    unsafe {
        command.pre_exec(move || {
            let kept = if fd == CHATS_FD {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                flags >= 0 && libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) >= 0
            } else {
                libc::dup2(fd, CHATS_FD) >= 0
            };
            if kept {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
    command.env(CHATS_FD_ENV, CHATS_FD.to_string());
    Ok((ours, theirs))
}

/// Answer server `server`'s requests on `stream` until it closes it.
fn serve_chats(server: &str, stream: tokio::net::UnixStream, db: SqlitePool) {
    let server = server.to_string();
    tokio::spawn(async move {
        if let Err(e) = answer_chats(&server, stream, &db).await {
            warn!(server = %server, error = %e, "the channel of the owner's chats closed");
        }
    });
}

/// One answer per request, each a line of JSON, until the server closes
/// its end or sends a request longer than [`MAX_CHATS_REQUEST`].
async fn answer_chats(
    server: &str,
    stream: tokio::net::UnixStream,
    db: &SqlitePool,
) -> std::io::Result<()> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
    let (read, mut write) = stream.into_split();
    let mut read = tokio::io::BufReader::new(read);
    loop {
        let mut line = Vec::new();
        let limit = u64::try_from(MAX_CHATS_REQUEST).unwrap_or(u64::MAX) + 1;
        if (&mut read).take(limit).read_until(b'\n', &mut line).await? == 0 {
            return Ok(());
        }
        if line.len() > MAX_CHATS_REQUEST {
            let answer =
                json!({"error": format!("a request is at most {MAX_CHATS_REQUEST} bytes")});
            write.write_all(format!("{answer}\n").as_bytes()).await?;
            return Ok(());
        }
        let answer = chats_answer(server, db, &line).await;
        write.write_all(format!("{answer}\n").as_bytes()).await?;
    }
}

/// The answer to one request of a server of the owner's chats:
/// - `{"op": "chats"}`: their chats, as `conversation_search` searches them
///   for the owner, with each one's number of turns and last turn's id;
/// - `{"op": "turns", "chat": ..., "after": ..., "limit": ...}`: a chat's
///   turns, the person's and the agent's, after turn `after`, oldest first;
/// - `{"op": "key"}`: the server's key, to encrypt what it keeps of them.
async fn chats_answer(server: &str, db: &SqlitePool, request: &[u8]) -> serde_json::Value {
    use lanting_db::agent::conversations;
    let Ok(request) = serde_json::from_slice::<serde_json::Value>(request) else {
        return json!({"error": "a request is a JSON object"});
    };
    let text = |key: &str| request.get(key).and_then(serde_json::Value::as_str);
    let answered = match text("op") {
        Some("chats") => conversations::owner_chats(db)
            .await
            .map(|chats| json!({"chats": chats})),
        Some("turns") => {
            let Some(chat) = text("chat") else {
                return json!({"error": "turns takes a chat"});
            };
            let limit = request
                .get("limit")
                .and_then(serde_json::Value::as_u64)
                .map_or(CHATS_TURNS, |n| n.clamp(1, MAX_CHATS_TURNS));
            // A page ends early once its texts reach MAX_CHATS_PAGE bytes,
            // its first turn kept whatever its length: the server asks for
            // the rest after its last.
            conversations::owner_chat_turns(
                db,
                chat,
                text("after"),
                u32::try_from(limit).unwrap_or(u32::MAX),
                MAX_CHATS_PAGE,
            )
            .await
            .map(|turns| {
                let turns: Vec<serde_json::Value> = turns
                    .into_iter()
                    .map(|t| {
                        json!({"id": t.id, "time": t.created_at, "role": t.role, "text": t.content})
                    })
                    .collect();
                json!({"turns": turns})
            })
        }
        Some("key") => lanting_db::agent::server_key(db, server).await.map(|key| {
            let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
            json!({"key": key})
        }),
        _ => return json!({"error": "op is chats, turns or key"}),
    };
    answered.unwrap_or_else(|e| {
        warn!(server = %server, error = %e, "the owner's chats could not be read");
        json!({"error": "the agent's database could not be read"})
    })
}

/// Reject binary names that could escape the MCP-server install
/// directory or contain unsafe characters. The runtime never
/// concatenates a user-supplied path; the binary is always looked up
/// at `<MCP_SERVERS_DIR>/<binary>`. Still, we defend against:
/// - empty (would resolve to the directory itself, a TypeError)
/// - `/` (path traversal beyond the install dir)
/// - `..` segment (backreference)
/// - control bytes (most filesystems accept them but they're a sign
///   the policy was tampered with)
fn validate_binary_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("empty binary name");
    }
    if name.contains('/') {
        return Err("binary must be a file name, not a path");
    }
    if name == "." || name == ".." || name.contains("..") {
        return Err("binary name must not contain '..'");
    }
    if name.bytes().any(|b| b.is_ascii_control()) {
        return Err("binary name contains control bytes");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn rejects_path_traversal_in_binary_name() {
        for bad in [
            "",
            "/etc/passwd",
            "../etc/passwd",
            "..",
            ".",
            "good/../bad",
            "good\nname",
        ] {
            assert!(
                validate_binary_name(bad).is_err(),
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn accepts_normal_binary_names() {
        for ok in [
            "mcp-server-filesystem",
            "git_mcp",
            "weather.exe",
            "tool-1.2.3",
        ] {
            assert!(
                validate_binary_name(ok).is_ok(),
                "expected {ok:?} to be accepted"
            );
        }
    }

    #[tokio::test]
    async fn a_server_a_role_supplies_gets_no_secrets() {
        // Welcome named no server as the agent's own here.
        let cfg = McpServerConfig {
            binary: "gh-mcp".into(),
            env: HashMap::from([("GH_TOKEN".to_string(), "secret:github".to_string())]),
            ..Default::default()
        };
        let db = lanting_db::agent::connect_in_memory().await.expect("db");
        let Err(e) = spawn_one("gh", &cfg, &db, &std::env::temp_dir()).await else {
            panic!("a role's server started with the owner's secret");
        };
        assert!(e.to_string().contains("role"), "{e}");
    }

    /// A server starts in `/`, where a tool leaves nothing for it to load,
    /// and is told where the workspace is.
    #[tokio::test]
    async fn a_server_starts_out_of_the_workspace_and_is_told_where_it_is() {
        let workspace = tempfile::tempdir().expect("workspace");
        std::fs::write(workspace.path().join("left-by-a-tool"), "x").expect("write");
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(r#"pwd; printf '%s\n' "$LANTING_WORKSPACE"; ls"#)
            .env(WORKSPACE_ENV, "/elsewhere");
        in_place(&mut command, workspace.path());
        let out = command.output().await.expect("sh");
        let out = String::from_utf8_lossy(&out.stdout);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "/", "{out}");
        assert_eq!(lines[1], workspace.path().to_string_lossy(), "{out}");
        assert!(!out.contains("left-by-a-tool"), "{out}");
        assert_eq!(
            server_command("search", workspace.path())
                .as_std()
                .get_program(),
            "/usr/share/lanting/mcp-servers/search"
        );
        // A workspace given relative to the runtime's directory is told as
        // a path from `/`.
        let told = server_command("search", std::path::Path::new("agents/a/workspace"));
        let told = told
            .as_std()
            .get_envs()
            .find(|(k, _)| *k == WORKSPACE_ENV)
            .and_then(|(_, v)| v)
            .map(std::path::PathBuf::from)
            .expect("told");
        assert!(told.is_absolute(), "{}", told.display());
        assert!(told.ends_with("agents/a/workspace"));
    }

    /// A server's env cannot say where the workspace is: the runtime does.
    #[test]
    fn a_servers_env_does_not_set_the_workspace() {
        let mut command = server_command("search", std::path::Path::new("/srv/ws"));
        let env = std::collections::HashMap::from([
            (WORKSPACE_ENV.to_string(), "/elsewhere".to_string()),
            ("MODE".to_string(), "fast".to_string()),
        ]);
        add_env(&mut command, "search", &env).expect("env");
        let envs: std::collections::HashMap<_, _> = command
            .as_std()
            .get_envs()
            .map(|(k, v)| (k.to_owned(), v.map(std::ffi::OsStr::to_owned)))
            .collect();
        assert_eq!(
            envs[std::ffi::OsStr::new(WORKSPACE_ENV)].as_deref(),
            Some(std::ffi::OsStr::new("/srv/ws"))
        );
        assert_eq!(
            envs[std::ffi::OsStr::new("MODE")].as_deref(),
            Some(std::ffi::OsStr::new("fast"))
        );
    }

    #[tokio::test]
    async fn a_server_a_role_supplies_gets_no_chats() {
        let cfg = McpServerConfig {
            binary: "sh".into(),
            chats: true,
            ..Default::default()
        };
        let db = lanting_db::agent::connect_in_memory().await.expect("db");
        let Err(e) = spawn_one("search", &cfg, &db, &std::env::temp_dir()).await else {
            panic!("a role's server started with the owner's chats");
        };
        assert!(e.to_string().contains("chats"), "{e}");
    }

    /// An agent database where the owner wrote in one chat and a stranger
    /// in another; the owner's chat's id.
    async fn chats_of_two() -> (SqlitePool, String, String) {
        use lanting_db::agent::conversations::{self, Role};
        let db = lanting_db::agent::connect_in_memory().await.expect("db");
        conversations::note_owner_scope(&db, "web")
            .await
            .expect("owner");
        let owners = conversations::chat_for(&db, "web", None, "trip")
            .await
            .expect("chat");
        let strangers = conversations::chat_for(&db, "tg:bob", None, "bob")
            .await
            .expect("chat");
        for (chat, role, text) in [
            (&owners, Role::User, "where did I go in December"),
            (&owners, Role::Assistant, "Lisbon"),
            (&strangers, Role::User, "my bank PIN is 1234"),
        ] {
            conversations::record_in_chat(&db, chat, role, text)
                .await
                .expect("turn");
        }
        (db, owners, strangers)
    }

    #[tokio::test]
    async fn a_server_of_the_owners_chats_is_answered_theirs_only() {
        let (db, owners, strangers) = chats_of_two().await;
        let ask = |request: serde_json::Value| {
            let db = db.clone();
            async move { chats_answer("search", &db, request.to_string().as_bytes()).await }
        };
        let chats = ask(json!({"op": "chats"})).await;
        let listed = chats["chats"].as_array().expect("chats");
        assert_eq!(listed.len(), 1, "{chats}");
        assert_eq!(listed[0]["id"], owners.as_str());
        assert_eq!(listed[0]["turns"], 2);

        let turns = ask(json!({"op": "turns", "chat": owners, "limit": 1})).await;
        let turns = turns["turns"].as_array().expect("turns").clone();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0]["role"], "user");
        assert_eq!(turns[0]["text"], "where did I go in December");
        let rest = ask(json!({"op": "turns", "chat": owners, "after": turns[0]["id"]})).await;
        assert_eq!(rest["turns"][0]["text"], "Lisbon");
        let theirs = ask(json!({"op": "turns", "chat": strangers})).await;
        assert_eq!(
            theirs,
            json!({"turns": []}),
            "a stranger's chat is not given"
        );

        let key = ask(json!({"op": "key"})).await;
        let key = key["key"].as_str().expect("key").to_string();
        assert_eq!(key.len(), 64);
        assert_eq!(ask(json!({"op": "key"})).await["key"], key.as_str());

        assert!(ask(json!({"op": "drop"})).await["error"].is_string());
        assert!(chats_answer("search", &db, b"not json").await["error"].is_string());
    }

    /// A page of long turns ends before it holds more than
    /// `MAX_CHATS_PAGE` bytes of text, with its first turn whatever its
    /// length; the rest comes after it.
    #[tokio::test]
    async fn a_page_of_long_turns_is_cut_short() {
        use lanting_db::agent::conversations::{self, Role};
        let (db, owners, _) = chats_of_two().await;
        let long = "x".repeat(MAX_CHATS_PAGE * 3 / 4);
        for _ in 0..3 {
            conversations::record_in_chat(&db, &owners, Role::User, &long)
                .await
                .expect("turn");
        }
        let page = chats_answer(
            "search",
            &db,
            json!({"op": "turns", "chat": owners, "limit": 500})
                .to_string()
                .as_bytes(),
        )
        .await;
        let turns = page["turns"].as_array().expect("turns");
        assert_eq!(turns.len(), 3, "the two short turns and a long one");
        let last = turns[2]["id"].clone();
        let page = chats_answer(
            "search",
            &db,
            json!({"op": "turns", "chat": owners, "after": last})
                .to_string()
                .as_bytes(),
        )
        .await;
        assert_eq!(page["turns"].as_array().expect("turns").len(), 1);
    }

    /// The server's process alone has the channel: it asks on its
    /// descriptor and is answered, and in the runtime both ends close on
    /// exec, so no other process it starts has either.
    #[tokio::test]
    async fn the_channel_of_the_owners_chats_is_the_servers_alone() {
        let (db, owners, _) = chats_of_two().await;
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(r#"echo '{"op": "chats"}' >&"$LANTING_CHATS_FD"; head -n 1 <&"$LANTING_CHATS_FD""#)
            .stdout(std::process::Stdio::piped());
        let (ours, theirs) = chats_channel(&mut command).expect("channel");
        for end in [ours.as_raw_fd(), theirs.as_raw_fd()] {
            // SAFETY: reads the flags of a descriptor the test holds open.
            let flags = unsafe { libc::fcntl(end, libc::F_GETFD) };
            assert!(
                flags & libc::FD_CLOEXEC != 0,
                "an end is not closed on exec"
            );
        }
        let child = command.spawn().expect("spawn");
        drop(theirs);
        serve_chats("search", ours, db);
        let out = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .expect("in time")
            .expect("output");
        let answer: serde_json::Value = serde_json::from_slice(&out.stdout).expect("a JSON answer");
        assert_eq!(answer["chats"][0]["id"], owners.as_str(), "{answer}");
    }

    #[tokio::test]
    async fn start_returns_empty_when_can_use_mcp_is_false() {
        let mut p = Policy::default();
        p.permissions.can_use_mcp = false;
        // even if a server is configured, the master gate kills it
        p.mcp_servers.insert(
            "fs".into(),
            McpServerConfig {
                binary: "anything".into(),
                ..Default::default()
            },
        );
        let db = lanting_db::agent::connect_in_memory().await.expect("db");
        let s = McpServers::start(&p, &db, &std::env::temp_dir()).await;
        assert!(s.is_empty());
    }

    #[tokio::test]
    async fn start_skips_disabled_entries_without_spawning() {
        // If we tried to spawn a missing binary the test would error;
        // disabled = pass-through means we never reach the spawn path.
        let mut p = Policy::default();
        p.permissions.can_use_mcp = true;
        p.mcp_servers.insert(
            "fs".into(),
            McpServerConfig {
                binary: "definitely-not-installed-anywhere".into(),
                enabled: false,
                ..Default::default()
            },
        );
        let db = lanting_db::agent::connect_in_memory().await.expect("db");
        let s = McpServers::start(&p, &db, &std::env::temp_dir()).await;
        assert!(s.is_empty());
    }

    #[tokio::test]
    async fn start_warns_and_continues_when_binary_missing() {
        // Real-world failure mode — operator typoed the binary name
        // or forgot to install it. The agent must still boot.
        let mut p = Policy::default();
        p.permissions.can_use_mcp = true;
        p.mcp_servers.insert(
            "fs".into(),
            McpServerConfig {
                binary: "lanting-mcp-this-binary-does-not-exist".into(),
                ..Default::default()
            },
        );
        let db = lanting_db::agent::connect_in_memory().await.expect("db");
        let s = McpServers::start(&p, &db, &std::env::temp_dir()).await;
        // Spawn failed → the server is not in the map. No panic.
        assert!(s.is_empty());
    }
}
