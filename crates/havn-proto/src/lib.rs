//! Wire protocol for the gateway↔agent runtime socket.
//!
//! Frames are JSON, newline-terminated, over a Unix socket (single-host)
//! or a mutually-authenticated TCP stream (multi-node). Both directions
//! use the same encoding; only the message type set differs.
//!
//! See spec §8.2 (LLM proxy) and §9.1 (core loop).

pub mod channel;
pub mod codec;

use std::collections::BTreeMap;

use havn_core::{InboundMessage, OutboundMessage, Policy};
use serde::{Deserialize, Serialize};

pub use codec::{FrameError, read_frame, write_frame};

/// Current wire-protocol version. Mismatch on `Hello` is a hard error.
/// 0.2.0: `CronTick`/`CronResult` carry `run_id`.
/// 0.3.0: models are `provider:model`; an empty `LlmRequest.model` asks
/// for the gateway's default model.
/// 0.4.0: `StopTurn`, `TimezoneUpdate`, `ApprovalRequest` and
/// `ApprovalDecision`, which an older peer cannot parse and would exit on;
/// the version check refuses the mix instead.
/// 0.6.0: `ChatCommand`.
/// 0.7.0: `ChatTitled`.
/// 0.8.0: `HeartbeatTick` names where its result goes.
/// 0.10.0: `Welcome.secrets` and `Secrets` (issue #233).
/// 0.11.0: the gateway tool `transcribe`, which a runtime must review in
/// other people's conversations, and attachments' `scan` and `unread`
/// (issue #230).
/// 0.12.0: `McpStatus` and `Secrets.mcp_tokens` (issue #234).
/// 0.13.0: the gateway tool `watch_video`, which a runtime must review in
/// other people's conversations (issue #355).
/// 0.14.0: `ChangedFiles`, `RestoreFiles` and `Restores` (issue #441), and
/// `Welcome.shared_skills` (issue #447), and `GatewayToolSpec.timeout_secs`
/// and the gateway tool `generate_image` (issue #443).
pub const PROTOCOL_VERSION: &str = "0.14.0";

/// How often a runtime sends [`AgentToGateway::LivenessPing`] once it is
/// up. The gateway restarts an agent that stays connected but silent for
/// several intervals.
pub const LIVENESS_PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);

/// Frames sent from the agent runtime to the gateway.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentToGateway {
    /// Sent immediately after socket connection. Identifies the agent and
    /// asserts a protocol version. Gateway closes the socket on mismatch.
    Hello { agent_id: String, version: String },
    /// Outbound message to be routed via the appropriate channel adapter.
    OutboundMessage(OutboundMessage),
    /// The answer to a [`GatewayToAgent::ChatCommand`]: routed as an
    /// [`AgentToGateway::OutboundMessage`] is, but a web chat shows it as
    /// a notice, not as a reply.
    CommandReply(OutboundMessage),
    /// A model titled a new chat (issue #179): a web chat shows the title
    /// in its list.
    ChatTitled(ChatTitled),
    /// Request an LLM completion via the gateway proxy.
    LlmRequest(LlmRequest),
    /// Cron job finished — gateway records a `CronRun` row, writes the output
    /// to disk, and optionally broadcasts via `deliver` (spec §8.5).
    CronResult(CronResult),
    /// Sent every [`LIVENESS_PING_INTERVAL`] from its own task. The
    /// gateway restarts an agent whose pings stop while it stays connected.
    LivenessPing,
    /// Reply to a [`GatewayToAgent::MemoryForgetRequest`]. Carries the
    /// matching `request_id` so the gateway can resolve the pending
    /// future. Spec Phase-2 §13: lets the dashboard's read-only memory
    /// page get a delete button without violating the "agent is the
    /// only writer to agent.db" invariant (spec §5.2).
    MemoryForgetResponse(MemoryForgetResponse),
    /// Reply to a [`GatewayToAgent::SkillPinRequest`]. Same correlation
    /// shape as `MemoryForgetResponse`.
    SkillPinResponse(SkillPinResponse),
    /// Reply to a [`GatewayToAgent::DataRequest`].
    DataResponse(DataResponse),
    /// Caller-side initiation of a cross-agent query (spec §4.4 v0.7).
    /// The gateway routes this to `target_agent_id`, which must be owned
    /// by the same user. Replies arrive as
    /// [`GatewayToAgent::AgentQueryResult`] with the matching
    /// `request_id`.
    AgentQuery(AgentQuery),
    /// Callee-side reply to a [`GatewayToAgent::IncomingQuery`]. The
    /// gateway pairs this with the in-flight query by `request_id` and
    /// forwards a [`GatewayToAgent::AgentQueryResult`] back to the
    /// caller.
    AgentQueryResponse(AgentQueryResponse),
    /// Call one of the tools the gateway listed in
    /// [`GatewayToAgent::Welcome`]'s `gateway_tools`. The gateway runs it
    /// and answers with [`GatewayToAgent::GatewayToolResult`] carrying the
    /// same `request_id`.
    GatewayToolCall(GatewayToolCall),
    /// A tool call that a hook's `ask` rule matched waits for the user;
    /// the gateway asks them in the conversation.
    ApprovalRequest(ApprovalRequest),
    /// An approval request ended without a decision (timed out, or its
    /// turn was stopped); the gateway stops showing it.
    ApprovalClosed { request_id: String },
    /// What a reply's turn saved to or forgot from the agent's memory,
    /// sent after the reply, for the dashboard to show under it.
    MemoryChanged(MemoryChanged),
    /// The tool call a turn answering someone is about to make, for the
    /// dashboard to show while the reply is being written (issue #162).
    Step(Step),
    /// The runtime no longer waits for this LLM call (its turn was
    /// stopped): the gateway stops passing its text on. With `keep`, sent
    /// only to a gateway whose [`GatewayToAgent::Welcome`] says it
    /// `cuts_calls` (issue #305), the gateway instead ends the call and
    /// answers it with what it had written, which the runtime waits for.
    LlmCancel {
        request_id: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep: bool,
    },
    /// How the agent's MCP servers started, sent once they have, and
    /// again when one fails after (issue #234), for its settings page.
    McpStatus(McpStatus),
}

/// See [`AgentToGateway::Step`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Step {
    /// The conversation the turn answers.
    pub channel_id: String,
    /// Its chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    pub tool: String,
    /// What it works on: the command, query, URL or path, one line.
    #[serde(default)]
    pub detail: String,
}

/// Characters of a [`Step`]'s detail shown.
pub const MAX_STEP_DETAIL_CHARS: usize = 160;

/// See [`AgentToGateway::MemoryChanged`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryChanged {
    /// The conversation the turn answered.
    pub channel_id: String,
    /// Its chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// The reply's stored turn, which the changes are shown under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    pub changes: Vec<MemoryChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryChange {
    pub action: MemoryAction,
    pub key: String,
    /// What was saved, or what the forgotten entry said, cut to
    /// [`MAX_MEMORY_CHANGE_CHARS`].
    pub value: String,
    /// `value` is cut: the entry says more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub value_cut: bool,
    pub kind: String,
    /// The turn's net change to `key`, by row: the entry it replaced or
    /// forgot, and the one it left active. What undoing it puts back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Who the saved entry is put in front of, `private` or `public`
    /// (issue #309); absent for one forgotten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    /// The agent suggests making the saved entry public, which only the
    /// owner does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suggested_public: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAction {
    Saved,
    Forgot,
}

/// Changes one [`MemoryChanged`] carries at most.
pub const MAX_MEMORY_CHANGES: usize = 20;
/// Characters of a changed entry's value shown.
pub const MAX_MEMORY_CHANGE_CHARS: usize = 500;

/// See [`GatewayToAgent::TimezoneUpdate`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimezoneUpdate {
    /// IANA name, such as `Asia/Shanghai`.
    pub timezone: String,
}

/// The agent's secrets and its shell environment (issue #233), in
/// [`GatewayToAgent::Welcome`] and, whenever its owner changes them,
/// [`GatewayToAgent::Secrets`]. Its `Debug` shows names only.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Secrets {
    /// Name to value, for `secret:<name>` references and redaction.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
    /// Variables shell commands get: a value, or `secret:<name>`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub shell_env: BTreeMap<String, String>,
    /// By MCP server name, the OAuth access token the owner connected it
    /// with (issue #234), for the agent's own servers only.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_tokens: BTreeMap<String, McpToken>,
    /// With the agent's secrets protected (issue #233, phase 2), `values`
    /// are placeholders, and this is the egress proxy's CA certificate
    /// (PEM), which the tools trust: the proxy opens their HTTPS to the
    /// hosts a secret is bound to, to put its value in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress_ca: Option<String>,
}

/// An OAuth access token of a remote MCP server, and the server URL it was
/// issued for: it is sent there only.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpToken {
    pub url: String,
    pub access_token: String,
}

impl std::fmt::Debug for McpToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpToken")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secrets")
            .field("values", &self.values.keys().collect::<Vec<_>>())
            .field("shell_env", &self.shell_env.keys().collect::<Vec<_>>())
            .field("mcp_tokens", &self.mcp_tokens.keys().collect::<Vec<_>>())
            .field("egress_ca", &self.egress_ca.is_some())
            .finish()
    }
}

/// See [`AgentToGateway::McpStatus`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpStatus {
    pub servers: Vec<McpServerStatus>,
}

/// How one of the agent's MCP servers started.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpServerStatus {
    pub name: String,
    /// It is up and its tools are the agent's.
    pub connected: bool,
    /// The names of its tools.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Why it is not up, or what failed since, with the agent's secrets
    /// redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Characters of an [`McpServerStatus`] error kept.
pub const MAX_MCP_ERROR_CHARS: usize = 500;

/// See [`GatewayToAgent::StopTurn`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StopTurn {
    /// The conversation, as in [`InboundMessage::channel_id`].
    pub channel_id: String,
    /// Its chat, as in [`InboundMessage::conversation`]; the active one
    /// when absent.
    #[serde(default)]
    pub conversation: Option<String>,
}

/// See [`AgentToGateway::ChatTitled`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatTitled {
    /// The conversation, as in [`InboundMessage::channel_id`].
    pub channel_id: String,
    /// The chat.
    pub conversation: String,
    pub title: String,
}

/// See [`GatewayToAgent::ChatCommand`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatCommand {
    /// The conversation, as in [`InboundMessage::channel_id`].
    pub channel_id: String,
    /// Its chat, as in [`InboundMessage::conversation`]; the active one
    /// when absent.
    #[serde(default)]
    pub conversation: Option<String>,
    pub command: ChatCommandKind,
}

/// What a [`ChatCommand`] asks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatCommandKind {
    /// Take back the chat's last message and its reply: the next message
    /// follows what that one followed.
    Undo,
    /// The model of the chat: `model` from its next turn on, or the
    /// agent's again when `None`. The gateway checked the agent may use it.
    Model { model: Option<String> },
    /// The agent's own model from now on, for every chat that has none of
    /// its own; empty for the gateway's default. The gateway saved it.
    AgentModel { model: String },
    /// How much the chat's model thinks (issue #190): `choice` from its
    /// next turn on (`default` for the model's own), or, without one,
    /// what it is now.
    Think { choice: Option<String> },
    /// Fold all but the last few turns of the chat into its summary now
    /// (issue #214).
    Compact,
    /// Report on the chat: its model, title, turns, replies waiting.
    Status {
        /// The agent's name, which the runtime does not know.
        agent: String,
    },
}

/// See [`GatewayToAgent::NewChat`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NewChat {
    /// The conversation, as in [`InboundMessage::channel_id`].
    pub channel_id: String,
}

/// See [`AgentToGateway::ApprovalRequest`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub request_id: String,
    /// The conversation to ask in.
    pub channel_id: String,
    pub tool: String,
    /// The call's whole input as JSON, which is what an approval covers.
    pub input: String,
    /// Which rule asked.
    pub reason: String,
    /// For a call in a conversation that is not the owner's (issue #255):
    /// `call` for one asked about before it runs, `result` for what one
    /// gave, which the owner sees before the model does. Empty for a call
    /// a rule asks about.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
}

/// See [`GatewayToAgent::ApprovalDecision`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalDecision {
    pub channel_id: String,
    /// The request answered.
    pub request_id: String,
    pub approve: bool,
    /// Approve the same tool and input for the rest of the conversation;
    /// for a `call` or `result`, always in that conversation.
    #[serde(default)]
    pub remember: bool,
    /// What the owner adds to an approval of a `call` or `result` (issues
    /// #249 and #255), such as what not to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Frames sent from the gateway to the agent runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
#[allow(clippy::large_enum_variant)]
pub enum GatewayToAgent {
    /// Hello accepted. Sent in response to a successful `Hello`.
    ///
    /// `policy` carries the runtime-enforcement policy (spec §6) the gateway
    /// resolved for this agent (per-agent override, then team role, then
    /// system default). The runtime builds its tool registry from this snapshot
    /// instead of `Policy::default()` — that's what turns "policy is data" from
    /// a slogan into actual enforcement.
    ///
    /// Defaulted on deserialize so an older gateway that doesn't yet send
    /// the field still parses (the runtime falls back to `Policy::default()`
    /// with a warning in that case).
    Welcome {
        session_token: String,
        #[serde(default)]
        policy: Policy,
        /// Human-readable agent name (e.g. "dev assistant"). Shipped
        /// so the runtime can inject it into the platform-context
        /// preamble without a DB round-trip. Defaulted on deserialize
        /// so an older gateway that doesn't yet send it still parses
        /// (the runtime falls back to the agent_id string).
        #[serde(default)]
        agent_name: Option<String>,
        /// Model the runtime should use for this session's LLM calls:
        /// the agent's `config.model` as `provider:model`, or `None`
        /// when the agent's config doesn't pin one. The runtime then
        /// sends an empty `LlmRequest.model`, which the gateway resolves
        /// to its current default model at each call.
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        max_tokens: Option<u32>,
        /// Operator-declared extra bind-mounts (spec §4.1 v0.7) the
        /// runtime should add to its Landlock allowlist. Populated from
        /// the gateway's `[[extra_mounts]]` config; the spawner has
        /// already done the actual `mount --bind` before the runtime
        /// runs, so this field is purely for LSM accounting. Empty
        /// when no packs are wired up — the runtime treats absent and
        /// empty identically. Defaulted on deserialize so older
        /// gateways still interop.
        #[serde(default)]
        extra_mounts: Vec<ExtraMountWire>,
        /// Operator-declared in-namespace tmpfs mounts (spec §16.2).
        /// Same purpose as `extra_mounts` from the runtime's view: the
        /// actual `mount tmpfs` already happened in havn-init; this
        /// field is for the runtime's Landlock rw-allowlist. Defaulted
        /// for older-gateway interop.
        #[serde(default)]
        tmpfs_mounts: Vec<TmpfsMountWire>,
        /// Operator-declared seccomp allowances (spec §16.2). The
        /// runtime validates names against `libc::SYS_*` at startup
        /// and removes matching entries from the syscall blocklist.
        /// Defaulted for older-gateway interop.
        #[serde(default)]
        seccomp_allow_extra: Vec<String>,
        /// Tools the gateway runs on the agent's behalf, such as
        /// `web_search`: they need keys or network access the sandbox does
        /// not have. The runtime offers each one to the model and forwards
        /// calls as [`AgentToGateway::GatewayToolCall`].
        #[serde(default)]
        gateway_tools: Vec<GatewayToolSpec>,
        /// IANA time zone of the agent's owner, in which the agent tells
        /// the time. Absent from older gateways: the runtime uses UTC.
        #[serde(default)]
        timezone: Option<String>,
        /// The egress proxy the agent's tools use (`http://host:port`),
        /// when its network goes through it.
        #[serde(default)]
        egress_proxy: Option<String>,
        /// The models the agent may use (issue #222), in the gateway's
        /// order: what a subagent may be given. Absent from older
        /// gateways: subagents use the turn's model.
        #[serde(default)]
        models: Vec<ModelChoice>,
        /// The language of what Havn writes for the agent (issue #250).
        /// Absent from older gateways: English.
        #[serde(default)]
        language: havn_core::Language,
        /// The gateway ends a call an [`AgentToGateway::LlmCancel`] asks
        /// to `keep`, and answers it with what it had written (issue
        /// #305). Absent from older gateways: a stopped turn drops its
        /// call.
        #[serde(default)]
        cuts_calls: bool,
        /// The agent's secrets and shell environment (issue #233).
        #[serde(default)]
        secrets: Secrets,
        /// The MCP servers whose `secret:<name>` references the runtime
        /// resolves: those the agent's own settings define as they run.
        /// One a role supplies does not get the owner's secrets.
        #[serde(default)]
        own_mcp_servers: Vec<String>,
        /// The directory with the skills for every agent, and the rules on
        /// skills (issue #447), which it has read-only; from a gateway
        /// before them, none.
        #[serde(default)]
        shared_skills: Option<String>,
    },
    /// The owner changed the agent's secrets or shell environment: the
    /// whole new set, for shell commands from now on and for MCP servers
    /// from the runtime's next start.
    Secrets(Secrets),
    /// Inbound message from a channel adapter.
    InboundMessage(InboundMessage),
    /// The owner's time zone changed.
    TimezoneUpdate(TimezoneUpdate),
    /// Stop the turn running in a conversation (the user pressed stop or
    /// sent `/stop`). Messages queued behind it still run.
    StopTurn(StopTurn),
    /// The next message of a conversation starts a new chat (`/new` in a
    /// channel); the runtime confirms it there. Sent in order with the
    /// conversation's messages.
    NewChat(NewChat),
    /// A chat command (`/undo`, `/model`, `/status`, ...) the gateway
    /// recognised; the runtime answers it in the conversation, at once,
    /// and it does not become a turn.
    ChatCommand(ChatCommand),
    /// LLM call has completed (success or error). Phase 1 is non-streaming;
    /// streaming chunks land in a follow-up vertical (separate frame variant).
    LlmResponse(LlmResponse),
    /// Heartbeat-tick injection — fired per agent's HEARTBEAT.md schedule (§9.6).
    /// Runs in the live session context.
    HeartbeatTick(HeartbeatTick),
    /// Cron-job tick — runs in a fresh context (`skip_memory: true`,
    /// `cron_system_prompt`, no history). Spec §8.5.
    CronTick(CronTick),
    /// A webhook was called (issue #236): what it brought is acted on in a
    /// fresh context, as for someone other than the owner, and kept in the
    /// webhook's own chat.
    WebhookCall(WebhookCall),
    /// Dashboard-initiated memory delete. The runtime calls
    /// `memory::forget(key)` on its agent.db, replies with a
    /// [`AgentToGateway::MemoryForgetResponse`] carrying the same
    /// `request_id`. The gateway awaits the response so the HTTP
    /// caller gets a synchronous outcome.
    ///
    /// Why a frame instead of having the gateway write directly?
    /// Spec §5.2: agent.db has a single writer (the agent runtime).
    /// Gateway-side writes would race with the runtime's typed-memory
    /// invariants (supersedes chain, key-suffixing). Routing through
    /// the runtime preserves the invariant and lets the runtime echo
    /// the same audit trail (`@forgotten:<ts>` suffix).
    MemoryForgetRequest(MemoryForgetRequest),
    /// Dashboard-initiated skill pin / unpin. Same rationale as
    /// `MemoryForgetRequest` — pins live in `skills_index` which the
    /// runtime owns.
    SkillPinRequest(SkillPinRequest),
    /// Dashboard read of the agent's own database. The runtime runs the
    /// query and returns the rows, so the gateway never opens agent.db,
    /// which the agent can write.
    DataRequest(DataRequest),
    /// Graceful shutdown request — agent should close cleanly within 5s,
    /// after which the spawner sends SIGKILL.
    Shutdown,
    /// The gateway is stopping: take no new work, finish what is in
    /// flight, then exit. The gateway keeps answering `LlmRequest` and
    /// query frames until then, and stops the agent if it takes too long.
    /// A runtime that predates this frame cannot parse it and exits at
    /// once, as on `Shutdown`, so it needs no protocol bump.
    Drain,
    /// Inbound cross-agent query addressed to this agent (spec §4.4
    /// v0.7). Caller is identified by `caller_agent_id`. Token costs of
    /// any LLM calls during processing must be billed against
    /// `billing_user_id` (the caller's owner) — propagate it into every
    /// [`LlmRequest::billing_user_id`]. Reply with
    /// [`AgentToGateway::AgentQueryResponse`] carrying the same
    /// `request_id`.
    IncomingQuery(IncomingQuery),
    /// Reply for an [`AgentToGateway::AgentQuery`] this agent issued.
    /// Routed back from the target agent (or synthesised by the gateway
    /// on rejection / timeout / not-running).
    AgentQueryResult(AgentQueryResult),
    /// Reply to an [`AgentToGateway::GatewayToolCall`].
    GatewayToolResult(GatewayToolResult),
    /// The user's answer to an [`AgentToGateway::ApprovalRequest`].
    ApprovalDecision(ApprovalDecision),
}

/// A model an agent may use, as the gateway lists it (issue #222).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoice {
    /// `provider:model`.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The thinking choices it takes (`off`, `on`, levels or budgets), as
    /// a chat's `/think` takes them; empty when it is not asked to think.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thinking: Vec<String>,
}

/// A tool the gateway runs, described the way the model sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    /// Seconds its answer may take, where that is longer than other tools'
    /// (issue #443).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayToolCall {
    pub request_id: String,
    pub name: String,
    pub input: serde_json::Value,
    /// The conversation the call came from (an [`InboundMessage`]'s
    /// `channel_id`), for tools whose results go back to it later, such
    /// as `schedule`. `None` outside a user's conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// Its chat ([`InboundMessage::conversation`]), which a scheduled
    /// task's results go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// Who wrote the message the turn answers ([`InboundMessage::sender_id`],
    /// or what started it, such as a webhook), when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    /// The turn answers the agent's owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_owner: bool,
    /// The turn answers a message in a group.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_group: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GatewayToolResult {
    pub request_id: String,
    pub outcome: GatewayToolOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum GatewayToolOutcome {
    /// Text handed to the model as the tool result.
    Ok { content: String },
    /// Shown to the model as an error result.
    Error { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryForgetRequest {
    pub request_id: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryForgetResponse {
    pub request_id: String,
    pub outcome: AdminOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillPinRequest {
    pub request_id: String,
    pub name: String,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillPinResponse {
    pub request_id: String,
    pub outcome: AdminOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataRequest {
    pub request_id: String,
    pub query: DataQuery,
}

/// Rows the dashboard reads from an agent's database, and the chats it
/// changes there. Results come back as JSON in [`AdminOutcome::Ok`]'s
/// `details`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DataQuery {
    /// Active memory entries, optionally of one kind (`identity`,
    /// `preference`, `project`, `event`, ...).
    Memory {
        memory_kind: Option<String>,
        limit: u32,
    },
    /// `{"active": [...], "archived": [...]}` skill rows.
    Skills { limit: u32 },
    /// `{"conversation": id | null, "turns": [...]}`: the newest turns of
    /// chat `conversation` of `channel_id`, or of its active chat.
    Conversation {
        channel_id: String,
        #[serde(default)]
        conversation: Option<String>,
        limit: u32,
    },
    /// The chats of `channel_id`, most recently used first.
    Chats { channel_id: String, limit: u32 },
    /// What reply `turn` of chat `conversation` of `channel_id` did on the
    /// way (issue #178): `{"trace": json | null}`.
    TurnTrace {
        channel_id: String,
        conversation: String,
        turn: String,
    },
    /// Set chat `conversation` of `channel_id`'s own model and thinking
    /// choice (issue #190), making the chat when it has no message yet:
    /// for each, absent keeps it, `null` goes back to the default.
    /// `{"found": true}`.
    ChatSettings {
        channel_id: String,
        conversation: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        model: Option<Option<String>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        thinking: Option<Option<String>>,
    },
    /// Search the chats of `channel_id` (issue #175): `{"chats": [...],
    /// "turns": [...]}`, the chats whose title has every word of `query`
    /// and the user and assistant turns that do, each with an excerpt.
    SearchChats {
        channel_id: String,
        query: String,
        limit: u32,
    },
    /// What the turns of chat `conversation` of `channel_id`, from `turn` on
    /// its branch to the newest, changed in the workspace (issue #441):
    /// `{"files": [...], "more": n, "partial": bool}`, each with its `path`,
    /// what they `did` to it, what it is `now`, whether it is `restorable`,
    /// `why` it is not to be put back unless chosen, and what it alone holds
    /// (`holds`, `holds_foreign`); `more` are not listed, and `partial` says
    /// that what some of the turns changed is not known.
    ChangedFiles {
        channel_id: String,
        conversation: String,
        turn: String,
    },
    /// Put files back, all of those chosen or none: `{"id": string | null,
    /// "restored": [...], "skipped": [...], "aside": [...]}`, `id` to undo it
    /// by; when none was, `skipped` are those that could not be. What is
    /// `aside` could not be given its own name again.
    RestoreFiles {
        channel_id: String,
        conversation: String,
        what: RestoreWhat,
    },
    /// What was put back for chat `conversation` of `channel_id` and not
    /// undone: `{"restores": [{"id", "at", "files"}]}`.
    Restores {
        channel_id: String,
        conversation: String,
    },
    /// Rename chat `conversation` of `channel_id`: `{"found": bool}`.
    RenameChat {
        channel_id: String,
        conversation: String,
        title: String,
    },
    /// Continue chat `conversation` of `channel_id` from the branch of
    /// `turn`, at its newest turn: `{"found": bool}`.
    SwitchBranch {
        channel_id: String,
        conversation: String,
        turn: String,
    },
    /// Move chat `conversation` from scope `from` to scope `to` (issue
    /// #184: a channel chat continued on the web), unless a reply runs or
    /// waits in it: `{"moved": bool, "busy": bool, "was_active": bool,
    /// "title": string}`; `was_active` when it was `from`'s active chat,
    /// which `from` then has none of. Handled in order with inbound
    /// messages.
    MoveChat {
        from: String,
        conversation: String,
        to: String,
    },
    /// Delete chat `conversation` of `channel_id` and its history, stopping
    /// its turn and dropping its queue, with the inbox files no other chat
    /// names (issue #322): `{"found": bool, "removed": <files removed>}`.
    DeleteChat {
        channel_id: String,
        conversation: String,
    },
    /// Save `value` under `key` as something the user said (added or
    /// edited in the dashboard): the saved entry. An entry with another
    /// value or kind is kept as the one this supersedes.
    Remember {
        key: String,
        value: String,
        memory_kind: String,
        #[serde(default)]
        expiry: MemoryExpiry,
    },
    /// Undo a change to `key` shown in a chat: take entry `after` out and
    /// bring entry `before` back (row ids from its [`MemoryChange`]):
    /// `{"undone": bool}`, false when the key changed since.
    UndoMemory {
        key: String,
        #[serde(default)]
        before: Option<String>,
        #[serde(default)]
        after: Option<String>,
    },
    /// Make the active entry under `key` `private` or `public` (issue
    /// #309), only while it is entry `entry` when given (a row id from
    /// its [`MemoryChange`]): `{"entry": entry | null, "was": string}`,
    /// `null` when the key has no such entry.
    SetMemoryVisibility {
        key: String,
        #[serde(default)]
        entry: Option<String>,
        visibility: String,
    },
    /// What the owner always allows in conversations not theirs (issue
    /// #255): `{"allowed": [{"scope", "tool", "input", "rule",
    /// "allowed_at"}]}`.
    Access,
    /// Change the `rule` of what is always allowed for `tool` with `input`
    /// in conversation `scope`; `None` takes it back: `{"found": bool}`.
    SetAccess {
        scope: String,
        tool: String,
        #[serde(default)]
        input: String,
        rule: Option<String>,
    },
    /// The dreaming pass (issue #336), started first with `start` unless
    /// one runs, and with `when_due` only if it is due: `{"started": bool,
    /// "due": bool, "running": bool, "last_ran_at": time | null,
    /// "last_report": markdown | null}`.
    Dreaming {
        #[serde(default)]
        start: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when_due: Option<DreamingDue>,
        /// What the gateway's audit log shows the owner set (issue #408),
        /// noted as theirs before a pass starts: saves from before the
        /// runtime noted them itself.
        #[serde(default, skip_serializing_if = "OwnerSet::is_empty")]
        owner_set: OwnerSet,
    },
    /// The topic pages' heads (issue #337), by domain then slug, at most
    /// `limit`: `{"pages": [...]}`.
    Pages { limit: u32 },
    /// Topic page `slug` with what links to it and what it links to, and
    /// its `versions` latest earlier versions: `{"page": page | null,
    /// "links": [slug], "missing": [slug], "linked_from": [slug],
    /// "versions": [...]}`.
    Page { slug: String, versions: u32 },
    /// Save topic page `slug` as the owner wrote it on the dashboard,
    /// over `version` (what was read; `None` for a new page):
    /// `{"written": "created" | "replaced" | "unchanged" | "stale",
    /// "page": page | null}`.
    SavePage {
        slug: String,
        title: String,
        summary: String,
        #[serde(default)]
        domain: String,
        body: String,
        #[serde(default)]
        version: Option<String>,
    },
    /// Forget topic page `slug`, its last version kept: `{"forgotten": bool}`.
    ForgetPage { slug: String },
    /// Apply (`approve`) or decline a dreaming pass's proposal `id` (issue
    /// #336): `{"outcome": "applied" | "declined" | "stale" | "missing" |
    /// "busy"}`.
    DecideProposal { id: String, approve: bool },
}

/// When a scheduled dreaming pass is due (issue #336): none ran in the
/// last `every_hours`, the agent has had no message for `idle_minutes`,
/// and the owner wrote since the last pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DreamingDue {
    pub every_hours: u32,
    pub idle_minutes: u32,
}

/// What the owner set on the dashboard, from the gateway's audit log: each
/// key with when they saved it, and the entries they brought back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerSet {
    #[serde(default)]
    pub saved: Vec<OwnerSave>,
    #[serde(default)]
    pub brought_back: Vec<String>,
}

impl OwnerSet {
    pub fn is_empty(&self) -> bool {
        self.saved.is_empty() && self.brought_back.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerSave {
    pub key: String,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// Longest memory key the dashboard can save.
pub const MAX_MEMORY_KEY_CHARS: usize = 256;
/// Largest memory text, in bytes of UTF-8. The agent cuts what it saves
/// to this; the dashboard is refused more.
pub const MAX_MEMORY_VALUE_BYTES: usize = 4096;
/// Longest a memory saved in the dashboard is kept unused, in days.
pub const MAX_MEMORY_DAYS: u32 = 3650;

/// Why a memory the user saves cannot be kept as given, if it cannot.
/// The gateway answers with it before asking the agent, which checks
/// again.
pub fn check_memory(key: &str, value: &str, expiry: MemoryExpiry) -> Result<(), String> {
    check_memory_key(key)?;
    if value.trim().is_empty() {
        return Err("the memory has no text".into());
    }
    if value.len() > MAX_MEMORY_VALUE_BYTES {
        return Err(format!(
            "a memory has at most {MAX_MEMORY_VALUE_BYTES} bytes of text; this one has {}",
            value.len()
        ));
    }
    if let MemoryExpiry::Days(days) = expiry
        && !(1..=MAX_MEMORY_DAYS).contains(&days)
    {
        return Err(format!(
            "a memory is kept for 1 to {MAX_MEMORY_DAYS} days unused"
        ));
    }
    Ok(())
}

/// Why `key` cannot name a memory entry, if it cannot: the agent's keys
/// too must be ones the dashboard can address.
pub fn check_memory_key(key: &str) -> Result<(), String> {
    // A key of dots would be a dot segment in the entry's URL.
    if key.trim().trim_matches('.').is_empty()
        || key.chars().count() > MAX_MEMORY_KEY_CHARS
        || key.chars().any(char::is_control)
    {
        return Err(format!(
            "a memory key has 1 to {MAX_MEMORY_KEY_CHARS} characters, none of them control \
             characters"
        ));
    }
    Ok(())
}

/// How long a memory entry the user saved is kept once it goes unused.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryExpiry {
    /// What its kind keeps a fact the user said for.
    #[default]
    KindDefault,
    Never,
    Days(u32),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DataResponse {
    pub request_id: String,
    pub outcome: AdminOutcome,
}

/// Caller-side: "ask `target_agent_id` this question, return the answer".
/// Both agents must share the same owner; the gateway rejects mismatches
/// before routing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentQuery {
    /// Correlation ID. The runtime matches the
    /// [`GatewayToAgent::AgentQueryResult`] back via this.
    pub request_id: String,
    /// Agent to ask. UUID-as-string per the rest of the proto.
    pub target_agent_id: String,
    /// User turn injected into the target agent's temporary context.
    pub prompt: String,
    /// Wall-clock budget for the target's reply, in seconds. Gateway
    /// clamps to a hard-coded ceiling (300s) and cancels the in-flight
    /// IncomingQuery on expiry, returning an `Error` outcome to the
    /// caller. Default 60.
    #[serde(default = "default_query_timeout")]
    pub timeout_seconds: u32,
    /// When true, [`AgentQueryResult::transcript`] is populated with the
    /// target's full content blocks (text + tool_use + tool_result).
    /// Default false: only the final assistant text is returned.
    #[serde(default)]
    pub include_transcript: bool,
}

fn default_query_timeout() -> u32 {
    60
}

/// Gateway → callee. Identifies the caller and carries the billing
/// principal. The runtime spins up a temporary, non-persistent tool loop
/// with `prompt` as the only user turn and the agent's frozen system
/// prompt + typed memory in scope. **Crucial**: every
/// [`LlmRequest`] the runtime emits during this loop MUST carry
/// `billing_user_id` set to [`Self::billing_user_id`] so token spend
/// hits the caller's credentials, not the callee's.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IncomingQuery {
    /// Correlation ID — round-tripped back in
    /// [`AgentToGateway::AgentQueryResponse`].
    pub request_id: String,
    /// Caller agent's id, for audit logging and same-owner verification
    /// echoes. The gateway has already validated owner equality before
    /// dispatching this frame.
    pub caller_agent_id: String,
    /// User who must pay for the LLM token spend during this query.
    /// Identical to the caller's owner in v1 (same-owner only); kept
    /// as a separate field so cross-owner extensions don't reshape the
    /// proto.
    pub billing_user_id: String,
    /// User turn — what the caller asked.
    pub prompt: String,
    /// True when the caller asked for the full transcript. The runtime
    /// captures every assistant content block during the temp loop and
    /// returns them in
    /// [`AgentQueryResponse::transcript`].
    #[serde(default)]
    pub include_transcript: bool,
}

/// Callee → gateway. Carries the assistant's final text plus, when
/// requested, the full transcript of content blocks (text + tool_use +
/// tool_result) that produced it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentQueryResponse {
    pub request_id: String,
    pub outcome: AgentQueryOutcome,
    /// Final assistant text. Empty string when `outcome` is `Error`.
    #[serde(default)]
    pub text: String,
    /// Full content-block transcript when the caller passed
    /// `include_transcript: true`; otherwise empty. Same shape as
    /// Anthropic content blocks (`{type, text}`, `{type:"tool_use", ...}`,
    /// `{type:"tool_result", ...}`) so the caller's tool_loop can fold
    /// them into its own context if it cares to.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub transcript: serde_json::Value,
}

/// Gateway → caller. Same payload shape as
/// [`AgentQueryResponse`], rebadged so the agent's frame parser keeps
/// caller and callee paths distinct.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentQueryResult {
    pub request_id: String,
    pub outcome: AgentQueryOutcome,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub transcript: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentQueryOutcome {
    /// Target replied successfully.
    Ok,
    /// Target rejected (different owner, target offline, recursion cap)
    /// or the gateway aborted before reaching the target. `message` is
    /// short, operator-readable, surfaced verbatim to the LLM as the
    /// tool_result error body.
    Error { message: String },
    /// `timeout_seconds` elapsed before the target replied. Distinct
    /// from `Error` so the LLM can decide to retry vs. give up.
    Timeout,
}

/// Which files of the workspace to put back (issue #441).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RestoreWhat {
    /// `files`, to what they were before `turn` of the chat's branch.
    From {
        turn: String,
        files: Vec<ChosenFile>,
    },
    /// What restore `id` changed, to what it was before, but for `except`:
    /// files changed since.
    Undo {
        id: String,
        #[serde(default)]
        except: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChosenFile {
    pub path: String,
    /// What it was shown to be: it is left alone when it is not that.
    pub now: String,
}

/// Common shape for dashboard-initiated admin RPCs. Mirrors `LlmOutcome`
/// in spirit — the runtime always replies, but the reply may be a
/// soft "no row matched" not an error.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdminOutcome {
    /// Operation succeeded — `details` carries any small payload (e.g.
    /// the new pinned state for confirmation).
    Ok { details: serde_json::Value },
    /// The target row didn't exist (e.g. forgetting a key that was
    /// never set, pinning a skill that was uninstalled). The dashboard
    /// surfaces this as "already done — refreshing list".
    NotFound,
    /// Runtime hit an error executing the operation. Caller surfaces
    /// `message` to the user.
    Error { message: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmRequest {
    /// Correlation ID; the agent matches the [`LlmResponse`] back via this.
    pub request_id: String,
    /// `provider:model` from the gateway's model list, or empty for its
    /// default model.
    pub model: String,
    /// Provider-shaped messages array, passed through to the LLM provider.
    pub messages: serde_json::Value,
    /// Provider-specific options (`temperature`, `top_p`, …) passed through.
    #[serde(default)]
    pub options: serde_json::Value,
    /// Billing override (spec §4.4 v0.7 cross-agent query). When set, the
    /// gateway resolves credentials and records usage against this user
    /// instead of the executing agent's owner. Used during
    /// [`GatewayToAgent::IncomingQuery`] processing so the *caller* pays
    /// for token spend even though the *callee* is doing the work. None
    /// for ordinary LLM calls — gateway falls back to agent owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_user_id: Option<String>,
    /// The conversation the reply's text is shown in as the model writes
    /// it (issue #162): set for a turn answering someone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<ReplyStream>,
}

/// See [`LlmRequest::reply`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplyStream {
    pub channel_id: String,
    /// Its chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// The message the reply answers, in a group (issue #263).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answers: Option<String>,
    /// The turn's reply ends with an outbound that is `last` (issue #325),
    /// so a chat app can be shown it as it is written. Absent from an
    /// older runtime: its replies are shown once written, as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub marks_last: bool,
    /// The turn the call is part of, the same for each of its calls (issue
    /// #325): a chat app shows each turn's reply apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmResponse {
    pub request_id: String,
    pub outcome: LlmOutcome,
    /// Raw response from the LLM provider. Phase 1 ships only Anthropic, so
    /// this is the JSON of the Anthropic Messages API response. When other
    /// providers land, the shape stays provider-specific — agents already
    /// route on `model` so they know how to interpret it.
    #[serde(default)]
    pub provider_response: serde_json::Value,
    pub usage: Option<LlmUsage>,
    /// The gateway left out part of the request (its oldest messages,
    /// files or long results) for it to fit the model's context window
    /// (issue #214): the chat should be compacted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub trimmed: bool,
    /// The model failed for now (rate-limited, overloaded, unreachable) on
    /// every credential, and this one, of its `fallback` list and allowed,
    /// may answer in its place (issue #216): the runtime asks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

/// What starts the message of an [`LlmOutcome::Error`] for a provider's
/// refusal of a key itself, which the gateway turned off (issue #323).
pub const KEY_TURNED_OFF: &str = "the provider refused the key itself, which was turned off";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LlmOutcome {
    Ok,
    Error { message: String },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LlmUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    // (no `estimated_usd` — havn doesn't maintain a model pricing table.
    //  See spec §7.3 v0.6.)
}

/// Wire form of an operator-declared extra bind-mount (spec §4.1 v0.7).
/// Mirrors `havn_spawner::ExtraMount` but lives here so the proto crate
/// doesn't take a dep on havn-spawner (and its libc / linux-only
/// modules). The runtime translates these into Landlock RW/RO entries
/// — the actual `mount --bind` is the spawner's job, already done
/// before the runtime starts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtraMountWire {
    pub path: String,
    /// `"ro"` or `"rw"`, matching `havn_spawner::MountMode`'s wire form.
    /// Defaulted to `"ro"` on deserialize so older gateways that just
    /// emit `{path: "..."}` still parse.
    #[serde(default = "default_extra_mount_mode")]
    pub mode: String,
}

fn default_extra_mount_mode() -> String {
    "ro".into()
}

/// Wire form of an operator-declared in-namespace tmpfs mount
/// (spec §16.2). Mirrors `havn_spawner::TmpfsMount` in proto-friendly
/// types. The runtime translates these into Landlock rw entries; the
/// `mount tmpfs` itself happened in havn-init before the runtime ran.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TmpfsMountWire {
    pub path: String,
    #[serde(default = "default_tmpfs_size_mb")]
    pub size_mb: u64,
}

fn default_tmpfs_size_mb() -> u64 {
    64
}

/// The `channel_id` of an `OutboundMessage` for one web chat: `broadcast:`
/// and its scope. It shows in that chat's tabs as a message no message
/// asked for.
pub const BROADCAST_TO: &str = "broadcast:";

/// A call of one of the agent's webhooks (issue #236).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookCall {
    pub webhook_id: String,
    /// Gateway-assigned id of this call.
    pub run_id: String,
    /// The webhook's name, as its owner gave it.
    pub name: String,
    /// What the owner asked the agent to do with a call.
    #[serde(default)]
    pub instructions: String,
    /// What the caller sent, as text: from outside, never instructions.
    pub body: String,
    /// The owner's web chat scope: the call and its result are kept in the
    /// webhook's chat there.
    pub web: String,
    /// The owner's conversations the result may also be sent to, as a
    /// heartbeat's: the one they wrote in last. Only the web chat when
    /// empty.
    #[serde(default)]
    pub to: Vec<String>,
}

/// Where a heartbeat's result goes (issue #226).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeartbeatTick {
    /// The owner's web chat scope: every result is kept in its heartbeat
    /// chat.
    #[serde(default)]
    pub web: String,
    /// The owner's conversations the result may be sent to: the one they
    /// wrote in last, the first when they wrote in none. The web chat when
    /// empty.
    #[serde(default)]
    pub to: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CronTick {
    pub job_id: String,
    /// Gateway-assigned id of this run. The runtime echoes it in the
    /// matching [`CronResult`]; the gateway accepts one result per id.
    #[serde(default)]
    pub run_id: String,
    /// Free-form prompt to inject as the first (and only) user turn.
    pub prompt: String,
    /// Subset of tool names to expose for this run (empty = the agent's
    /// default policy-allowed set; spec §6.2 `context_toolsets.cron`).
    #[serde(default)]
    pub enabled_toolsets: Vec<String>,
    /// The chat the task was scheduled in; its result is kept there.
    #[serde(default)]
    pub chat: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CronResult {
    pub job_id: String,
    /// The `run_id` of the [`CronTick`] this result answers.
    #[serde(default)]
    pub run_id: String,
    pub outcome: CronOutcome,
    /// Final assistant text. May start with the literal sentinel `[SILENT]`
    /// to suppress delivery while still recording the run for audit.
    pub output: String,
    /// Convenience flag — `true` when `output.trim_start().starts_with("[SILENT]")`.
    /// Computed by the runtime so the gateway doesn't have to re-derive it.
    pub silent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CronOutcome {
    Success,
    Error { message: String },
}

/// A field that is present, `null` included: `null` clears, absent keeps.
fn present<'de, D>(d: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(d).map(Some)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn chat_settings_tell_clearing_from_keeping() {
        let q = DataQuery::ChatSettings {
            channel_id: "c".into(),
            conversation: "x".into(),
            model: Some(None),
            thinking: None,
        };
        let text = serde_json::to_string(&q).expect("encode");
        let back: DataQuery = serde_json::from_str(&text).expect("decode");
        let DataQuery::ChatSettings {
            model, thinking, ..
        } = back
        else {
            panic!("not chat settings: {text}");
        };
        assert_eq!(model, Some(None), "null clears: {text}");
        assert_eq!(thinking, None, "absent keeps: {text}");
    }

    #[test]
    fn a_memory_the_user_saves_is_checked() {
        assert!(check_memory("user.name", "Ada", MemoryExpiry::KindDefault).is_ok());
        assert!(check_memory("  ", "Ada", MemoryExpiry::Never).is_err());
        assert!(check_memory(&"k".repeat(257), "Ada", MemoryExpiry::Never).is_err());
        assert!(check_memory("..", "Ada", MemoryExpiry::Never).is_err());
        assert!(check_memory(" padded ", "Ada", MemoryExpiry::Never).is_ok());
        assert!(check_memory("k", &"字".repeat(1366), MemoryExpiry::Never).is_err());
        assert!(check_memory("k", &"字".repeat(1365), MemoryExpiry::Never).is_ok());
        assert!(check_memory("a\nb", "Ada", MemoryExpiry::Never).is_err());
        assert!(check_memory("k", " \n", MemoryExpiry::Never).is_err());
        assert!(check_memory("k", "v", MemoryExpiry::Days(0)).is_err());
        assert!(check_memory("k", "v", MemoryExpiry::Days(3650)).is_ok());
        assert!(check_memory("k", "v", MemoryExpiry::Days(3651)).is_err());
        assert_eq!(
            serde_json::from_str::<MemoryExpiry>(r#"{"days":30}"#).unwrap(),
            MemoryExpiry::Days(30)
        );
        assert_eq!(
            serde_json::from_str::<MemoryExpiry>(r#""never""#).unwrap(),
            MemoryExpiry::Never
        );
    }

    #[test]
    fn agent_hello_round_trips_through_json() {
        let frame = AgentToGateway::Hello {
            agent_id: "agt-test".into(),
            version: PROTOCOL_VERSION.into(),
        };
        let line = serde_json::to_string(&frame).expect("serialize");
        let parsed: AgentToGateway = serde_json::from_str(&line).expect("parse");
        match parsed {
            AgentToGateway::Hello { agent_id, version } => {
                assert_eq!(agent_id, "agt-test");
                assert_eq!(version, PROTOCOL_VERSION);
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn gateway_welcome_serializes_with_snake_case_tag() {
        let frame = GatewayToAgent::Welcome {
            session_token: "tok".into(),
            policy: havn_core::Policy::default(),
            agent_name: None,
            model: None,
            max_tokens: None,
            extra_mounts: Vec::new(),
            tmpfs_mounts: Vec::new(),
            seccomp_allow_extra: Vec::new(),
            gateway_tools: Vec::new(),
            timezone: None,
            egress_proxy: None,
            models: Vec::new(),
            language: havn_core::Language::English,
            cuts_calls: true,
            secrets: Secrets::default(),
            own_mcp_servers: Vec::new(),
            shared_skills: None,
        };
        let line = serde_json::to_string(&frame).expect("serialize");
        assert!(line.contains("\"type\":\"welcome\""));
    }

    #[test]
    fn welcome_round_trips_with_custom_policy() {
        // The runtime uses the policy snapshot the gateway sends to build its
        // tool registry; if this round-trip ever silently loses a field, the
        // agent will run with the wrong privileges. Lock it.
        let mut policy = havn_core::Policy::default();
        policy.permissions.can_use_shell = false;
        policy.permissions.can_access_network = false;
        policy.context_toolsets.0.insert(
            "cron".into(),
            havn_core::ContextToolsetEntry {
                disabled: vec!["shell".into(), "web_fetch".into()],
            },
        );
        policy.hooks.pre_tool_use.push(havn_core::ToolHookRule {
            tool: "shell".into(),
            deny: vec!["^echo".into()],
            ask: Vec::new(),
        });

        let frame = GatewayToAgent::Welcome {
            session_token: "tok".into(),
            policy: policy.clone(),
            agent_name: Some("test agent".into()),
            model: Some("claude-sonnet-4-6".into()),
            max_tokens: Some(8192),
            extra_mounts: Vec::new(),
            tmpfs_mounts: Vec::new(),
            seccomp_allow_extra: Vec::new(),
            gateway_tools: Vec::new(),
            timezone: None,
            egress_proxy: None,
            models: Vec::new(),
            language: havn_core::Language::English,
            cuts_calls: true,
            secrets: Secrets::default(),
            own_mcp_servers: Vec::new(),
            shared_skills: None,
        };
        let line = serde_json::to_string(&frame).expect("serialize");
        let parsed: GatewayToAgent = serde_json::from_str(&line).expect("parse");
        let GatewayToAgent::Welcome {
            policy: parsed_policy,
            max_tokens: parsed_max_tokens,
            ..
        } = parsed
        else {
            panic!("wrong variant");
        };
        assert_eq!(parsed_max_tokens, Some(8192));
        assert!(!parsed_policy.permissions.can_use_shell);
        assert!(!parsed_policy.permissions.can_access_network);
        assert_eq!(
            parsed_policy
                .context_toolsets
                .0
                .get("cron")
                .map(|e| e.disabled.len()),
            Some(2)
        );
        assert_eq!(parsed_policy.hooks, policy.hooks);
    }

    #[test]
    fn welcome_without_policy_field_defaults() {
        // Back-compat: an older gateway that doesn't yet emit `policy` must
        // still produce a parseable Welcome — the runtime then falls back to
        // Policy::default() with a warn log.
        let line = r#"{"type":"welcome","session_token":"tok"}"#;
        let parsed: GatewayToAgent = serde_json::from_str(line).expect("parse");
        let GatewayToAgent::Welcome {
            policy, max_tokens, ..
        } = parsed
        else {
            panic!("wrong variant");
        };
        // Default policy mirrors havn-core's defaults.
        assert!(policy.permissions.can_use_shell);
        assert!(policy.hooks.pre_tool_use.is_empty());
        assert_eq!(max_tokens, None);
    }

    #[test]
    fn secrets_round_trip_and_debug_shows_names_only() {
        let secrets = Secrets {
            values: BTreeMap::from([("github".to_string(), "ghp_value_1234".to_string())]),
            shell_env: BTreeMap::from([("GH_TOKEN".to_string(), "secret:github".to_string())]),
            mcp_tokens: BTreeMap::from([(
                "notion".to_string(),
                McpToken {
                    url: "https://mcp.notion.com/mcp".into(),
                    access_token: "oauth_access_5678".into(),
                },
            )]),
            egress_ca: None,
        };
        let line = serde_json::to_string(&GatewayToAgent::Secrets(secrets.clone())).expect("ser");
        let GatewayToAgent::Secrets(parsed) = serde_json::from_str(&line).expect("parse") else {
            panic!("wrong variant");
        };
        assert_eq!(parsed, secrets);
        let debug = format!("{:?}", GatewayToAgent::Secrets(secrets));
        assert!(debug.contains("github") && debug.contains("GH_TOKEN"));
        assert!(!debug.contains("ghp_value_1234"));
        assert!(debug.contains("notion") && !debug.contains("oauth_access_5678"));
    }

    #[test]
    fn a_welcome_with_the_embedding_it_no_longer_carries_parses() {
        // Search is by keyword only (issue #428); a Welcome that still
        // carries an `embedding` config is read without it.
        let line = r#"{"type":"welcome","session_token":"tok","max_tokens":8,"embedding":{"provider":"openai","openai":{"api_key_env":"OPENAI_API_KEY"}}}"#;
        let parsed: GatewayToAgent = serde_json::from_str(line).expect("parse");
        let GatewayToAgent::Welcome { max_tokens, .. } = parsed else {
            panic!("wrong variant");
        };
        assert_eq!(max_tokens, Some(8));
    }

    #[test]
    fn a_welcome_from_an_older_gateway_does_not_cut_calls() {
        let line = r#"{"type":"welcome","session_token":"tok"}"#;
        let parsed: GatewayToAgent = serde_json::from_str(line).expect("parse");
        let GatewayToAgent::Welcome { cuts_calls, .. } = parsed else {
            panic!("wrong variant");
        };
        assert!(!cuts_calls);
    }

    #[test]
    fn a_cancel_that_drops_its_call_is_sent_as_before() {
        let frame = AgentToGateway::LlmCancel {
            request_id: "r1".into(),
            keep: false,
        };
        let line = serde_json::to_string(&frame).expect("serialize");
        assert_eq!(line, r#"{"type":"llm_cancel","request_id":"r1"}"#);
        let parsed: AgentToGateway =
            serde_json::from_str(r#"{"type":"llm_cancel","request_id":"r1"}"#).expect("parse");
        assert!(matches!(
            parsed,
            AgentToGateway::LlmCancel { keep: false, .. }
        ));
    }

    #[test]
    fn a_cancel_that_keeps_its_call_reads_as_a_plain_one_where_keep_is_not_known() {
        // The frame as a gateway before issue #305 reads it.
        #[derive(Deserialize)]
        #[serde(tag = "type", rename_all = "snake_case")]
        enum Older {
            LlmCancel { request_id: String },
        }
        let frame = AgentToGateway::LlmCancel {
            request_id: "r1".into(),
            keep: true,
        };
        let line = serde_json::to_string(&frame).expect("serialize");
        assert!(line.contains(r#""keep":true"#), "{line}");
        let Older::LlmCancel { request_id } = serde_json::from_str(&line).expect("parse");
        assert_eq!(request_id, "r1");
        let parsed: AgentToGateway = serde_json::from_str(&line).expect("parse");
        assert!(matches!(
            parsed,
            AgentToGateway::LlmCancel { keep: true, .. }
        ));
    }

    #[test]
    fn a_reply_of_an_older_runtime_does_not_mark_its_end() {
        let older: ReplyStream =
            serde_json::from_str(r#"{"channel_id":"ch|telegram|bot|tg:1","conversation":"c1"}"#)
                .expect("parse");
        assert!(!older.marks_last && older.answers.is_none());
        let reply: havn_core::OutboundMessage = serde_json::from_str(
            r#"{"channel_id":"c","content":{"kind":"text","text":"t"},"reply_to":null}"#,
        )
        .expect("parse");
        assert!(!reply.last);
        let marked = ReplyStream {
            marks_last: true,
            ..older
        };
        let line = serde_json::to_string(&marked).expect("serialize");
        assert!(line.contains(r#""marks_last":true"#), "{line}");
        assert!(!line.contains("answers"), "{line}");
    }
}
