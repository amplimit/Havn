//! Gateway configuration loading.
//!
//! Loaded once at startup. Mid-process config edits go through the
//! hot-reload path described in spec §8.4 (rule table, fs-watch,
//! debounced) — wired into this module in a follow-up commit.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GatewayConfig {
    pub listen: String,
    /// Where the gateway serves the dashboard, with the API under `/api`
    /// (issue #259); empty to serve none.
    pub dashboard_listen: String,
    /// Where the gateway serves Prometheus metrics at `/metrics` (issue
    /// #236); empty, the default, to serve none.
    pub metrics_listen: String,
    /// Whether the gateway looks once a day for a newer release, to show in
    /// the dashboard (issue #236). On by default.
    pub update_check: bool,
    /// Path to the gateway's `SQLite` database file. Per locked scope, no
    /// other datastore is supported. Created on first run with WAL + foreign
    /// keys.
    pub db_path: PathBuf,
    /// Unix socket path that agent runtime processes dial back into.
    pub agent_socket_path: PathBuf,
    /// Root directory under which per-agent workspaces are created.
    pub workspace_root: PathBuf,
    /// Path to the `havn-runtime` binary the spawner exec()s. When unset,
    /// the gateway resolves it from the same directory as its own binary.
    pub runtime_binary: Option<PathBuf>,
    /// Path to the `havn-init` PID-1 shim used by the namespace spawner
    /// (spec §4.1). When unset, resolved next to the gateway binary like
    /// `runtime_binary`. The subprocess fallback ignores this field.
    pub init_binary: Option<PathBuf>,
    /// `Origin` headers accepted on the `WebSocket` `WebChat` endpoint
    /// (spec §11 ClawJacked-class mitigation). Defaults cover the Next.js
    /// dashboard's dev server. Production deployments add their domain.
    pub allowed_origins: Vec<String>,
    pub reload: ReloadConfig,
    /// Trust-header configuration (spec §1.7). When enabled, the
    /// gateway resolves the calling user from the identity header
    /// set by an upstream reverse proxy. Required for any non-loopback
    /// listen address; the startup guard refuses to bind otherwise.
    pub trust_header: TrustHeaderConfig,
    /// `[embedding]`, no longer used: search is by keyword only (issue
    /// #428). Still read, so a config that sets it starts, with a warning
    /// ([`Self::embedding_warning`]).
    #[serde(default, skip_serializing)]
    pub embedding: Option<serde::de::IgnoredAny>,
    /// Operator-declared extra bind-mounts injected into every agent's
    /// namespace (spec §4.1 v0.7). Used by capability packs that drop
    /// binaries under a host path the agent would otherwise not see —
    /// e.g. `/opt/havn/playwright-cli` for havn-pack-browser.
    ///
    /// **Operator-only.** Per-agent config CANNOT specify mounts (would
    /// give any agent owner arbitrary host-FS access — spec §1.7 trust
    /// model says operator owns mount config, same as `HAVN_AGE_KEY`
    /// and trust_header).
    ///
    /// TOML form:
    /// ```toml
    /// [[extra_mounts]]
    /// path = "/opt/havn/playwright-cli"
    /// mode = "ro"   # or "rw"; default "ro"
    /// ```
    #[serde(default)]
    pub extra_mounts: Vec<havn_spawner::ExtraMount>,
    /// Operator-declared in-namespace tmpfs mounts (spec §16.2).
    /// Mounted inside the agent rootfs after pivot, with
    /// `MS_NOSUID|MS_NODEV` always on. The capability-pack motivating
    /// case is `/dev/shm` for any browser pack — Chromium crashes
    /// without it on JS-heavy pages — but havn-spawner is unaware of
    /// the pack.
    ///
    /// **Operator-only**, same trust posture as `extra_mounts`.
    ///
    /// TOML form:
    /// ```toml
    /// [[tmpfs_mounts]]
    /// path = "/dev/shm"
    /// size_mb = 1024
    /// ```
    #[serde(default)]
    pub tmpfs_mounts: Vec<havn_spawner::TmpfsMount>,
    /// Seccomp section — operator-declared relaxations to the runtime
    /// blocklist (spec §16.2). Default empty: agents run with the v0.6
    /// baseline blocklist. Names are validated by the runtime against
    /// `libc::SYS_*`; unknown names refuse the runtime startup (typo
    /// guard).
    ///
    /// TOML form:
    /// ```toml
    /// [seccomp]
    /// allow_extra = ["pivot_root", "userfaultfd", "user_namespaces"]
    /// ```
    #[serde(default)]
    pub seccomp: SeccompConfig,
    /// Per-agent network knobs (spec §6.3 v0.7 / §16). Default values
    /// match what the gateway hard-coded before this section was
    /// introduced — operators only fill it in when they need to
    /// override (internal DNS, conflicting CIDR with VPN/Docker, …).
    #[serde(default)]
    pub network: NetworkConfig,
    /// LLM proxy settings.
    ///
    /// TOML form:
    /// ```toml
    /// [llm]
    /// max_tokens_ceiling = 16000
    ///
    /// [llm.base_url]
    /// anthropic = "https://llm-gateway.internal.example"
    ///
    /// [llm.endpoints.ollama]
    /// api = "openai"
    /// base_url = "http://127.0.0.1:11434/v1"
    /// ```
    #[serde(default)]
    pub llm: LlmConfig,
    /// What the dashboard may show of agents' workspaces (issue #177).
    #[serde(default)]
    pub workspace: WorkspaceConfig,
    /// `[tasks]`: whether people hand each other tasks (issue #465),
    /// hot-reloaded.
    #[serde(default)]
    pub tasks: TasksConfig,
    /// Dreaming passes' defaults for agents that set none (issue #336),
    /// hot-reloaded.
    #[serde(default)]
    pub dreaming: crate::dreaming::Defaults,
    /// `[secrets]`: whether every agent's secrets are protected (issue
    /// #233), hot-reloaded; an agent gets it at its next start.
    #[serde(default)]
    pub secrets: SecretsConfig,
    /// What channel bots tell senders who are not paired yet, per channel
    /// and account (issue #183), hot-reloaded.
    #[serde(default)]
    pub channel_texts: ChannelTexts,
    /// How voice notes and audio files are transcribed (issue #164);
    /// unset, they are not. Hot-reloaded.
    #[serde(default)]
    pub transcription: Option<crate::transcribe::Transcription>,
    /// The model `watch_video` asks about videos (issue #355); unset, the
    /// tool is not offered. Hot-reloaded.
    #[serde(default)]
    pub video: Option<crate::video::Video>,
    /// The model `generate_image` has pictures made by (issue #443); unset,
    /// the tool is not offered. Hot-reloaded.
    #[serde(default)]
    pub images: Option<crate::images::Images>,
    /// How much of what people sent (images, documents' text) a request
    /// carries (issue #211). Hot-reloaded.
    #[serde(default)]
    pub attachments: AttachmentLimits,
    /// Backend of the `web_search` tool.
    ///
    /// TOML form:
    /// ```toml
    /// [search]
    /// provider = "auto"   # or off, openrouter, brave, tavily, exa, searxng
    /// searxng_url = "http://127.0.0.1:8888"
    /// ```
    #[serde(default)]
    pub search: SearchConfig,
    /// The `web_fetch` tool.
    ///
    /// TOML form:
    /// ```toml
    /// [fetch]
    /// model = "openrouter:deepseek/deepseek-v4.1-flash-1017"
    /// per_user_per_minute = 30
    /// ```
    #[serde(default)]
    pub fetch: FetchConfig,
    /// Remote MCP servers (issue #234), applied on restart.
    ///
    /// TOML form:
    /// ```toml
    /// [mcp]
    /// remote = "on"                       # or "off"; left out, on for the operator's agents only, and off with trust_header
    /// remote_hosts = ["mcp.notion.com"]   # empty: any host
    /// ```
    #[serde(default)]
    pub mcp: McpConfig,
    /// Channel-adapter account configuration (spec §3.4). Keyed by
    /// channel id ("telegram", "slack", …); each value lists the
    /// operator-controlled accounts (bot identities) on that channel.
    /// WebChat is NOT a channel adapter — it's the dashboard's console
    /// (spec §3.6) — and does not appear here.
    #[serde(default)]
    pub channels: std::collections::BTreeMap<String, ChannelEntry>,
    /// Cross-channel agent bindings (spec §3.5). Each binding routes
    /// inbound messages from a `(channel, account_id)` pair to a
    /// specific agent. Bindings are config-only — there is no DB
    /// table; operators edit gateway.toml + restart (or hot-reload via
    /// §8.4 once that path supports new TOML keys).
    #[serde(default)]
    pub bindings: Vec<ChannelBindingConfig>,
}

/// One channel's accounts list (spec §3.4). The TOML shape is
/// `[[channels.<channel>.accounts]]` — multiple accounts per channel,
/// one bot per account.
#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
pub struct ChannelEntry {
    #[serde(default)]
    pub accounts: Vec<ChannelAccount>,
}

/// One operator-controlled bot identity on a chat platform (spec §3.4).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ChannelAccount {
    /// Operator-supplied stable id (e.g. "alice-tg-bot"). Referenced by
    /// `[[bindings]] account_id = ...`. Unique within its channel; the
    /// gateway's startup validation flags duplicates.
    pub id: String,
    /// Reference to the credential row holding the WS auth token —
    /// `secret:<provider>:<name>` format. Provider should be
    /// `channel:<channel_id>` (e.g. `channel:telegram`); name should
    /// match `id` above by convention but the gateway only enforces
    /// resolvability, not naming convention.
    pub adapter_token_ref: String,
    /// DM access policy. Default `allowlist` — only senders listed in
    /// `allow_from` or admitted with an invite code (`havn invite
    /// create`) may DM; neither = deny all (safe default). Operators with
    /// public bots set `open`.
    #[serde(default)]
    pub dm_policy: DmPolicy,
    /// Platform-prefixed sender IDs allowed when `dm_policy = "allowlist"`,
    /// in addition to the invite allowlist in the DB. Ignored under other
    /// policies.
    #[serde(default)]
    pub allow_from: Vec<String>,
    /// Platform-prefixed sender IDs who may use the admin chat commands
    /// (`/model`, `/agent_model`, `/usage`, `/approve`, `/deny`): they
    /// spend the agent owner's credentials or let a step through. Empty,
    /// the default, is nobody; the owner can still use them in the web
    /// chat.
    #[serde(default)]
    pub admins: Vec<String>,
    /// The bot's username on its platform (Telegram: `acme_bot`), for the
    /// pairing links the dashboard shows (`https://t.me/acme_bot?start=`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_username: Option<String>,
    /// Groups the bot may be used in (issue #263): `off` (the default),
    /// `allowlist` (those in `allow_groups` and those the agent's owner
    /// let in) or `open`.
    #[serde(default)]
    pub group_policy: GroupPolicy,
    /// Platform-prefixed group ids let in when `group_policy =
    /// "allowlist"`. A group let in admits its members there only, not
    /// in private chats.
    #[serde(default)]
    pub allow_groups: Vec<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupPolicy {
    /// Group messages are dropped.
    #[default]
    Off,
    /// Groups in `allow_groups` or let in by the owner; others are
    /// turned away and listed for the owner.
    Allowlist,
    /// Every group the bot is added to.
    Open,
}

impl GroupPolicy {
    /// As config.toml writes it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Allowlist => "allowlist",
            Self::Open => "open",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DmPolicy {
    /// Only senders listed in `allow_from` or admitted with an invite
    /// code may DM. Neither = deny all. Safe failure direction: "nobody
    /// can use it" rather than "everyone can use it".
    #[default]
    Allowlist,
    /// Any sender on the platform may DM. Use for public help bots or
    /// personal bots where the operator controls visibility at the
    /// platform level (e.g. Telegram bot handle is private).
    Open,
}

impl DmPolicy {
    /// As config.toml writes it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Allowlist => "allowlist",
            Self::Open => "open",
        }
    }
}

/// Why senders admitted by invite to `(channel, account_id)` are not in
/// effect, or `None` when they are. Grants stay in the DB and apply
/// again if the account comes back as `allowlist`.
#[must_use]
pub fn inactive_grant_reason(
    channels: &std::collections::BTreeMap<String, ChannelEntry>,
    channel: &str,
    account_id: &str,
) -> Option<&'static str> {
    match channels
        .get(channel)
        .and_then(|entry| entry.accounts.iter().find(|a| a.id == account_id))
    {
        None => Some("account is not configured"),
        Some(acct) if acct.dm_policy != DmPolicy::Allowlist => Some("dm_policy is not allowlist"),
        Some(_) => None,
    }
}

/// One cross-channel binding (spec §3.5). The same agent can have
/// multiple bindings — one per channel it should appear on.
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub struct ChannelBindingConfig {
    pub agent_id: String,
    pub channel: String,
    pub account_id: String,
}

/// Validate `[[bindings]]` against `[[channels.<channel>.accounts]]`
/// at gateway startup (spec §3.5). Returns the list of binding
/// indices that reference a channel/account pair that doesn't exist —
/// caller logs warnings, does not refuse to start (operators should
/// be able to comment out an account temporarily without crashing
/// every other binding's gateway).
///
/// Agent-id existence is NOT checked here — that's a DB lookup the
/// gateway can't do at config-load time without circular dep on the
/// pool. Bindings to nonexistent agents surface their own clear
/// errors at first inbound message dispatch.
#[must_use]
pub fn dangling_bindings(cfg: &GatewayConfig) -> Vec<DanglingBinding> {
    let mut out = Vec::new();
    for (idx, b) in cfg.bindings.iter().enumerate() {
        let entry = cfg.channels.get(&b.channel);
        let known_channel = entry.is_some();
        let known_account = entry.is_some_and(|e| e.accounts.iter().any(|a| a.id == b.account_id));
        if !known_channel || !known_account {
            out.push(DanglingBinding {
                index: idx,
                agent_id: b.agent_id.clone(),
                channel: b.channel.clone(),
                account_id: b.account_id.clone(),
                reason: if known_channel {
                    DanglingReason::UnknownAccount
                } else {
                    DanglingReason::UnknownChannel
                },
            });
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct DanglingBinding {
    pub index: usize,
    pub agent_id: String,
    pub channel: String,
    pub account_id: String,
    pub reason: DanglingReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DanglingReason {
    UnknownChannel,
    UnknownAccount,
}

#[derive(Debug, Clone, Default, serde::Deserialize, serde::Serialize)]
pub struct SeccompConfig {
    /// Names of syscalls to remove from the runtime's seccomp blocklist.
    /// See spec §16.2 — the only mechanism by which an operator can let
    /// a workload (typically a capability pack) call a syscall the
    /// default blocklist denies. Pack documentation lists which names
    /// are needed; the operator pastes them here. `user_namespaces` lets
    /// agents create user namespaces, which they otherwise cannot.
    #[serde(default)]
    pub allow_extra: Vec<String>,
}

/// Per-agent network configuration (spec §6.3 v0.7 / §16).
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct NetworkConfig {
    /// DNS servers written into the agent namespace's `/etc/resolv.conf`
    /// when the agent has `network_policy.egress_allowed=true`.
    /// Defaults to public resolvers; operators with internal DNS
    /// (Pi-hole, corporate split-horizon, DoH bridge) override here.
    /// Does NOT affect agents whose policy disallows egress —
    /// resolv.conf isn't even mounted in that case.
    pub agent_dns: Vec<String>,
    /// CIDR pool for per-agent /30 subnets. Default `10.42.0.0/16`
    /// gives 16384 simultaneous agents. Operators with conflicting
    /// VPN / Docker bridge / k8s pod networks override here. Setup
    /// refuses to start the gateway if this collides with an existing
    /// host route.
    pub agent_pool_cidr: String,
    /// IPv4 addresses or CIDRs that agents with egress may reach even
    /// though they lie in private, link-local or CGNAT ranges, which are
    /// otherwise blocked (an internal API, a LAN service). The `agent_dns`
    /// servers are always reachable. Default empty.
    pub agent_private_access: Vec<String>,
    /// Domains no agent may reach (`web_fetch`, and the egress proxy of
    /// #136), added to every agent's `network_policy.blocked_domains`;
    /// users, team admins and agents cannot remove them. An entry
    /// matches its subdomains.
    pub blocked_domains: Vec<String>,
    /// Port of the egress proxy on the gateway host, reachable only from
    /// agents (see `network_policy.egress_proxy`). Below 1024 by default,
    /// so only root can take it before the gateway does.
    pub egress_proxy_port: u16,
    /// Network access of agents created from now on, unless their config
    /// sets one: `off`, `allowlist` (through the egress proxy, asking the
    /// owner about each new domain) or `all` (every public address).
    pub default_egress: String,
}

/// `[mcp]`: whether agents may use remote MCP servers, and at which hosts.
/// Within that, each agent reaches a server only as its network policy
/// lets it reach the host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpConfig {
    /// `on` or `off`. Left out, `on` for the agents of the gateway's operator
    /// and `off` for everyone else's, and all with `trust_header`: every
    /// member could have the gateway send OAuth requests to hosts of their
    /// choosing.
    pub remote: Option<String>,
    /// When not empty, the only hosts remote servers may be at; an entry
    /// covers its subdomains, as `allowed_domains` do.
    pub remote_hosts: Vec<String>,
}

impl McpConfig {
    /// Whether agents, an `operator`'s or not, may use remote servers at all.
    pub fn remote_on(&self, operator: bool) -> bool {
        self.remote
            .as_deref()
            .map_or(operator, |remote| remote != "off")
    }

    /// Whether a remote server at `host` may be used.
    pub fn allows(&self, host: &str, operator: bool) -> bool {
        self.remote_on(operator)
            && (self.remote_hosts.is_empty()
                || havn_core::policy::domain_listed(&self.remote_hosts, host))
    }

    /// Why a remote server at `host` may not be used, when it may not.
    pub fn refusal(&self, host: &str, operator: bool) -> Option<String> {
        if !self.remote_on(operator) {
            Some("this gateway's operator does not allow remote MCP servers ([mcp] remote)".into())
        } else if !self.allows(host, operator) {
            Some(format!(
                "this gateway's operator does not allow MCP servers at {host} ([mcp] remote_hosts)"
            ))
        } else {
            None
        }
    }
}

/// `[channel_texts.<channel>.<account>]`: what an `allowlist` bot tells a
/// sender who is not paired yet; each text left out is the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PairingTexts {
    /// The answer to `/start`.
    pub welcome: Option<String>,
    /// The answer to any other message.
    pub unpaired: Option<String>,
    /// The answer to a code that is wrong, used or expired.
    pub invalid_code: Option<String>,
    /// The answer to a code sent after too many tries.
    pub too_many_tries: Option<String>,
    /// The answer to a pairing code made on the web when the sender is
    /// connected to another Havn account.
    pub linked_elsewhere: Option<String>,
    /// The answer to `/help`.
    pub help: Option<String>,
    /// The answer to a code accepted.
    pub paired: Option<String>,
    /// The answer to a pairing code made on the web, which links the
    /// sender to a Havn account; `{name}` is the account's name.
    pub linked: Option<String>,
}

/// Channel id, then account id, to the account's texts.
pub type ChannelTexts =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, PairingTexts>>;

/// `[workspace]`: whether owners may browse their agents' workspaces from
/// the dashboard. Off unless turned on; with it on, each agent's page is on
/// unless its owner turns it off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct WorkspaceConfig {
    pub browse: bool,
}

/// `[tasks]` (issue #465): off by default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct TasksConfig {
    pub enabled: bool,
}

/// `[secrets]` (issue #233): with `protect` on, every agent holds
/// placeholders for its secrets, which the egress proxy replaces with the
/// values in HTTPS requests to the hosts each is bound to; no owner can
/// turn it off for an agent. Off, each owner chooses for their own agents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct SecretsConfig {
    pub protect: bool,
}

/// How much of what people sent stays in front of the model (issue #211):
/// every request carries the images and documents' text of the chat where
/// they were sent, the newest first, up to these; older ones are named
/// only. A video goes only with the requests of the turn it was sent in
/// (issue #355), to a model that takes video; videos and images share a
/// request's room for files (30 MB of base64, 18 MB on Gemini's own API),
/// the turn's videos first.
///
/// ```toml
/// [attachments]
/// images         = 10          # images in a request
/// image_bytes    = 10000000    # their bytes in all
/// video_bytes    = 20000000    # videos' bytes in a request, within its room
/// document_chars = 100000      # documents' text in a request, as shown
/// file_chars     = 30000       # one document's text
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AttachmentLimits {
    pub images: usize,
    pub image_bytes: u64,
    pub video_bytes: u64,
    pub document_chars: usize,
    pub file_chars: usize,
}

impl Default for AttachmentLimits {
    fn default() -> Self {
        Self {
            // Every request of a turn carries them again: kept to what a
            // modest context window and a home uplink take.
            images: 10,
            // Gemini takes 20 MB of base64 in a request.
            image_bytes: 10_000_000,
            // As much again, for the video the turn was sent with: the
            // largest the evaluation of issue #355 sent through OpenRouter.
            video_bytes: 20_000_000,
            document_chars: 100_000,
            file_chars: 30_000,
        }
    }
}

/// `running`'s accounts with who may reach each taken from `new` (issue
/// #273): `dm_policy`, `allow_from`, `group_policy`, `allow_groups`,
/// `admins` and `bot_username`, which apply to the next message. The
/// accounts themselves stay as they run, each with the `adapter_token_ref`
/// its adapter's session was let in by: those `new` adds or drops, or
/// gives another token, are named in the second part, as they wait for a
/// restart.
#[must_use]
pub fn with_policies_of(
    running: &std::collections::BTreeMap<String, ChannelEntry>,
    new: &std::collections::BTreeMap<String, ChannelEntry>,
) -> (
    std::collections::BTreeMap<String, ChannelEntry>,
    Vec<String>,
) {
    let mut merged = running.clone();
    let mut waiting = Vec::new();
    for (channel, entry) in &mut merged {
        for account in &mut entry.accounts {
            let found = new
                .get(channel)
                .and_then(|e| e.accounts.iter().find(|a| a.id == account.id));
            let Some(next) = found else {
                waiting.push(format!("{channel}/{}", account.id));
                continue;
            };
            account.dm_policy = next.dm_policy;
            account.allow_from.clone_from(&next.allow_from);
            account.group_policy = next.group_policy;
            account.allow_groups.clone_from(&next.allow_groups);
            account.admins.clone_from(&next.admins);
            account.bot_username.clone_from(&next.bot_username);
            if next.adapter_token_ref != account.adapter_token_ref {
                waiting.push(format!("{channel}/{}", account.id));
            }
        }
    }
    for (channel, entry) in new {
        for account in &entry.accounts {
            let running_it = running
                .get(channel)
                .is_some_and(|e| e.accounts.iter().any(|a| a.id == account.id));
            if !running_it {
                waiting.push(format!("{channel}/{}", account.id));
            }
        }
    }
    (merged, waiting)
}

/// Set `key` of `table` to `text`, keeping what was written around the
/// old value (a comment after it).
fn set_kept(table: &mut toml_edit::Table, key: &str, text: &str) {
    let mut value = toml_edit::Value::from(text);
    if let Some(old) = table.get(key).and_then(toml_edit::Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    table[key] = toml_edit::Item::Value(value);
}

/// Set the policies given of the account `account_id` of `channel` in the
/// config file at `path` (issue #273), keeping the rest of the file as it
/// is: `dm_policy` for private chats, `group_policy` for groups. What is
/// written must load, else the file is left as it is: what loaded.
pub fn write_account_policy(
    path: &std::path::Path,
    channel: &str,
    account_id: &str,
    dm_policy: Option<DmPolicy>,
    group_policy: Option<GroupPolicy>,
) -> anyhow::Result<GatewayConfig> {
    use anyhow::Context as _;
    let target =
        std::fs::canonicalize(path).with_context(|| format!("resolving {}", path.display()))?;
    let raw = std::fs::read_to_string(&target)
        .with_context(|| format!("reading {}", target.display()))?;
    let mut doc: toml_edit::DocumentMut = raw
        .parse()
        .with_context(|| format!("parsing {}", target.display()))?;
    let accounts = doc
        .get_mut("channels")
        .and_then(|channels| channels.get_mut(channel))
        .and_then(|entry| entry.get_mut("accounts"))
        .and_then(toml_edit::Item::as_array_of_tables_mut)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "{} has no [[channels.{channel}.accounts]] tables to change; edit it by hand",
                target.display()
            )
        })?;
    let account = accounts
        .iter_mut()
        .find(|a| a.get("id").and_then(toml_edit::Item::as_str) == Some(account_id))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "{} has no account {account_id} under [[channels.{channel}.accounts]]",
                target.display()
            )
        })?;
    if let Some(policy) = dm_policy {
        set_kept(account, "dm_policy", policy.name());
    }
    if let Some(policy) = group_policy {
        set_kept(account, "group_policy", policy.name());
    }
    let written = doc.to_string();
    let loaded = GatewayConfig::from_toml(&written)
        .context("config.toml has changes the gateway could not load; fix the file, then retry")?;
    crate::model_catalog::replace_file(&target, written.as_bytes())?;
    Ok(loaded)
}

/// Set `[workspace] browse` in the config file at `path`, keeping the rest
/// of the file as it is.
pub fn write_workspace_browse(path: &std::path::Path, browse: bool) -> anyhow::Result<()> {
    write_switch(path, "workspace", "browse", browse)
}

/// Set `key` of `[section]` in the config file at `path` to `on`, keeping the
/// rest of the file as it is.
pub fn write_switch(
    path: &std::path::Path,
    section: &str,
    key: &str,
    on: bool,
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let target = match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(e) => return Err(e).with_context(|| format!("resolving {}", path.display())),
    };
    let raw = match std::fs::read_to_string(&target) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", target.display())),
    };
    let mut doc: toml_edit::DocumentMut = raw
        .parse()
        .with_context(|| format!("parsing {}", target.display()))?;
    let item = doc
        .entry(section)
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
    if let Some(inline) = item.as_inline_table_mut() {
        let table = std::mem::replace(inline, toml_edit::InlineTable::new()).into_table();
        *item = toml_edit::Item::Table(table);
    }
    let table = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("{section} in {} is not a table", target.display()))?;
    table[key] = toml_edit::value(on);
    crate::model_catalog::replace_file(&target, doc.to_string().as_bytes())
}

/// The sections for pictures, sound and video: each set whole, or not there.
pub const MEDIA: [&str; 3] = ["images", "transcription", "video"];

/// The text of the config file at `path`, and where it is, through links;
/// empty when there is none.
fn config_text(path: &std::path::Path) -> anyhow::Result<(std::path::PathBuf, String)> {
    use anyhow::Context as _;
    let target = match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(e) => return Err(e).with_context(|| format!("resolving {}", path.display())),
    };
    let raw = match std::fs::read_to_string(&target) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", target.display())),
    };
    Ok((target, raw))
}

/// What tells [`MEDIA`] of `raw` from another time's.
fn version_of_media(raw: &str) -> anyhow::Result<String> {
    use sha2::Digest as _;
    let file: toml::Table = toml::from_str(raw)?;
    let mut hash = sha2::Sha256::new();
    for name in MEDIA {
        let text = file.get(name).map(ToString::to_string).unwrap_or_default();
        hash.update(format!("{name}:{}:{text}", text.len()));
    }
    Ok(hash
        .finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The config the file at `path` holds, and the [`version_of_media`] of it.
pub fn read_media(path: &std::path::Path) -> anyhow::Result<(GatewayConfig, String)> {
    let raw = config_text(path)?.1;
    let version = version_of_media(&raw)?;
    Ok((GatewayConfig::from_toml(&raw)?, version))
}

/// Where the tables of `table` are in the file, those of arrays too.
fn table_positions(table: &toml_edit::Table, found: &mut Vec<isize>) {
    found.extend(table.position());
    for (_, item) in table {
        if let Some(inner) = item.as_table() {
            table_positions(inner, found);
        }
        for inner in item.as_array_of_tables().into_iter().flatten() {
            table_positions(inner, found);
        }
    }
}

/// The one of them at `position`.
fn table_at(table: &mut toml_edit::Table, position: isize) -> Option<&mut toml_edit::Table> {
    if table.position() == Some(position) {
        return Some(table);
    }
    table.iter_mut().find_map(|(_, item)| match item {
        toml_edit::Item::Table(inner) => table_at(inner, position),
        toml_edit::Item::ArrayOfTables(all) => {
            all.iter_mut().find_map(|inner| table_at(inner, position))
        }
        _ => None,
    })
}

/// Take table `name` out of `doc`, and leave what is written above it, over
/// what comes next: a file's first lines may be there.
fn take_out(doc: &mut toml_edit::DocumentMut, name: &str) {
    let Some(item) = doc.remove(name) else {
        return;
    };
    let Some(table) = item.as_table() else {
        return;
    };
    let above = table
        .decor()
        .prefix()
        .and_then(|p| p.as_str())
        .unwrap_or_default()
        .to_string();
    if !above.contains('#') {
        return;
    }
    let after = table.position().unwrap_or(isize::MAX);
    let mut there = Vec::new();
    table_positions(doc.as_table(), &mut there);
    let next = there.into_iter().filter(|at| *at > after).min();
    match next.and_then(|at| table_at(doc.as_table_mut(), at)) {
        Some(table) => {
            let own = table
                .decor()
                .prefix()
                .and_then(|p| p.as_str())
                .unwrap_or_default()
                .to_string();
            table.decor_mut().set_prefix(format!("{above}{own}"));
        }
        None => {
            let own = doc.trailing().as_str().unwrap_or_default().to_string();
            doc.set_trailing(format!("{above}{own}"));
        }
    }
}

/// Write section `name`, one of [`MEDIA`], to the config file at `path`, or
/// take it out, keeping the rest of the file as it is: the config that makes.
/// `None`, and nothing written, when they are not of `version` any more.
///
/// # Errors
///
/// [`crate::model_catalog::Unloadable`] when the gateway could not load it.
pub fn write_media(
    path: &std::path::Path,
    name: &str,
    set: Option<toml::Table>,
    version: &str,
) -> anyhow::Result<Option<GatewayConfig>> {
    use anyhow::Context as _;
    let (target, raw) = config_text(path)?;
    if version_of_media(&raw)? != version {
        return Ok(None);
    }
    let mut doc: toml_edit::DocumentMut = raw
        .parse()
        .with_context(|| format!("parsing {}", target.display()))?;
    match set {
        None => take_out(&mut doc, name),
        Some(set) => {
            let set: toml_edit::DocumentMut = toml::to_string(&set)?.parse()?;
            let item = doc
                .entry(name)
                .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
            if let Some(inline) = item.as_inline_table_mut() {
                let table = std::mem::replace(inline, toml_edit::InlineTable::new()).into_table();
                *item = toml_edit::Item::Table(table);
            }
            let table = item
                .as_table_mut()
                .ok_or_else(|| anyhow::anyhow!("{name} in {} is not a table", target.display()))?;
            table.retain(|key, _| set.contains_key(key));
            for (key, item) in set.iter() {
                let mut item = item.clone();
                // What is written beside the old one stays beside the new.
                if let (Some(value), Some(was)) = (
                    item.as_value_mut(),
                    table.get(key).and_then(toml_edit::Item::as_value),
                ) {
                    *value.decor_mut() = was.decor().clone();
                }
                table[key] = item;
            }
        }
    }
    let text = doc.to_string();
    let config = GatewayConfig::from_toml(&text)
        .map_err(|e| crate::model_catalog::Unloadable(format!("{e:#}")))?;
    crate::model_catalog::replace_file(&target, text.as_bytes())?;
    Ok(Some(config))
}

/// Write `[secrets] protect` to the config file at `path`, keeping the
/// rest of the file as it is.
pub fn write_secrets(path: &std::path::Path, secrets: SecretsConfig) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let target = match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(e) => return Err(e).with_context(|| format!("resolving {}", path.display())),
    };
    let raw = match std::fs::read_to_string(&target) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", target.display())),
    };
    let mut doc: toml_edit::DocumentMut = raw
        .parse()
        .with_context(|| format!("parsing {}", target.display()))?;
    let item = doc
        .entry("secrets")
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
    if let Some(inline) = item.as_inline_table_mut() {
        let table = std::mem::replace(inline, toml_edit::InlineTable::new()).into_table();
        *item = toml_edit::Item::Table(table);
    }
    let table = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("secrets in {} is not a table", target.display()))?;
    table["protect"] = toml_edit::value(secrets.protect);
    crate::model_catalog::replace_file(&target, doc.to_string().as_bytes())
}

/// Write `[dreaming]` `every_hours` and `idle_minutes` to the config
/// file at `path`, keeping the rest of the file as it is.
pub fn write_dreaming(
    path: &std::path::Path,
    defaults: crate::dreaming::Defaults,
) -> anyhow::Result<()> {
    use anyhow::Context as _;
    let target = match std::fs::canonicalize(path) {
        Ok(p) => p,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(e) => return Err(e).with_context(|| format!("resolving {}", path.display())),
    };
    let raw = match std::fs::read_to_string(&target) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", target.display())),
    };
    let mut doc: toml_edit::DocumentMut = raw
        .parse()
        .with_context(|| format!("parsing {}", target.display()))?;
    let item = doc
        .entry("dreaming")
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
    if let Some(inline) = item.as_inline_table_mut() {
        let table = std::mem::replace(inline, toml_edit::InlineTable::new()).into_table();
        *item = toml_edit::Item::Table(table);
    }
    let table = item
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("dreaming in {} is not a table", target.display()))?;
    table["every_hours"] = toml_edit::value(i64::from(defaults.every_hours));
    table["idle_minutes"] = toml_edit::value(i64::from(defaults.idle_minutes));
    crate::model_catalog::replace_file(&target, doc.to_string().as_bytes())
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct LlmConfig {
    /// Upper bound on `max_tokens` for every LLM call the gateway proxies,
    /// whatever the agent's config or the runtime asks for. The proxy also
    /// clamps to the model's own output limit where it knows it. Default
    /// [`DEFAULT_MAX_TOKENS_CEILING`], the largest output limit of a known
    /// model; 0 is rejected.
    ///
    /// While a call runs it holds a reservation of up to this many output
    /// tokens against the token caps it is billed to. On shared credentials
    /// with small caps, a lower value keeps one user's large `max_tokens`
    /// from tying up the remaining budget of everyone else.
    pub max_tokens_ceiling: u32,
    /// API base URL per provider (`anthropic`, `openai`, `openrouter`,
    /// `gemini`) in place of the provider's public one, for an
    /// API-compatible endpoint or a test double. The provider's credentials
    /// are sent there. Operator config only; agents and API users cannot set
    /// it.
    pub base_url: std::collections::BTreeMap<String, String>,
    /// Named endpoints that speak the API of a built-in provider (issue
    /// #232), such as a local Ollama or vLLM server: models name them as
    /// `<name>:<model>`, and their credentials are stored under the name.
    /// Operator config only.
    pub endpoints: Endpoints,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    /// The model that writes chats' titles (issue #179), unless a team's
    /// policy names another. Unset, each agent's own model writes them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_model: Option<String>,
    pub models: Vec<crate::model_catalog::ModelEntry>,
}

impl LlmConfig {
    #[must_use]
    pub fn catalog(&self) -> crate::model_catalog::ModelCatalog {
        crate::model_catalog::ModelCatalog {
            default_model: self.default_model.clone(),
            title_model: self.title_model.clone(),
            models: self.models.clone(),
        }
    }
}

pub const DEFAULT_MAX_TOKENS_CEILING: u32 = 128_000;

/// An `[llm.endpoints]` entry: the API it speaks and where; for
/// `claude-cli`, the command run in place of a URL.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub api: EndpointApi,
    /// Every API's but `claude-cli`'s.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub base_url: String,
    /// `claude-cli` only: the `claude` command, by name on `PATH` or by
    /// absolute path; `claude` when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl Endpoint {
    /// Where a call goes: the URL, or for `claude-cli` the command.
    #[must_use]
    pub fn target(&self) -> &str {
        match self.api {
            EndpointApi::ClaudeCli => self
                .command
                .as_deref()
                .unwrap_or(crate::llm_proxy::claude_cli::DEFAULT_COMMAND),
            _ => &self.base_url,
        }
    }
}

/// The APIs an endpoint may speak: those of the built-in providers of the
/// same names, and `claude-cli`, the `claude` command the gateway's user
/// signed in to (issue #382).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EndpointApi {
    Anthropic,
    Openai,
    #[serde(rename = "claude-cli")]
    ClaudeCli,
}

impl EndpointApi {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Openai => "openai",
            Self::ClaudeCli => "claude-cli",
        }
    }
}

/// `[llm.endpoints]`, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct Endpoints(pub std::collections::BTreeMap<String, Endpoint>);

impl Endpoints {
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Endpoint> {
        self.0.get(name)
    }

    /// The API a provider of `[[llm.models]]` speaks, as the name of the
    /// built-in provider that speaks it: a built-in one's own, an
    /// endpoint's, or `None` for neither.
    #[must_use]
    pub fn api_of(&self, provider: &str) -> Option<&'static str> {
        crate::llm_proxy::PROVIDERS
            .iter()
            .find(|p| **p == provider)
            .copied()
            .or_else(|| self.get(provider).map(|e| e.api.as_str()))
    }

    /// Also stores each URL in normalized form, without a trailing slash.
    fn validate(&mut self) -> anyhow::Result<()> {
        for (name, endpoint) in &mut self.0 {
            if crate::llm_proxy::is_provider(name) {
                anyhow::bail!(
                    "[llm.endpoints] {name:?} is a built-in provider: give the endpoint another \
                     name, or move the provider itself with [llm.base_url]"
                );
            }
            if !is_endpoint_name(name) {
                anyhow::bail!(
                    "[llm.endpoints] {name:?} must be a lowercase letter, then up to \
                     {MAX_ENDPOINT_NAME} lowercase letters, digits, - or _"
                );
            }
            if endpoint.api == EndpointApi::ClaudeCli {
                if !endpoint.base_url.is_empty() {
                    anyhow::bail!(
                        "[llm.endpoints] {name} runs the claude command: it takes `command` (a \
                         name on PATH or an absolute path), not base_url"
                    );
                }
                if let Some(command) = &endpoint.command
                    && !is_command(command)
                {
                    anyhow::bail!(
                        "[llm.endpoints] {name} command = {command:?} must be a command's name \
                         on PATH, such as claude, or an absolute path, without spaces"
                    );
                }
                continue;
            }
            if endpoint.command.is_some() {
                anyhow::bail!(
                    "[llm.endpoints] {name} takes base_url: `command` is for api = \"claude-cli\""
                );
            }
            let Some(normalized) = normalized_base_url(&endpoint.base_url) else {
                anyhow::bail!(
                    "[llm.endpoints] {name} base_url = {:?} must be an http(s) URL without \
                     credentials, query or fragment",
                    endpoint.base_url
                );
            };
            endpoint.base_url = normalized;
        }
        Ok(())
    }
}

/// Whether `command` names a command to run: a name of letters, digits,
/// `.`, `_` or `-`, or an absolute path of those and `/`.
fn is_command(command: &str) -> bool {
    let name_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    !command.is_empty()
        && command.len() <= 4096
        && if let Some(path) = command.strip_prefix('/') {
            !path.is_empty()
                && path
                    .split('/')
                    .all(|part| !part.is_empty() && part != ".." && part.chars().all(name_char))
        } else {
            !command.starts_with('-') && command.chars().all(name_char)
        }
}

/// Most characters of an endpoint's name after its first letter.
const MAX_ENDPOINT_NAME: usize = 31;

/// Whether `name` has the shape of an endpoint's name: a lowercase letter,
/// then lowercase letters, digits, `-` or `_`.
#[must_use]
pub fn is_endpoint_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= MAX_ENDPOINT_NAME + 1
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct SearchConfig {
    /// `auto` picks, for each agent owner, the first of `brave`, `tavily`
    /// and `exa` they have a `search:<provider>` key for, then `openrouter`
    /// with their OpenRouter LLM key, then `searxng` when `searxng_url` is
    /// set. A named provider is the only one used; `off` removes the tool.
    pub provider: String,
    /// A SearXNG instance with the JSON format enabled. No key needed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub searxng_url: Option<String>,
    /// Model the `openrouter` backend runs the search through. It only
    /// carries the query, so the cheapest model will do. Defaults to the
    /// default model when that is an OpenRouter one, else the first listed
    /// OpenRouter model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub openrouter_model: Option<String>,
    /// Results returned when the agent does not ask for a number; at most
    /// [`MAX_SEARCH_RESULTS`].
    pub max_results: u32,
    /// Searches one user's agents may run per minute, together; 0 lifts
    /// the limit.
    pub per_user_per_minute: u32,
    /// API base URL per backend (`brave`, `tavily`, `exa`) in place of the
    /// public one. `openrouter` uses `[llm.base_url]`.
    pub base_url: std::collections::BTreeMap<String, String>,
}

pub const MAX_SEARCH_RESULTS: u32 = 10;

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FetchConfig {
    /// Model that answers from the page, one of `[[llm.models]]`; a cheap
    /// one will do. Agents whose `allowed_models` exclude it, and all
    /// agents when it is unset, use their own model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Pages one user's agents may read per minute, together; 0 lifts the
    /// limit.
    pub per_user_per_minute: u32,
}

impl Default for FetchConfig {
    fn default() -> Self {
        Self {
            model: None,
            per_user_per_minute: 30,
        }
    }
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            provider: "auto".into(),
            searxng_url: None,
            openrouter_model: None,
            max_results: 5,
            per_user_per_minute: 20,
            base_url: std::collections::BTreeMap::new(),
        }
    }
}

/// `url` in normalized form without a trailing slash, or `None` unless it
/// is an http(s) URL without credentials, query or fragment.
pub(crate) fn normalized_base_url(url: &str) -> Option<String> {
    reqwest::Url::parse(url)
        .ok()
        .filter(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.has_host()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
        })
        .map(|u| u.as_str().trim_end_matches('/').to_string())
}

/// True for a plain-`http` URL to a host other than this one: whatever is
/// sent there, API keys included, crosses the network unencrypted.
#[must_use]
pub fn is_plaintext_to_another_host(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    let local = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    url.scheme() == "http" && !local
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            max_tokens_ceiling: DEFAULT_MAX_TOKENS_CEILING,
            base_url: std::collections::BTreeMap::new(),
            endpoints: Endpoints::default(),
            default_model: None,
            title_model: None,
            models: Vec::new(),
        }
    }
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            agent_dns: vec!["1.1.1.1".into(), "8.8.8.8".into(), "9.9.9.9".into()],
            agent_pool_cidr: "10.42.0.0/16".into(),
            agent_private_access: Vec::new(),
            blocked_domains: Vec::new(),
            egress_proxy_port: 913,
            default_egress: "allowlist".into(),
        }
    }
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            // Loopback by default; explicit opt-in for public exposure (spec §11
            // ClawJacked-class mitigation).
            listen: "127.0.0.1:8080".into(),
            dashboard_listen: "127.0.0.1:3000".into(),
            metrics_listen: String::new(),
            update_check: true,
            db_path: default_data_dir().join("havn.db"),
            agent_socket_path: default_data_dir().join("agent.sock"),
            workspace_root: default_data_dir().join("agents"),
            runtime_binary: None,
            init_binary: None,
            allowed_origins: default_allowed_origins(),
            reload: ReloadConfig::default(),
            trust_header: TrustHeaderConfig::default(),
            embedding: None,
            extra_mounts: Vec::new(),
            tmpfs_mounts: Vec::new(),
            seccomp: SeccompConfig::default(),
            network: NetworkConfig::default(),
            llm: LlmConfig::default(),
            workspace: WorkspaceConfig::default(),
            tasks: TasksConfig::default(),
            dreaming: crate::dreaming::Defaults::default(),
            secrets: SecretsConfig::default(),
            channel_texts: ChannelTexts::default(),
            transcription: None,
            video: None,
            images: None,
            attachments: AttachmentLimits::default(),
            search: SearchConfig::default(),
            fetch: FetchConfig::default(),
            mcp: McpConfig::default(),
            channels: std::collections::BTreeMap::new(),
            bindings: Vec::new(),
        }
    }
}

fn default_data_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".local/share/havn")
    } else {
        PathBuf::from("./havn-data")
    }
}

fn default_allowed_origins() -> Vec<String> {
    // The dashboard's development server (`apps/dashboard/server.mjs`)
    // listens on 3000 and presents WebSocket upgrades with
    // `Origin: http://127.0.0.1:3000`; the gateway's own dashboard
    // accepts its origin anyway.
    vec![
        "http://127.0.0.1:3000".into(),
        "http://localhost:3000".into(),
    ]
}

impl GatewayConfig {
    /// Resolve the runtime binary path: explicit config wins; otherwise
    /// fall back to the directory of the current `havn-gateway` binary.
    pub fn resolved_runtime_binary(&self) -> anyhow::Result<PathBuf> {
        Self::resolve_sibling_binary(self.runtime_binary.as_ref(), "havn-runtime")
    }

    /// Resolve the `havn-init` shim path. Same convention as
    /// [`Self::resolved_runtime_binary`]: explicit config wins, otherwise look
    /// next to the gateway binary.
    pub fn resolved_init_binary(&self) -> anyhow::Result<PathBuf> {
        Self::resolve_sibling_binary(self.init_binary.as_ref(), "havn-init")
    }

    fn resolve_sibling_binary(explicit: Option<&PathBuf>, name: &str) -> anyhow::Result<PathBuf> {
        if let Some(p) = explicit {
            return Ok(p.clone());
        }
        let exe = std::env::current_exe().map_err(|e| {
            anyhow::anyhow!("locating current executable to derive {name} path: {e}")
        })?;
        let dir = exe.parent().ok_or_else(|| {
            anyhow::anyhow!("current executable has no parent dir: {}", exe.display())
        })?;
        Ok(dir.join(name))
    }
}

impl GatewayConfig {
    /// Load config from `$HAVN_CONFIG` (if set) or `~/.config/havn/config.toml`.
    /// Falls back to defaults if no file is present. After parsing, applies
    /// env-var overrides (spec §1.7): `HAVN_TRUST_HEADER=1` flips
    /// `trust_header.enabled` to true.
    pub fn load() -> anyhow::Result<Self> {
        let path = match std::env::var_os("HAVN_CONFIG") {
            Some(p) => PathBuf::from(p),
            None => default_config_path(),
        };

        let mut cfg = if path.exists() {
            Self::load_from(&path)?
        } else {
            tracing::warn!(path = %path.display(), "no config file found; using defaults");
            Self::default()
        };

        if matches!(
            std::env::var("HAVN_TRUST_HEADER").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE")
        ) {
            cfg.trust_header.enabled = true;
        }
        let multi_user = cfg.trust_header.enabled;
        cfg.settle_defaults(multi_user);

        Ok(cfg)
    }

    /// Defaults that depend on the config as it is in the end, environment
    /// included: `[mcp] remote` left out is `off` with `trust_header`.
    pub fn settle_defaults(&mut self, multi_user: bool) {
        if self.mcp.remote.is_none() && multi_user {
            self.mcp.remote = Some("off".into());
        }
    }

    /// Load and parse a config file at an explicit path. Used by the hot-reload
    /// watcher (spec §8.4). Errors propagate so the watcher can roll back to
    /// the last known good snapshot.
    pub fn load_from(path: &std::path::Path) -> anyhow::Result<Self> {
        Self::from_toml(&std::fs::read_to_string(path)?)
    }

    /// The config `raw` holds, checked as [`Self::load_from`] checks a file.
    pub fn from_toml(raw: &str) -> anyhow::Result<Self> {
        let mut parsed: Self = toml::from_str(raw)?;
        parsed.validate_channel_ids()?;
        parsed.warn_channel_texts();
        if let Some(warning) = parsed.video.as_ref().and_then(crate::video::Video::clamped) {
            tracing::warn!("{warning}");
        }
        if let Some(warning) = parsed.embedding_warning() {
            tracing::warn!("{warning}");
        }
        parsed.validate_llm()?;
        if let Some(images) = &parsed.images {
            images
                .check(&parsed.llm.endpoints)
                .map_err(anyhow::Error::msg)?;
        }
        parsed.validate_search()?;
        if !matches!(
            parsed.network.default_egress.as_str(),
            "off" | "allowlist" | "all"
        ) {
            anyhow::bail!(
                "[network] default_egress = {:?} must be off, allowlist or all",
                parsed.network.default_egress
            );
        }
        let port = parsed.network.egress_proxy_port;
        let listen_port = parsed
            .listen
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok());
        if port == 0 || listen_port == Some(port) {
            anyhow::bail!(
                "[network] egress_proxy_port = {port} must be a port of its own, not 0 or the \
                 gateway's listen port"
            );
        }
        if !parsed.dashboard_listen.is_empty() {
            let dashboard = parsed
                .dashboard_listen
                .parse::<std::net::SocketAddr>()
                .ok()
                .map(|addr| addr.port());
            if dashboard.is_none() || dashboard == listen_port || dashboard == Some(port) {
                anyhow::bail!(
                    "dashboard_listen = {:?} must be an IP address and a port of its own, not \
                     listen's or [network] egress_proxy_port; \"\" serves no dashboard",
                    parsed.dashboard_listen
                );
            }
        }
        if !parsed.metrics_listen.is_empty() {
            let metrics = parsed
                .metrics_listen
                .parse::<std::net::SocketAddr>()
                .ok()
                .map(|addr| addr.port());
            let dashboard = parsed
                .dashboard_listen
                .parse::<std::net::SocketAddr>()
                .ok()
                .map(|addr| addr.port());
            if metrics.is_none()
                || metrics == listen_port
                || metrics == Some(port)
                || (metrics == dashboard && !parsed.dashboard_listen.is_empty())
            {
                anyhow::bail!(
                    "metrics_listen = {:?} must be an IP address and a port of its own, not \
                     listen's, dashboard_listen's or [network] egress_proxy_port; \"\" serves no \
                     metrics",
                    parsed.metrics_listen
                );
            }
        }
        havn_core::policy::validate_domains(
            "[network] blocked_domains",
            &parsed.network.blocked_domains,
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        match parsed.mcp.remote.as_deref() {
            None | Some("on" | "off") => {}
            Some(other) => anyhow::bail!("[mcp] remote = {other:?} must be \"on\" or \"off\""),
        }
        havn_core::policy::validate_domains("[mcp] remote_hosts", &parsed.mcp.remote_hosts)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if let Some(model) = &parsed.fetch.model
            && parsed.llm.catalog().get(model).is_none()
        {
            anyhow::bail!("[fetch] model = {model:?} is not one of [[llm.models]]");
        }
        Ok(parsed)
    }

    /// What the gateway warns of when the config sets `[embedding]`: it
    /// is ignored since search became keyword only (issue #428).
    pub fn embedding_warning(&self) -> Option<&'static str> {
        self.embedding.is_some().then_some(
            "[embedding] is no longer used and is ignored: memory, skills and past chats are \
             searched by keyword; remove it from the config",
        )
    }

    /// Also stores each `[llm.base_url]` and endpoint URL in normalized
    /// form, without a trailing slash.
    fn validate_llm(&mut self) -> anyhow::Result<()> {
        if self.llm.max_tokens_ceiling == 0 {
            anyhow::bail!("[llm] max_tokens_ceiling must be at least 1");
        }
        for (provider, url) in &mut self.llm.base_url {
            if !crate::llm_proxy::is_provider(provider) {
                anyhow::bail!("[llm.base_url] names an unknown provider {provider:?}");
            }
            let Some(normalized) = normalized_base_url(url) else {
                anyhow::bail!(
                    "[llm.base_url] {provider} = {url:?} must be an http(s) URL without \
                     credentials, query or fragment"
                );
            };
            *url = normalized;
        }
        self.llm.endpoints.validate()?;
        self.llm.catalog().validate(&self.llm.endpoints)
    }

    /// Also stores the search URLs in normalized form.
    fn validate_search(&mut self) -> anyhow::Result<()> {
        let search = &mut self.search;
        let provider = search.provider.as_str();
        if !matches!(provider, "auto" | "off")
            && crate::web_search::Backend::named(provider).is_none()
        {
            anyhow::bail!(
                "[search] provider = {provider:?} is not one of auto, off, openrouter, brave, \
                 tavily, exa, searxng"
            );
        }
        if provider == "searxng" && search.searxng_url.is_none() {
            anyhow::bail!("[search] provider = \"searxng\" needs searxng_url");
        }
        if let Some(model) = &search.openrouter_model
            && model
                .strip_prefix("openrouter:")
                .unwrap_or(model)
                .trim()
                .is_empty()
        {
            anyhow::bail!("[search] openrouter_model names no model");
        }
        if !(1..=MAX_SEARCH_RESULTS).contains(&search.max_results) {
            anyhow::bail!("[search] max_results must be between 1 and {MAX_SEARCH_RESULTS}");
        }
        if let Some(url) = &mut search.searxng_url {
            let Some(normalized) = normalized_base_url(url) else {
                anyhow::bail!(
                    "[search] searxng_url = {url:?} must be an http(s) URL without credentials, \
                     query or fragment"
                );
            };
            *url = normalized;
        }
        for (backend, url) in &mut search.base_url {
            if !matches!(backend.as_str(), "brave" | "tavily" | "exa") {
                anyhow::bail!(
                    "[search.base_url] names {backend:?}; only brave, tavily and exa take one"
                );
            }
            let Some(normalized) = normalized_base_url(url) else {
                anyhow::bail!(
                    "[search.base_url] {backend} = {url:?} must be an http(s) URL without \
                     credentials, query or fragment"
                );
            };
            *url = normalized;
        }
        Ok(())
    }

    /// Reject `|` (the `channel_id_codec` separator) in any channel
    /// name or account_id at load time. The codec is the gateway's
    /// only way to round-trip a (channel, account, sender) triple
    /// through `InboundMessage.channel_id` so the runtime can route
    /// outbound replies; a `|` in those fields would corrupt the
    /// encoded id and surface as a confusing "no binding" warning on
    /// the first message instead of a clear config error at startup
    /// (spec §3.4 / §3.5).
    fn validate_channel_ids(&self) -> anyhow::Result<()> {
        use crate::channel_id_codec::validate_channel_id_part;

        for channel_name in self.channels.keys() {
            validate_channel_id_part("channel", channel_name).map_err(|e| {
                anyhow::anyhow!("[[channels.<name>]]: invalid channel key {channel_name:?} — {e}")
            })?;
        }
        for (channel_name, entry) in &self.channels {
            for acct in &entry.accounts {
                validate_channel_id_part("account_id", &acct.id).map_err(|e| {
                    anyhow::anyhow!("[[channels.{channel_name}.accounts]] id={:?}: {e}", acct.id)
                })?;
            }
        }
        for (idx, b) in self.bindings.iter().enumerate() {
            validate_channel_id_part("channel", &b.channel)
                .map_err(|e| anyhow::anyhow!("[[bindings]][{idx}] channel={:?}: {e}", b.channel))?;
            validate_channel_id_part("account_id", &b.account_id).map_err(|e| {
                anyhow::anyhow!("[[bindings]][{idx}] account_id={:?}: {e}", b.account_id)
            })?;
        }
        Ok(())
    }

    /// Warn about `[channel_texts]` for an account the config does not
    /// declare (a typo leaves its bot with the defaults). Texts too long
    /// for a chat message are cut when sent.
    pub fn warn_channel_texts(&self) {
        for (channel, accounts) in &self.channel_texts {
            for account in accounts.keys() {
                let declared = self
                    .channels
                    .get(channel)
                    .is_some_and(|entry| entry.accounts.iter().any(|a| &a.id == account));
                if !declared {
                    tracing::warn!(
                        channel = %channel,
                        account = %account,
                        "[channel_texts] names an account not in [[channels.<channel>.accounts]]; its texts are not used"
                    );
                }
            }
        }
    }

    /// Resolve the config path the watcher should target. Mirrors the
    /// resolution `load()` does, so they stay in lockstep.
    pub fn resolved_path() -> PathBuf {
        std::env::var_os("HAVN_CONFIG").map_or_else(default_config_path, PathBuf::from)
    }
}

fn default_config_path() -> PathBuf {
    if let Some(home) = std::env::var_os("HOME") {
        PathBuf::from(home).join(".config/havn/config.toml")
    } else {
        PathBuf::from("./havn.toml")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ReloadConfig {
    pub debounce_ms: u32,
}

impl Default for ReloadConfig {
    fn default() -> Self {
        // No `mode`: hot paths apply in place, deploy-time paths are reported
        // for the operator to apply via `havn gateway restart` (spec §8.4,
        // issue #10). A legacy `[reload] mode = ...` in an existing config is
        // ignored rather than rejected.
        Self { debounce_ms: 300 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TrustHeaderConfig {
    /// `true` to accept the identity header from upstream and resolve
    /// identity against the `users` table. Required for any non-loopback
    /// listen address (spec §1.7); the gateway refuses to start
    /// otherwise. Default `false` so a fresh single-user install on
    /// loopback works out of the box.
    pub enabled: bool,
    /// CIDR allowlist (or bare IPs) of connection peers allowed to set the
    /// header. Requests from any other peer get 403. Empty means loopback
    /// only (`127.0.0.0/8`, `::1`), which fits a reverse proxy on the same
    /// host. An invalid entry stops the gateway at startup.
    pub allowed_proxies: Vec<String>,
    /// Name of the header carrying the user's identity, for example
    /// `X-Forwarded-User`, `Remote-User` or
    /// `Cf-Access-Authenticated-User-Email`.
    pub header: String,
    /// `true` lets a header value that is a canonical UUID match an internal
    /// user id before external ids are tried. Unset means `true` for the
    /// default `X-User-ID` header and `false` for any other: usernames an
    /// SSO lets users choose must never resolve to another user's id.
    pub match_user_id: Option<bool>,
}

impl Default for TrustHeaderConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            allowed_proxies: Vec::new(),
            header: "X-User-ID".into(),
            match_user_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn defaults_listen_on_loopback() {
        let cfg = GatewayConfig::default();
        assert!(
            cfg.listen.starts_with("127.0.0.1"),
            "loopback default required (§11)"
        );
    }

    #[test]
    fn empty_toml_round_trips_to_defaults() {
        let parsed: GatewayConfig = toml::from_str("").expect("parse empty");
        assert_eq!(parsed.reload.debounce_ms, 300);
        assert!(parsed.channels.is_empty());
        assert!(parsed.bindings.is_empty());
        assert_eq!(parsed.trust_header.header, "X-User-ID");
        assert_eq!(parsed.trust_header.match_user_id, None);
    }

    #[test]
    fn trust_header_name_is_configurable() {
        let parsed: GatewayConfig = toml::from_str(
            "[trust_header]\nenabled = true\nheader = \"X-Forwarded-User\"\nmatch_user_id = false",
        )
        .expect("parse");
        assert_eq!(parsed.trust_header.header, "X-Forwarded-User");
        assert_eq!(parsed.trust_header.match_user_id, Some(false));
        assert!(parsed.trust_header.allowed_proxies.is_empty());
    }

    #[test]
    fn legacy_dead_config_blocks_are_ignored_not_rejected() {
        // `[reload] mode` (removed in #10) and the whole `[defaults]` block
        // (removed in #18 — it was never consumed) must keep parsing in an
        // existing config rather than fail to load.
        let parsed: GatewayConfig = toml::from_str(
            "[reload]\nmode = \"hybrid\"\ndebounce_ms = 500\n\n[defaults]\nmodel = \"x\"\nmemory_mb = 999",
        )
        .expect("legacy dead config blocks should be ignored");
        assert_eq!(parsed.reload.debounce_ms, 500);
    }

    #[test]
    fn inactive_grant_reason_flags_missing_and_open_accounts() {
        let cfg: GatewayConfig = toml::from_str(
            r#"
            [[channels.telegram.accounts]]
            id = "team-bot"
            adapter_token_ref = "secret:channel:telegram:team-bot"

            [[channels.telegram.accounts]]
            id = "public-bot"
            adapter_token_ref = "secret:channel:telegram:public-bot"
            dm_policy = "open"
        "#,
        )
        .expect("parse");
        assert_eq!(
            inactive_grant_reason(&cfg.channels, "telegram", "team-bot"),
            None
        );
        assert!(inactive_grant_reason(&cfg.channels, "telegram", "public-bot").is_some());
        assert!(inactive_grant_reason(&cfg.channels, "telegram", "gone-bot").is_some());
        assert!(inactive_grant_reason(&cfg.channels, "slack", "team-bot").is_some());
    }

    #[test]
    fn channel_accounts_parse_from_toml_array_of_tables() {
        // Spec §3.4 — operator-facing config shape.
        let s = r#"
            [[channels.telegram.accounts]]
            id = "alice-tg-bot"
            adapter_token_ref = "secret:channel:telegram:alice-tg-bot"
            dm_policy = "allowlist"
            allow_from = ["tg:123456789"]

            [[channels.telegram.accounts]]
            id = "team-help-bot"
            adapter_token_ref = "secret:channel:telegram:team-help-bot"
            dm_policy = "open"

            [[channels.slack.accounts]]
            id = "sales-bot"
            adapter_token_ref = "secret:channel:slack:sales-bot"
        "#;
        let cfg: GatewayConfig = toml::from_str(s).expect("parse");
        assert_eq!(cfg.channels.len(), 2);
        let tg = cfg.channels.get("telegram").expect("telegram entry");
        assert_eq!(tg.accounts.len(), 2);
        assert_eq!(tg.accounts[0].id, "alice-tg-bot");
        assert_eq!(tg.accounts[0].dm_policy, DmPolicy::Allowlist);
        assert_eq!(tg.accounts[0].allow_from, vec!["tg:123456789"]);
        assert_eq!(tg.accounts[1].dm_policy, DmPolicy::Open);
        // Default dm_policy is allowlist when omitted (deny-all safe default).
        let slack = cfg.channels.get("slack").expect("slack entry");
        assert_eq!(slack.accounts[0].dm_policy, DmPolicy::Allowlist);
    }

    #[test]
    fn bindings_parse_as_top_level_array() {
        // Spec §3.5 — bindings live at the top level (not nested per
        // channel) so cross-channel agents read naturally.
        let s = r#"
            [[bindings]]
            agent_id = "019def5c-c91a-74e1-9389-a41ac23d3e2c"
            channel = "telegram"
            account_id = "alice-tg-bot"

            [[bindings]]
            agent_id = "019def5c-c91a-74e1-9389-a41ac23d3e2c"
            channel = "whatsapp"
            account_id = "alice-wa-account"
        "#;
        let cfg: GatewayConfig = toml::from_str(s).expect("parse");
        assert_eq!(cfg.bindings.len(), 2);
        assert_eq!(cfg.bindings[0].agent_id, cfg.bindings[1].agent_id);
        assert_eq!(cfg.bindings[0].channel, "telegram");
        assert_eq!(cfg.bindings[1].channel, "whatsapp");
    }

    #[test]
    fn dangling_binding_to_unknown_channel_flagged() {
        let mut cfg = GatewayConfig::default();
        cfg.bindings.push(ChannelBindingConfig {
            agent_id: "a1".into(),
            channel: "telegram".into(),
            account_id: "x".into(),
        });
        let dangling = dangling_bindings(&cfg);
        assert_eq!(dangling.len(), 1);
        assert_eq!(dangling[0].reason, DanglingReason::UnknownChannel);
    }

    #[test]
    fn dangling_binding_to_unknown_account_flagged() {
        let mut cfg = GatewayConfig::default();
        cfg.channels.insert(
            "telegram".into(),
            ChannelEntry {
                accounts: vec![ChannelAccount {
                    id: "alice-tg-bot".into(),
                    adapter_token_ref: "secret:channel:telegram:alice-tg-bot".into(),
                    dm_policy: DmPolicy::Allowlist,
                    allow_from: Vec::new(),
                    admins: Vec::new(),
                    bot_username: None,
                    group_policy: crate::config::GroupPolicy::Off,
                    allow_groups: Vec::new(),
                }],
            },
        );
        cfg.bindings.push(ChannelBindingConfig {
            agent_id: "a1".into(),
            channel: "telegram".into(),
            account_id: "bob-tg-bot".into(), // not in accounts list
        });
        let dangling = dangling_bindings(&cfg);
        assert_eq!(dangling.len(), 1);
        assert_eq!(dangling[0].reason, DanglingReason::UnknownAccount);
    }

    #[test]
    fn fully_resolved_binding_passes_validation() {
        let mut cfg = GatewayConfig::default();
        cfg.channels.insert(
            "telegram".into(),
            ChannelEntry {
                accounts: vec![ChannelAccount {
                    id: "alice-tg-bot".into(),
                    adapter_token_ref: "secret:channel:telegram:alice-tg-bot".into(),
                    dm_policy: DmPolicy::Allowlist,
                    allow_from: Vec::new(),
                    admins: Vec::new(),
                    bot_username: None,
                    group_policy: crate::config::GroupPolicy::Off,
                    allow_groups: Vec::new(),
                }],
            },
        );
        cfg.bindings.push(ChannelBindingConfig {
            agent_id: "a1".into(),
            channel: "telegram".into(),
            account_id: "alice-tg-bot".into(),
        });
        assert!(dangling_bindings(&cfg).is_empty());
    }

    #[test]
    fn unknown_dm_policy_value_rejected() {
        // Typo guard — operator pasting `dm_policy = "alowlist"` should
        // fail config parse, not silently default to allowlist.
        let s = r#"
            [[channels.telegram.accounts]]
            id = "x"
            adapter_token_ref = "secret:channel:telegram:x"
            dm_policy = "alowlist"
        "#;
        let r: Result<GatewayConfig, _> = toml::from_str(s);
        assert!(r.is_err(), "typo should not silently parse");
    }

    #[test]
    fn owner_only_dm_policy_no_longer_parses() {
        // OwnerOnly removed — it required a sender→User identity map
        // that doesn't exist. Keeping an unimplementable variant in
        // config is a lie; operator must switch to allowlist or open.
        let s = r#"
            [[channels.telegram.accounts]]
            id = "x"
            adapter_token_ref = "secret:channel:telegram:x"
            dm_policy = "owner_only"
        "#;
        let r: Result<GatewayConfig, _> = toml::from_str(s);
        assert!(r.is_err(), "owner_only should not parse (removed)");
    }

    fn media_version(path: &std::path::Path) -> anyhow::Result<String> {
        read_media(path).map(|(_, version)| version)
    }

    #[test]
    fn a_media_section_is_written_whole_over_what_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let before = "# mine\nlisten = \"127.0.0.1:8080\"\n\n[images]\n# the good one\n\
                      model = \"openai:x\" # kept\nper_day = 5 # a day\n\n[dreaming]\nidle_minutes = 60\n";
        std::fs::write(&path, before).unwrap();
        let version = media_version(&path).unwrap();
        let table = |text: &str| Some(toml::from_str::<toml::Table>(text).unwrap());
        let write = |name: &str, set, version: &str| write_media(&path, name, set, version);

        let config = write(
            "images",
            table("model = \"openai:x\"\nper_day = 9"),
            &version,
        );
        assert_eq!(config.unwrap().unwrap().images.unwrap().per_day, 9);
        let now = std::fs::read_to_string(&path).unwrap();
        assert_eq!(now, before.replace("per_day = 5 #", "per_day = 9 #"));
        // Read before that: nothing is written.
        assert!(write("images", None, &version).unwrap().is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), now);

        let version = media_version(&path).unwrap();
        for wrong in ["model = \"anthropic:x\"", "model = \"openai:x\"\nsize = 1"] {
            let e = write("images", table(wrong), &version).unwrap_err();
            assert!(e.is::<crate::model_catalog::Unloadable>(), "{e}");
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), now);
        let set = table("kind = \"endpoint\"\nmodel = \"w\"");
        let config = write("transcription", set, &version).unwrap().unwrap();
        assert!(config.transcription.is_some() && config.images.is_some());
        let version = media_version(&path).unwrap();
        let config = write("images", None, &version).unwrap().unwrap();
        assert!(config.images.is_none() && config.transcription.is_some());
        let now = std::fs::read_to_string(&path).unwrap();
        assert!(now.starts_with("# mine\n") && now.contains("idle_minutes = 60"));
        // What is written above the one taken out stays, the file's first
        // lines too.
        std::fs::write(
            &path,
            "# of the file\n\n[video]\nkind = \"model\"\nmodel = \"openrouter:a/b\"\n\n\
             # of dreams\n[dreaming]\nidle_minutes = 60\n",
        )
        .unwrap();
        let version = media_version(&path).unwrap();
        write_media(&path, "video", None, &version)
            .unwrap()
            .unwrap();
        let now = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            now,
            "# of the file\n\n\n# of dreams\n[dreaming]\nidle_minutes = 60\n"
        );
        // Also over what is not a table of its own at the top.
        for next in [
            "[[bindings]]\nagent_id = \"019def5c-c91a-74e1-9389-a41ac23d3e2c\"\n\
             channel = \"telegram\"\naccount_id = \"a\"\n",
            "[[llm.models]]\nid = \"openai:a\"\n\n[[llm.models]]\nid = \"openai:b\"\n",
            "[llm.base_url]\nopenrouter = \"http://127.0.0.1:1/v1\"\n",
        ] {
            let rest = format!("{next}\n[dreaming]\nidle_minutes = 60\n");
            let video = "[video]\nkind = \"model\"\nmodel = \"openrouter:a/b\"\n";
            std::fs::write(&path, format!("# of the file\n\n{video}\n{rest}")).unwrap();
            let version = media_version(&path).unwrap();
            write_media(&path, "video", None, &version)
                .unwrap()
                .unwrap();
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                format!("# of the file\n\n\n{rest}")
            );
        }
        // Where there is no file yet.
        let path = dir.path().join("none.toml");
        let version = media_version(&path).unwrap();
        let set = table("kind = \"model\"\nmodel = \"openrouter:a/b\"");
        assert!(
            write_media(&path, "video", set, &version)
                .unwrap()
                .is_some()
        );
    }

    fn write_tmp_config(body: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "havn-gateway-config-test-{}.toml",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::write(&p, body).expect("write tmp config");
        p
    }

    #[test]
    fn load_from_rejects_pipe_in_channel_name() {
        // `|` is the channel_id_codec separator (channel_id_codec.rs).
        // A misconfigured TOML with `|` in a channel key would corrupt
        // the encoded channel_id and surface as a confusing "no
        // binding" warning at first message. Fail at load instead.
        let p = write_tmp_config(
            r#"
            [[channels."tele|gram".accounts]]
            id = "alice"
            adapter_token_ref = "secret:channel:telegram:alice"
            "#,
        );
        let r = GatewayConfig::load_from(&p);
        assert!(r.is_err(), "expected rejection of pipe in channel key");
        let msg = format!("{:#}", r.unwrap_err());
        assert!(
            msg.contains("tele|gram"),
            "msg should name the bad value: {msg}"
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn load_from_rejects_pipe_in_account_id() {
        let p = write_tmp_config(
            r#"
            [[channels.telegram.accounts]]
            id = "alice|bot"
            adapter_token_ref = "secret:channel:telegram:alice"
            "#,
        );
        let r = GatewayConfig::load_from(&p);
        assert!(r.is_err());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn load_from_rejects_pipe_in_binding_fields() {
        let p = write_tmp_config(
            r#"
            [[bindings]]
            agent_id = "019def5c-c91a-74e1-9389-a41ac23d3e2c"
            channel = "telegram"
            account_id = "alice|bad"
            "#,
        );
        let r = GatewayConfig::load_from(&p);
        assert!(r.is_err());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn load_from_accepts_well_formed_config() {
        let p = write_tmp_config(
            r#"
            [[channels.telegram.accounts]]
            id = "alice-tg-bot"
            adapter_token_ref = "secret:channel:telegram:alice-tg-bot"

            [[bindings]]
            agent_id = "019def5c-c91a-74e1-9389-a41ac23d3e2c"
            channel = "telegram"
            account_id = "alice-tg-bot"
            "#,
        );
        let r = GatewayConfig::load_from(&p);
        assert!(r.is_ok(), "well-formed config should load: {:?}", r.err());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn an_embedding_section_loads_with_a_warning() {
        let cfg = GatewayConfig::from_toml(
            "[embedding]\nprovider = \"openai\"\n\n[embedding.openai]\n\
             model = \"text-embedding-3-small\"\napi_key_env = \"OPENAI_API_KEY\"\n",
        )
        .expect("an old config with [embedding] still loads");
        let warning = cfg.embedding_warning().expect("a warning");
        assert!(warning.contains("[embedding]"), "{warning}");
        assert!(GatewayConfig::default().embedding_warning().is_none());
        assert!(
            GatewayConfig::from_toml("")
                .expect("load")
                .embedding_warning()
                .is_none()
        );
    }

    #[test]
    fn llm_max_tokens_ceiling_defaults_and_must_be_positive() {
        assert_eq!(
            GatewayConfig::default().llm.max_tokens_ceiling,
            DEFAULT_MAX_TOKENS_CEILING
        );
        let p = write_tmp_config("[llm]\nmax_tokens_ceiling = 16000\n");
        let cfg = GatewayConfig::load_from(&p).expect("load");
        assert_eq!(cfg.llm.max_tokens_ceiling, 16_000);
        let _ = std::fs::remove_file(&p);
        let p = write_tmp_config("[llm]\nmax_tokens_ceiling = 0\n");
        let msg = format!(
            "{:#}",
            GatewayConfig::load_from(&p).expect_err("zero rejected")
        );
        assert!(msg.contains("max_tokens_ceiling"), "{msg}");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn llm_base_url_must_name_a_provider_and_be_a_plain_url() {
        let p = write_tmp_config("[llm.base_url]\nanthropic = \"http://127.0.0.1:9000\"\n");
        let cfg = GatewayConfig::load_from(&p).expect("load");
        assert_eq!(
            cfg.llm.base_url.get("anthropic").map(String::as_str),
            Some("http://127.0.0.1:9000")
        );
        let _ = std::fs::remove_file(&p);
        for bad in [
            "[llm.base_url]\nacme = \"https://llm.example\"\n",
            "[llm.base_url]\nopenai = \"ftp://llm.example\"\n",
            "[llm.base_url]\nopenai = \"https://user:pw@llm.example\"\n",
            "[llm.base_url]\ngemini = \"https://llm.example/v1?key=x\"\n",
            "[llm.base_url]\nopenrouter = \"not a url\"\n",
        ] {
            let p = write_tmp_config(bad);
            let msg = format!("{:#}", GatewayConfig::load_from(&p).expect_err(bad));
            assert!(msg.contains("[llm.base_url]"), "{msg}");
            let _ = std::fs::remove_file(&p);
        }
        let p = write_tmp_config("[llm.base_url]\nopenai = \"https://llm.example/v1/\"\n");
        let cfg = GatewayConfig::load_from(&p).expect("load");
        assert_eq!(
            cfg.llm.base_url.get("openai").map(String::as_str),
            Some("https://llm.example/v1"),
            "stored without the trailing slash"
        );
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn llm_endpoints_are_named_apart_from_the_providers_with_plain_urls() {
        let p = write_tmp_config(
            "[llm.endpoints.ollama]\napi = \"openai\"\nbase_url = \"http://127.0.0.1:11434/v1/\"\n\n\
             [llm.endpoints.lan-claude_2]\napi = \"anthropic\"\nbase_url = \"https://llm.lan\"\n\n\
             [[llm.models]]\nid = \"ollama:qwen3\"\n",
        );
        let cfg = GatewayConfig::load_from(&p).expect("load");
        let ollama = cfg.llm.endpoints.get("ollama").expect("ollama");
        assert_eq!(ollama.api, EndpointApi::Openai);
        assert_eq!(
            ollama.base_url, "http://127.0.0.1:11434/v1",
            "stored without the trailing slash"
        );
        let api = |p: &str| cfg.llm.endpoints.api_of(p);
        assert_eq!(api("lan-claude_2"), Some("anthropic"));
        assert_eq!(api("ollama"), Some("openai"));
        assert_eq!(api("openrouter"), Some("openrouter"));
        assert_eq!(api("nobody"), None);
        let _ = std::fs::remove_file(&p);

        let endpoint = |name: &str, url: &str| {
            format!("[llm.endpoints.{name}]\napi = \"openai\"\nbase_url = \"{url}\"\n")
        };
        for bad in [
            endpoint("openai", "http://127.0.0.1:9000"),
            endpoint("anthropic", "http://127.0.0.1:9000"),
            endpoint("openrouter", "http://127.0.0.1:9000"),
            endpoint("gemini", "http://127.0.0.1:9000"),
            endpoint("Ollama", "http://127.0.0.1:9000"),
            endpoint("9b", "http://127.0.0.1:9000"),
            endpoint("\"a:b\"", "http://127.0.0.1:9000"),
            endpoint("\"my endpoint\"", "http://127.0.0.1:9000"),
            endpoint(&"x".repeat(33), "http://127.0.0.1:9000"),
            endpoint("ollama", "ftp://127.0.0.1:9000"),
            endpoint("ollama", "http://user:pw@127.0.0.1:9000"),
            endpoint("ollama", "http://127.0.0.1:9000/v1?key=x"),
            endpoint("ollama", "not a url"),
        ] {
            let p = write_tmp_config(&bad);
            let msg = format!("{:#}", GatewayConfig::load_from(&p).expect_err(&bad));
            assert!(msg.contains("[llm.endpoints]"), "{msg}");
            let _ = std::fs::remove_file(&p);
        }
        assert!(is_endpoint_name(&"x".repeat(32)));
        for bad in [
            "[llm.endpoints.ollama]\napi = \"gemini\"\nbase_url = \"http://127.0.0.1:9000\"\n",
            "[llm.endpoints.ollama]\napi = \"openai\"\n",
            "[llm.endpoints.ollama]\napi = \"openai\"\nbase_url = \"http://127.0.0.1:9000\"\nkey = \"k\"\n",
            // A model of an endpoint that is not there.
            "[[llm.models]]\nid = \"ollama:qwen3\"\n",
        ] {
            let p = write_tmp_config(bad);
            assert!(GatewayConfig::load_from(&p).is_err(), "{bad}");
            let _ = std::fs::remove_file(&p);
        }
    }

    #[test]
    fn a_claude_cli_endpoint_runs_a_command_not_a_url() {
        let p = write_tmp_config(
            "[llm.endpoints.claude]\napi = \"claude-cli\"\n\n\
             [llm.endpoints.max]\napi = \"claude-cli\"\ncommand = \"/home/me/.local/bin/claude\"\n\n\
             [[llm.models]]\nid = \"claude:sonnet\"\n",
        );
        let cfg = GatewayConfig::load_from(&p).expect("load");
        let claude = cfg.llm.endpoints.get("claude").expect("claude");
        assert_eq!(claude.api, EndpointApi::ClaudeCli);
        assert_eq!(claude.target(), "claude");
        assert_eq!(
            cfg.llm.endpoints.get("max").expect("max").target(),
            "/home/me/.local/bin/claude"
        );
        assert_eq!(cfg.llm.endpoints.api_of("claude"), Some("claude-cli"));
        let _ = std::fs::remove_file(&p);

        for bad in [
            "[llm.endpoints.claude]\napi = \"claude-cli\"\nbase_url = \"http://127.0.0.1:9000\"\n",
            "[llm.endpoints.claude]\napi = \"claude-cli\"\ncommand = \"claude --bare\"\n",
            "[llm.endpoints.claude]\napi = \"claude-cli\"\ncommand = \"-p\"\n",
            "[llm.endpoints.claude]\napi = \"claude-cli\"\ncommand = \"bin/claude\"\n",
            "[llm.endpoints.claude]\napi = \"claude-cli\"\ncommand = \"/opt/../claude\"\n",
            "[llm.endpoints.claude]\napi = \"claude-cli\"\ncommand = \"\"\n",
            "[llm.endpoints.ollama]\napi = \"openai\"\nbase_url = \"http://127.0.0.1:9000\"\ncommand = \"claude\"\n",
        ] {
            let p = write_tmp_config(bad);
            let msg = format!("{:#}", GatewayConfig::load_from(&p).expect_err(bad));
            assert!(msg.contains("[llm.endpoints]"), "{msg}");
            let _ = std::fs::remove_file(&p);
        }

        // Its models are names `claude --model` takes, thought by effort.
        for bad in [
            "[[llm.models]]\nid = \"claude:--bare\"\n",
            "[[llm.models]]\nid = \"claude:sonnet\"\nthinking = { style = \"toggle\" }\n",
        ] {
            let p = write_tmp_config(&format!(
                "[llm.endpoints.claude]\napi = \"claude-cli\"\n\n{bad}"
            ));
            let msg = format!("{:#}", GatewayConfig::load_from(&p).expect_err(bad));
            assert!(msg.contains("claude-cli model"), "{msg}");
            let _ = std::fs::remove_file(&p);
        }
    }

    #[test]
    fn search_config_is_checked_and_normalized() {
        let defaults = GatewayConfig::default().search;
        assert_eq!(defaults.provider, "auto");
        assert_eq!(defaults.max_results, 5);
        let p = write_tmp_config(
            "[search]\nprovider = \"searxng\"\nsearxng_url = \"http://127.0.0.1:8888/\"\n\
             [search.base_url]\nbrave = \"https://search.example/\"\n",
        );
        let cfg = GatewayConfig::load_from(&p).expect("load");
        assert_eq!(
            cfg.search.searxng_url.as_deref(),
            Some("http://127.0.0.1:8888")
        );
        assert_eq!(
            cfg.search.base_url.get("brave").map(String::as_str),
            Some("https://search.example")
        );
        let _ = std::fs::remove_file(&p);
        for bad in [
            "[search]\nprovider = \"google\"\n",
            "[search]\nprovider = \"searxng\"\n",
            "[search]\nmax_results = 0\n",
            "[search]\nopenrouter_model = \"openrouter:\"\n",
            "[search]\nmax_results = 11\n",
            "[search]\nsearxng_url = \"ftp://searx.example\"\n",
            "[search.base_url]\nopenrouter = \"https://openrouter.example\"\n",
            "[search.base_url]\nexa = \"https://user:pw@exa.example\"\n",
        ] {
            let p = write_tmp_config(bad);
            let msg = format!("{:#}", GatewayConfig::load_from(&p).expect_err(bad));
            assert!(msg.contains("[search"), "{msg}");
            let _ = std::fs::remove_file(&p);
        }
    }

    #[test]
    fn plaintext_base_urls_to_other_hosts_are_flagged() {
        for remote in [
            "http://llm.example",
            "http://10.0.0.5:8000/v1",
            "http://[2001:db8::1]",
        ] {
            assert!(is_plaintext_to_another_host(remote), "{remote}");
        }
        for local in [
            "https://llm.example",
            "http://127.0.0.1:9000",
            "http://127.1.2.3",
            "http://[::1]:9000",
            "http://localhost:9000",
            "http://LOCALHOST",
        ] {
            assert!(!is_plaintext_to_another_host(local), "{local}");
        }
    }

    #[test]
    fn a_bot_s_policies_are_written_to_config_toml_keeping_the_rest() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "# mine\n[channels.telegram]\n[[channels.telegram.accounts]]\nid = \"other\"\nadapter_token_ref = \"secret:channel:telegram:other\"\n\n[[channels.telegram.accounts]]\nid = \"bot\" # the team's\nadapter_token_ref = \"secret:channel:telegram:bot\"\ndm_policy = \"allowlist\"\n",
        )
        .expect("write");
        write_account_policy(&path, "telegram", "bot", None, Some(GroupPolicy::Allowlist))
            .expect("groups");
        write_account_policy(&path, "telegram", "bot", Some(DmPolicy::Open), None).expect("dm");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(
            text.contains("# mine") && text.contains("# the team's"),
            "{text}"
        );
        let parsed: GatewayConfig = toml::from_str(&text).expect("parse");
        let accounts = &parsed.channels["telegram"].accounts;
        assert_eq!(
            accounts[0].group_policy,
            GroupPolicy::Off,
            "the other account is as it was"
        );
        assert_eq!(accounts[1].group_policy, GroupPolicy::Allowlist);
        assert_eq!(accounts[1].dm_policy, DmPolicy::Open);
        assert!(
            write_account_policy(&path, "telegram", "gone", Some(DmPolicy::Open), None).is_err()
        );
        assert!(write_account_policy(&path, "slack", "bot", Some(DmPolicy::Open), None).is_err());

        // A comment after a value stays with it.
        std::fs::write(
            &path,
            "[[channels.telegram.accounts]]\nid = \"bot\"\nadapter_token_ref = \"secret:channel:telegram:bot\"\ndm_policy = \"allowlist\" # only us\n",
        )
        .expect("write");
        write_account_policy(&path, "telegram", "bot", Some(DmPolicy::Open), None).expect("dm");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("dm_policy = \"open\" # only us"), "{text}");

        // A file the gateway could not load is left as it is.
        let broken = "[llm]\nmax_tokens_ceiling = 0\n[[channels.telegram.accounts]]\nid = \"bot\"\nadapter_token_ref = \"secret:channel:telegram:bot\"\n";
        std::fs::write(&path, broken).expect("write");
        assert!(GatewayConfig::load_from(&path).is_err());
        assert!(
            write_account_policy(&path, "telegram", "bot", Some(DmPolicy::Open), None).is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).expect("read"), broken);
    }

    #[test]
    fn a_reload_takes_who_may_reach_an_account_and_leaves_the_accounts_as_they_run() {
        let account = |id: &str, token: &str| ChannelAccount {
            id: id.into(),
            adapter_token_ref: token.into(),
            dm_policy: DmPolicy::Allowlist,
            allow_from: Vec::new(),
            admins: Vec::new(),
            bot_username: None,
            group_policy: GroupPolicy::Off,
            allow_groups: Vec::new(),
        };
        let mut running = std::collections::BTreeMap::new();
        running.insert(
            "telegram".to_string(),
            ChannelEntry {
                accounts: vec![
                    account("a", "secret:a"),
                    account("b", "secret:b"),
                    account("c", "secret:c"),
                ],
            },
        );
        let mut new = running.clone();
        let accounts = &mut new.get_mut("telegram").expect("telegram").accounts;
        accounts[0].group_policy = GroupPolicy::Open;
        accounts[0].allow_from = vec!["tg:1".into()];
        accounts[1].adapter_token_ref = "secret:b2".into();
        accounts[1].dm_policy = DmPolicy::Open;
        accounts.remove(2);
        accounts.push(account("d", "secret:d"));
        let (merged, waiting) = with_policies_of(&running, &new);
        let merged = &merged["telegram"].accounts;
        assert_eq!(merged.len(), 3, "none added or dropped");
        assert_eq!(merged[0].group_policy, GroupPolicy::Open);
        assert_eq!(merged[0].allow_from, vec!["tg:1".to_string()]);
        assert_eq!(
            merged[1].adapter_token_ref, "secret:b",
            "the session's token stays"
        );
        assert_eq!(
            merged[1].dm_policy,
            DmPolicy::Open,
            "who may reach it does not wait"
        );
        assert_eq!(merged[2].id, "c");
        assert_eq!(waiting, vec!["telegram/b", "telegram/c", "telegram/d"]);
    }

    #[test]
    fn metrics_listen_is_off_by_default_and_needs_a_port_of_its_own() {
        assert!(
            GatewayConfig::from_toml("")
                .expect("empty")
                .metrics_listen
                .is_empty()
        );
        let with = |value: &str| {
            GatewayConfig::from_toml(&format!(
                "listen = \"127.0.0.1:8080\"
dashboard_listen = \"127.0.0.1:3000\"
metrics_listen = \"{value}\"
"
            ))
        };
        assert!(with("127.0.0.1:9464").is_ok());
        assert!(with("127.0.0.1:8080").is_err(), "listen's port");
        assert!(with("127.0.0.1:3000").is_err(), "dashboard_listen's port");
        assert!(with("not an address").is_err());
    }

    #[test]
    fn the_operator_allows_remote_mcp_servers_or_some_hosts() {
        let any = GatewayConfig::from_toml("").expect("default");
        assert!(any.mcp.allows("mcp.notion.com", true));
        // With trust_header every member could send the gateway's own OAuth
        // requests anywhere: off unless the operator turns it on.
        let mut multi =
            GatewayConfig::from_toml("[trust_header]\nenabled = true\n").expect("multi");
        multi.settle_defaults(multi.trust_header.enabled);
        assert!(!multi.mcp.allows("mcp.notion.com", true));
        // HAVN_TRUST_HEADER turns it on after the file, or without one.
        let mut env = GatewayConfig::default();
        env.trust_header.enabled = true;
        env.settle_defaults(true);
        assert!(!env.mcp.allows("mcp.notion.com", true));
        let mut single = GatewayConfig::default();
        single.settle_defaults(false);
        assert!(single.mcp.allows("mcp.notion.com", true));
        let multi_on =
            GatewayConfig::from_toml("[trust_header]\nenabled = true\n[mcp]\nremote = \"on\"\n")
                .expect("multi on");
        assert!(multi_on.mcp.allows("mcp.notion.com", true));
        let off = GatewayConfig::from_toml("[mcp]\nremote = \"off\"\n").expect("off");
        assert!(!off.mcp.allows("mcp.notion.com", true));
        assert!(off.mcp.refusal("mcp.notion.com", true).is_some());
        let some =
            GatewayConfig::from_toml("[mcp]\nremote_hosts = [\"notion.com\"]\n").expect("hosts");
        assert!(some.mcp.allows("mcp.notion.com", true));
        assert!(!some.mcp.allows("mcp.linear.app", true));
        assert!(
            some.mcp
                .refusal("mcp.linear.app", true)
                .is_some_and(|w| w.contains("remote_hosts"))
        );
        assert!(GatewayConfig::from_toml("[mcp]\nremote = \"yes\"\n").is_err());
        assert!(GatewayConfig::from_toml("[mcp]\nremote_hosts = [\"com\"]\n").is_err());
    }
}
