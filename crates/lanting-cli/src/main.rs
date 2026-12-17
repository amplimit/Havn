//! lanting — single-binary CLI for setup, single-user mode, and management.
//!
//! Talks to a running gateway over the management REST API for the
//! mutating subcommands (`agent`, `credential`); the `setup` and `start`
//! subcommands work locally without a running gateway.
//!
//! Override the gateway URL via `LANTING_GATEWAY`; override the gateway
//! binary path (used by `lanting start`) via `LANTING_GATEWAY_BIN`.

#![allow(clippy::print_stdout, reason = "CLI legitimately writes to stdout")]

mod agent;
mod api;
#[cfg(unix)]
mod backup;
mod channel_access;
mod credential;
mod doctor;
mod gateway;
mod login;
mod logs;
mod model;
#[cfg(target_os = "linux")]
mod nested_ns;
mod paths;
mod role;
mod setup;
mod start;
mod status;
mod team;
#[cfg(unix)]
mod update;
mod user;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "lanting",
    version,
    about = "lanting — multi-tenant autonomous agent platform"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Initial setup: write config, prepare data directories.
    Setup {
        /// Don't prompt; accept all defaults. Use in CI / install scripts.
        #[arg(long)]
        non_interactive: bool,
    },
    /// Launch the gateway in foreground (replaces the CLI process via `exec` on Unix).
    /// Deprecated alias for `gateway start` — kept so existing scripts keep working.
    Start,
    /// Gateway lifecycle: start / stop / restart / status.
    Gateway {
        #[command(subcommand)]
        action: GatewayAction,
    },
    /// One-page system status: gateway, agents, credentials.
    Status,
    /// Tail the gateway log file (only populated when started with `gateway start --detach`).
    Logs {
        /// Number of trailing lines to print before following.
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
        /// Stream new lines as they're written, like `tail -F`.
        #[arg(short, long)]
        follow: bool,
    },
    /// Diagnostic checklist: env, binaries, cgroup, DB, gateway reachability.
    Doctor,
    /// Install the latest release of Lanting (or `--version`) over this one,
    /// and restart the gateway on it; the old binaries are put back when it
    /// does not start. Then the same for each channel adapter on this
    /// machine, from its own latest release. Needs root.
    Update {
        /// The gateway's release to install, such as v0.2.9.
        #[arg(long)]
        version: Option<String>,
        /// Only say which newer releases are out.
        #[arg(long)]
        check: bool,
        /// Update only the gateway, not the channel adapters.
        #[arg(long, value_name = "COMPONENT", value_parser = ["gateway"])]
        only: Option<String>,
        /// Do not back up first (by default a backup is written to the home
        /// directory, as `lanting backup` writes one).
        #[arg(long)]
        no_backup: bool,
        /// Let `--version` name a release older than the gateway's.
        #[arg(long)]
        allow_downgrade: bool,
    },
    /// Back up the gateway's and agents' databases, the agents' directories
    /// and config.toml to one archive; the gateway may keep running.
    Backup {
        /// The archive to write (default: `lanting-backup-<time>.tar.gz` here).
        #[arg(short, long)]
        output: Option<std::path::PathBuf>,
    },
    /// Restore a backup onto this host. The gateway must be stopped; start
    /// it afterwards with the same LANTING_AGE_KEY.
    Restore {
        archive: std::path::PathBuf,
        /// Move an existing installation aside (`.pre-restore-<time>`) first.
        #[arg(long)]
        force: bool,
    },
    /// Manage agents through the gateway's management API.
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },
    /// Manage LLM provider credentials through the gateway's management API.
    Credential {
        #[command(subcommand)]
        action: CredentialAction,
    },
    /// The models agents may use (`[[llm.models]]` in the gateway's
    /// config.toml, which the gateway rewrites).
    Model {
        #[command(subcommand)]
        action: ModelAction,
    },
    /// Provision lanting users. Operator pre-populates the
    /// users table with the identities the upstream proxy will emit
    /// (internal UUID or external id); any header value that doesn't
    /// match an existing user gets 403.
    /// CLI talks directly to the gateway DB — does not require the
    /// gateway to be running, and bypasses the normal auth path.
    User {
        #[command(subcommand)]
        action: UserAction,
    },
    /// The dashboard's own login: a name and a password for each user
    /// (`lanting user invite` adds one). Off by default, and not with
    /// `trust_header`. Same direct-DB approach as `user`.
    Login {
        #[command(subcommand)]
        action: LoginAction,
    },
    /// Manage teams. Same direct-DB approach as `user`.
    Team {
        #[command(subcommand)]
        action: TeamAction,
    },
    /// Manage roles within a team. Policies are
    /// JSON files passed via path; operators version their dotfiles.
    Role {
        #[command(subcommand)]
        action: RoleAction,
    },
    /// One-time invite codes that admit a sender to a channel account's
    /// DMs (`dm_policy = "allowlist"`). Same direct-DB approach as `user`.
    Invite {
        #[command(subcommand)]
        action: InviteAction,
    },
    /// Senders admitted to channel accounts, by config `allow_from` or invite.
    Access {
        #[command(subcommand)]
        action: AccessAction,
    },
}

#[derive(Debug, Subcommand)]
enum InviteAction {
    /// Create an invite and print its code once.
    Create {
        /// Channel id, as in `[[channels.<channel>.accounts]]` (e.g. `telegram`).
        #[arg(long)]
        channel: String,
        /// Account id within that channel.
        #[arg(long)]
        account: String,
        /// Lifetime of the unused code: a number with s, m, h or d (max 30d).
        #[arg(long, default_value = "24h", value_parser = channel_access::parse_ttl)]
        expires: chrono::Duration,
    },
    /// List invites with their status. Codes are never shown again.
    List {
        #[arg(long)]
        channel: Option<String>,
        #[arg(long)]
        account: Option<String>,
    },
    /// Revoke an unused invite.
    Revoke {
        /// Invite id (UUID) from `invite list`.
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum AccessAction {
    /// End a sender's link to a Lanting account, with the access the user's
    /// pairing codes gave it.
    Unlink {
        #[arg(long)]
        channel: String,
        /// Platform-prefixed sender id, as shown by `access list`.
        sender: String,
    },
    /// List allowed senders from config and from redeemed invites.
    List {
        #[arg(long)]
        channel: Option<String>,
        #[arg(long)]
        account: Option<String>,
    },
    /// Remove a sender admitted by invite, or with `--all` every sender
    /// admitted to the account. Applies to their next message.
    Revoke {
        /// Required for one sender; with `--all`, omit to cover every channel.
        #[arg(long, required_unless_present = "all")]
        channel: Option<String>,
        #[arg(long)]
        account: String,
        /// Platform-prefixed sender id, as shown by `access list`.
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        sender: Option<String>,
        /// Remove every sender admitted by invite to the account.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Debug, Subcommand)]
enum GatewayAction {
    /// Run the gateway. Defaults to foreground; pass --detach to background.
    Start {
        /// Run as a background daemon, redirecting stdout/stderr into
        /// `${data_dir}/gateway.log`. Foreground mode is the default and
        /// hands off to systemd / docker / dev-shell.
        #[arg(long)]
        detach: bool,
    },
    /// Send SIGTERM to the detached gateway via its PID file; SIGKILL after 45s.
    Stop,
    /// Stop (if running) then start. `--detach` controls the new instance.
    Restart {
        #[arg(long)]
        detach: bool,
    },
    /// Show pid / listen / uptime for the detached gateway.
    Status,
}

#[derive(Debug, Subcommand)]
enum LoginAction {
    /// Have the dashboard ask for a login, and print the link by which its
    /// first user chooses a password.
    On {
        /// What the gateway's first user, whose the agents so far are, signs
        /// in with.
        name: String,
    },
    /// Have it ask for none, and sign everyone out. The accounts stay.
    Off,
    /// Print a link, good once and for 24 hours, by which someone chooses a
    /// new password.
    Link {
        /// The name they sign in with, or their user id.
        user: String,
    },
    /// Whether the dashboard asks for a login, and who has an account.
    Status,
}

#[derive(Debug, Subcommand)]
enum UserAction {
    /// An account on a dashboard that asks for a login: prints the link by
    /// which they choose a password.
    Invite {
        /// What they sign in with.
        name: String,
        /// Friendly name; the same without it.
        #[arg(long)]
        display_name: Option<String>,
    },
    /// Someone left: sign them out, let them in no more and stop their
    /// agents. Nothing is deleted.
    Disable {
        /// The name they sign in with (their external id), or their user id.
        user: String,
    },
    /// Someone disabled is back.
    Enable {
        /// The name they sign in with (their external id), or their user id.
        user: String,
    },
    /// Lines between two people, beside the teams (issue #459): someone
    /// reaches someone not in a team with them, for a reason, until an end.
    Line {
        #[command(subcommand)]
        action: LineAction,
    },
    /// Who may reach someone (issue #465). With `--only`, only the people
    /// named ask them through their agents, hand them tasks or send them
    /// notices (`--only ""` for nobody); `--off` lets their teams reach them
    /// again and keeps the list. Without either, says how it is.
    Reach {
        /// The name they sign in with (their external id), or their user id.
        user: String,
        /// Those on the list, by name or id, separated by commas.
        #[arg(long, value_delimiter = ',', conflicts_with = "off")]
        only: Option<Vec<String>>,
        #[arg(long)]
        off: bool,
    },
    /// Let someone change the gateway's own settings (models, media, skills
    /// for everyone, accounts) on the dashboard. Not with `trust_header`.
    Operator {
        /// The name they sign in with (their external id), or their user id.
        user: String,
        /// No longer let them.
        #[arg(long)]
        remove: bool,
    },
    /// Add a user identified by an internal UUID, an external id, or both.
    Add {
        /// Internal user id (UUID v7) the upstream proxy will emit.
        /// Generated when omitted together with `--external-id`.
        #[arg(required_unless_present = "external_id")]
        id: Option<String>,
        /// Username or email the upstream proxy emits in the trusted
        /// header (for example `alice@example.com`). Matched exactly,
        /// case-sensitively.
        #[arg(long)]
        external_id: Option<String>,
        /// Friendly name shown in the dashboard sidebar.
        #[arg(long)]
        display_name: String,
    },
    /// Attach, replace or clear the external id of an existing user.
    SetExternalId {
        /// Internal user id (UUID v7).
        id: String,
        /// Username or email the upstream proxy emits.
        #[arg(required_unless_present = "clear", conflicts_with = "clear")]
        external_id: Option<String>,
        /// Remove the external id instead of setting one.
        #[arg(long)]
        clear: bool,
    },
    /// List all provisioned users.
    List,
    /// Hard-delete a user. Cascades through their agents, credentials,
    /// memberships. Unrecoverable — be sure.
    Delete {
        /// Internal user id (UUID v7) to remove.
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum TeamAction {
    /// Create a new team. Auto-creates `admin` and `member` roles.
    Add {
        /// Team display name.
        name: String,
        /// Optional first admin user id. If omitted, the team has no
        /// members yet — add them via `add-member` next.
        #[arg(long)]
        admin: Option<String>,
    },
    /// List all teams.
    List,
    /// Delete a team. Cascades through its roles and memberships.
    Delete {
        /// Team id (UUID v7).
        id: String,
    },
    /// Add a user to a team. Role is required: pass either
    /// `--role <role-id>` (any role in the team) or one of
    /// `--as-admin` / `--as-member` to use the seeded role of that name.
    AddMember {
        /// Team id (UUID v7).
        team: String,
        /// User id (UUID v7) — must already exist (`lanting user add`).
        user: String,
        /// Specific role id to assign.
        #[arg(long, conflicts_with_all = ["as_admin", "as_member"])]
        role: Option<String>,
        /// Convenience: use the team's seeded `admin` role.
        #[arg(long, conflicts_with = "as_member")]
        as_admin: bool,
        /// Convenience: use the team's seeded `member` role.
        #[arg(long)]
        as_member: bool,
    },
    /// Remove a user from a team.
    RemoveMember {
        /// Team id (UUID v7).
        team: String,
        /// User id (UUID v7).
        user: String,
    },
    /// List members of a team.
    ListMembers {
        /// Team id (UUID v7).
        team: String,
    },
    /// Name one of a team's people its lead, which puts the team under the
    /// others the lead is in; `--none` for no lead (issue #459).
    Lead {
        /// Team id (UUID v7).
        team: String,
        /// The name they sign in with, or their user id.
        #[arg(required_unless_present = "none")]
        user: Option<String>,
        #[arg(long, conflicts_with = "user")]
        none: bool,
    },
    /// Let everyone reach the people of a team (accounting, IT), or, with
    /// `--off`, only its own people again (issue #459).
    Open {
        /// Team id (UUID v7).
        team: String,
        #[arg(long)]
        off: bool,
    },
}

#[derive(Debug, Subcommand)]
enum LineAction {
    /// Draw a line from one person to another.
    Add {
        /// Who reaches: the name they sign in with, or their user id.
        from: String,
        /// Whom they reach.
        to: String,
        /// Why, as the operator will read it.
        #[arg(long)]
        reason: String,
        /// Both reach each other.
        #[arg(long)]
        both: bool,
        /// Days it holds; 0 for no end.
        #[arg(long, default_value_t = 30)]
        days: i64,
    },
    /// The lines there are.
    List,
    /// Take a line away: what the teams say holds again.
    Remove {
        /// The line's id, as `list` shows it.
        id: String,
    },
    /// Keep a line up for review, after one of the two joined or left a team.
    Keep {
        /// The line's id, as `list` shows it.
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum RoleAction {
    /// Add a new role to a team. If `--policy` is omitted the role
    /// gets `Policy::default()` (narrow); broaden via `set-policy`.
    Add {
        /// Team id (UUID v7).
        team: String,
        /// Role name (e.g. "auditor", "ops-readonly").
        name: String,
        /// Path to a JSON file containing the policy.
        #[arg(long)]
        policy: Option<String>,
    },
    /// List roles in a team.
    List {
        /// Team id (UUID v7).
        team: String,
    },
    /// Show one role's full details (id + policy JSON).
    Show {
        /// Role id (UUID v7).
        id: String,
    },
    /// Replace a role's policy from a JSON file.
    SetPolicy {
        /// Role id (UUID v7).
        id: String,
        /// Path to the JSON policy file.
        policy_file: String,
    },
    /// Delete a role. Refuses if any member still holds it.
    Delete {
        /// Role id (UUID v7).
        id: String,
    },
}

#[derive(Debug, Subcommand)]
enum AgentAction {
    /// List the current user's agents.
    List,
    /// Create a new agent. (Use `agent start <id>` to launch its runtime.)
    Create {
        /// Human-readable agent name.
        name: String,
    },
    /// Start an agent's runtime process.
    Start {
        /// Agent ID (UUID).
        agent_id: String,
    },
    /// Stop a running agent.
    Stop {
        /// Agent ID (UUID).
        agent_id: String,
    },
    /// Delete an agent and remove its workspace.
    Delete {
        /// Agent ID (UUID).
        agent_id: String,
    },
}

#[derive(Debug, Subcommand)]
enum ModelAction {
    /// List the models agents may use; the default is marked.
    List,
    /// Add a model as provider:model, e.g. `anthropic:claude-sonnet-4-6`
    /// or `openrouter:deepseek/deepseek-v4.1-flash-1017`; an endpoint of
    /// `[llm.endpoints]` is a provider too, as in `ollama:qwen3`.
    Add {
        id: String,
        /// Name shown in the dashboard.
        #[arg(long)]
        label: Option<String>,
        /// Upper bound on the output tokens of one call.
        #[arg(long)]
        max_output_tokens: Option<u32>,
        /// It takes images: pictures sent in a chat are always shown to it.
        /// Without this or --no-vision, they are tried, and a model that
        /// refuses them gets a note in their place.
        #[arg(long, conflicts_with = "no_vision")]
        vision: bool,
        /// It takes no images: pictures sent in a chat are never shown to
        /// it, only a note saying so.
        #[arg(long)]
        no_vision: bool,
        /// It takes video (an OpenRouter or Gemini model): videos sent in a
        /// chat go to it with the message. Without this or --no-video, as
        /// OpenRouter lists the model (a Gemini of Gemini's own API takes
        /// them).
        #[arg(long, conflicts_with = "no_video")]
        video: bool,
        /// It takes no video: videos sent in a chat stay files, and the
        /// model gets a line saying so.
        #[arg(long)]
        no_video: bool,
        /// Tokens it takes in one request, input and output. Without it,
        /// what its family is known to take (32000 for an unknown one, such
        /// as a local model).
        #[arg(long)]
        context_window: Option<u32>,
        /// Make it the model of agents that do not set one.
        #[arg(long)]
        default: bool,
    },
    /// Remove a model from the list.
    Remove { id: String },
    /// Make a listed model the model of agents that do not set one.
    Default { id: String },
    /// The model that writes chats' titles; without an id, each agent's
    /// own model writes them.
    Title { id: Option<String> },
    /// How a listed model thinks: none, toggle, effort:low,medium,high or
    /// budget:1024,4096,16384.
    Thinking {
        id: String,
        spec: String,
        /// The choice of a chat that made none: off, on, a level or a budget.
        #[arg(long)]
        default: Option<String>,
        /// It always thinks: off is not offered.
        #[arg(long)]
        mandatory: bool,
    },
    /// Send a listed model a very short request with its thinking at its
    /// default, and say how it answered.
    Check { id: String },
}

#[derive(Debug, Subcommand)]
enum CredentialAction {
    /// List configured credentials.
    List,
    /// Add a credential.
    Add {
        /// Provider name (e.g. `anthropic`, `openai`, `channel:telegram`).
        /// v0.2 namespaces: `llm:*` (LLM keys), `channel:*` (adapter
        /// tokens), `saas:*` (OAuth2). Bare names auto-prefix to
        /// `llm:*` at gateway startup if matching the known LLM list.
        provider: String,
        /// API key (or adapter token / OAuth2 access token).
        api_key: String,
        /// Operator-supplied stable name handle. Required
        /// for v0.2 channel adapter tokens and OAuth2 SaaS rows so
        /// they're addressable as `secret:<provider>:<name>`. Leave
        /// unset for v0.1-style LLM-fallback-chain rows.
        #[arg(long)]
        name: Option<String>,
        /// Priority — higher number = tried first.
        #[arg(long, default_value_t = 10)]
        priority: i32,
    },
    /// Delete a credential.
    Delete {
        /// Credential ID (UUID).
        credential_id: String,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Command::Setup { non_interactive } => setup::run(!non_interactive),
        Command::Start => start::run(),
        Command::Gateway { action } => match action {
            GatewayAction::Start { detach } => gateway::start(detach),
            GatewayAction::Stop => gateway::stop(),
            GatewayAction::Restart { detach } => gateway::restart(detach),
            GatewayAction::Status => gateway::status(),
        },
        Command::Status => async_runtime()?.block_on(status::run()),
        Command::Logs { lines, follow } => logs::run(follow, lines),
        Command::Doctor => async_runtime()?.block_on(doctor::run()),
        Command::Update {
            version,
            check,
            only,
            no_backup,
            allow_downgrade,
        } => async_runtime()?.block_on(run_update(
            version,
            check,
            !no_backup,
            allow_downgrade,
            only.is_some(),
        )),
        Command::Backup { output } => async_runtime()?.block_on(run_backup(output)),
        Command::Restore { archive, force } => run_restore(&archive, force),
        Command::Agent { action } => async_runtime()?.block_on(run_agent(action)),
        Command::Credential { action } => async_runtime()?.block_on(run_credential(action)),
        Command::Model { action } => async_runtime()?.block_on(run_model(action)),
        Command::User { action } => async_runtime()?.block_on(run_user(action)),
        Command::Login { action } => async_runtime()?.block_on(run_login(action)),
        Command::Team { action } => async_runtime()?.block_on(run_team(action)),
        Command::Role { action } => async_runtime()?.block_on(run_role(action)),
        Command::Invite { action } => async_runtime()?.block_on(run_invite(action)),
        Command::Access { action } => async_runtime()?.block_on(run_access(action)),
    }
}

async fn run_invite(action: InviteAction) -> anyhow::Result<()> {
    match action {
        InviteAction::Create {
            channel,
            account,
            expires,
        } => channel_access::invite_create(&channel, &account, expires).await,
        InviteAction::List { channel, account } => {
            channel_access::invite_list(channel.as_deref(), account.as_deref()).await
        }
        InviteAction::Revoke { id } => channel_access::invite_revoke(&id).await,
    }
}

async fn run_access(action: AccessAction) -> anyhow::Result<()> {
    match action {
        AccessAction::Unlink { channel, sender } => {
            channel_access::access_unlink(&channel, &sender).await
        }
        AccessAction::List { channel, account } => {
            channel_access::access_list(channel.as_deref(), account.as_deref()).await
        }
        AccessAction::Revoke {
            channel,
            account,
            sender,
            all,
        } => match (all, channel, sender) {
            (true, channel, _) => {
                channel_access::access_revoke_all(channel.as_deref(), &account).await
            }
            (false, Some(channel), Some(sender)) => {
                channel_access::access_revoke(&channel, &account, &sender).await
            }
            (false, ..) => anyhow::bail!("pass --channel and a sender id, or --all"),
        },
    }
}

async fn run_team(action: TeamAction) -> anyhow::Result<()> {
    match action {
        TeamAction::Add { name, admin } => team::add(&name, admin.as_deref()).await,
        TeamAction::List => team::list().await,
        TeamAction::Delete { id } => team::delete(&id).await,
        TeamAction::AddMember {
            team: t,
            user,
            role,
            as_admin,
            as_member,
        } => {
            let role_name = if as_admin {
                Some("admin")
            } else if as_member {
                Some("member")
            } else {
                None
            };
            team::add_member(&t, &user, role.as_deref(), role_name).await
        }
        TeamAction::RemoveMember { team: t, user } => team::remove_member(&t, &user).await,
        TeamAction::ListMembers { team: t } => team::list_members(&t).await,
        TeamAction::Open { team: t, off } => login::open_team(&t, !off).await,
        TeamAction::Lead {
            team: t,
            user,
            none: _,
        } => login::lead_team(&t, user.as_deref()).await,
    }
}

async fn run_role(action: RoleAction) -> anyhow::Result<()> {
    match action {
        RoleAction::Add {
            team: t,
            name,
            policy,
        } => role::add(&t, &name, policy.as_deref()).await,
        RoleAction::List { team: t } => role::list(&t).await,
        RoleAction::Show { id } => role::show(&id).await,
        RoleAction::SetPolicy { id, policy_file } => role::set_policy(&id, &policy_file).await,
        RoleAction::Delete { id } => role::delete(&id).await,
    }
}

async fn run_login(action: LoginAction) -> anyhow::Result<()> {
    match action {
        LoginAction::On { name } => login::on(&name).await,
        LoginAction::Off => login::off().await,
        LoginAction::Link { user } => login::link(&user).await,
        LoginAction::Status => login::status().await,
    }
}

async fn run_user(action: UserAction) -> anyhow::Result<()> {
    match action {
        UserAction::Invite { name, display_name } => {
            login::invite(&name, display_name.as_deref()).await
        }
        UserAction::Disable { user } => login::set_disabled(&user, true).await,
        UserAction::Enable { user } => login::set_disabled(&user, false).await,
        UserAction::Operator { user, remove } => login::set_operator(&user, !remove).await,
        UserAction::Reach { user, only, off } => login::reach(&user, only, off).await,
        UserAction::Line { action } => match action {
            LineAction::Add {
                from,
                to,
                reason,
                both,
                days,
            } => login::add_line(&from, &to, &reason, both, days).await,
            LineAction::List => login::list_lines().await,
            LineAction::Remove { id } => login::remove_line(&id).await,
            LineAction::Keep { id } => login::keep_line(&id).await,
        },
        UserAction::Add {
            id,
            external_id,
            display_name,
        } => user::add(id.as_deref(), external_id.as_deref(), &display_name).await,
        UserAction::SetExternalId {
            id, external_id, ..
        } => user::set_external_id(&id, external_id.as_deref()).await,
        UserAction::List => user::list().await,
        UserAction::Delete { id } => user::delete(&id).await,
    }
}

#[cfg(unix)]
async fn run_backup(output: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    let install = backup::Install::from_config()?;
    let output = output.unwrap_or_else(|| {
        format!(
            "lanting-backup-{}.tar.gz",
            chrono::Utc::now().format("%Y%m%d-%H%M%S")
        )
        .into()
    });
    let manifest = backup::backup(&install, &output).await?;
    for note in &manifest.incomplete {
        println!("not in the backup: {note}");
    }
    let size = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
    println!(
        "backed up the gateway and {} agent(s) to {} ({:.1} MB)",
        manifest.agents.len(),
        output.display(),
        size as f64 / (1024.0 * 1024.0)
    );
    println!(
        "Keep LANTING_AGE_KEY apart from it: the archive does not hold the key, and restoring needs it."
    );
    if !manifest.incomplete.is_empty() {
        anyhow::bail!(
            "the backup was written, but {} thing(s) are not in it (above)",
            manifest.incomplete.len()
        );
    }
    Ok(())
}

#[cfg(not(unix))]
async fn run_backup(_output: Option<std::path::PathBuf>) -> anyhow::Result<()> {
    anyhow::bail!("lanting backup runs on the gateway's host")
}

#[cfg(unix)]
async fn run_update(
    version: Option<String>,
    check: bool,
    backup: bool,
    downgrade: bool,
    only_gateway: bool,
) -> anyhow::Result<()> {
    update::run(version, check, backup, downgrade, only_gateway).await
}

#[cfg(not(unix))]
async fn run_update(
    _version: Option<String>,
    _check: bool,
    _backup: bool,
    _downgrade: bool,
    _only_gateway: bool,
) -> anyhow::Result<()> {
    anyhow::bail!("lanting update runs on the gateway's host")
}

#[cfg(unix)]
fn run_restore(archive: &std::path::Path, force: bool) -> anyhow::Result<()> {
    let install = backup::Install::from_config()?;
    let restored = backup::restore(&install, archive, force)?;
    if !restored.moved.is_empty() {
        let kept: Vec<String> = restored
            .moved
            .iter()
            .map(|m| m.display().to_string())
            .collect();
        println!(
            "the installation that was there is kept at {}",
            kept.join(", ")
        );
    }
    println!(
        "restored the gateway and {} agent(s) from a backup of {} (lanting {}): the database at {}, the agents in {}",
        restored.manifest.agents.len(),
        restored.manifest.created_at,
        restored.manifest.lanting_version,
        restored.install.db.display(),
        restored.install.workspaces.display()
    );
    for note in &restored.manifest.incomplete {
        println!("not in the backup: {note}");
    }
    match &restored.config {
        Some(c) if c.extension().is_some_and(|e| e == "restored") => {
            println!(
                "its config.toml is at {}; the one in place was kept",
                c.display()
            );
        }
        Some(c) => println!("its config.toml is at {}", c.display()),
        None => {}
    }
    println!(
        "Start the gateway (`systemctl start lanting` or `lanting gateway start`) with the LANTING_AGE_KEY \
         the backup was made with; it migrates the databases if this lanting is newer."
    );
    Ok(())
}

#[cfg(not(unix))]
fn run_restore(_archive: &std::path::Path, _force: bool) -> anyhow::Result<()> {
    anyhow::bail!("lanting restore runs on the gateway's host")
}

fn async_runtime() -> anyhow::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(Into::into)
}

async fn run_agent(action: AgentAction) -> anyhow::Result<()> {
    match action {
        AgentAction::List => agent::list().await,
        AgentAction::Create { name } => agent::create(&name).await,
        AgentAction::Start { agent_id } => agent::start(&agent_id).await,
        AgentAction::Stop { agent_id } => agent::stop(&agent_id).await,
        AgentAction::Delete { agent_id } => agent::delete(&agent_id).await,
    }
}

async fn run_model(action: ModelAction) -> anyhow::Result<()> {
    match action {
        ModelAction::List => model::list().await,
        ModelAction::Add {
            id,
            label,
            max_output_tokens,
            vision,
            no_vision,
            video,
            no_video,
            context_window,
            default,
        } => {
            let either = |on: bool, off: bool| match (on, off) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            };
            model::add(
                &id,
                label.as_deref(),
                max_output_tokens,
                either(vision, no_vision),
                either(video, no_video),
                context_window,
                default,
            )
            .await
        }
        ModelAction::Remove { id } => model::remove(&id).await,
        ModelAction::Default { id } => model::set_default(&id).await,
        ModelAction::Title { id } => model::set_title(id.as_deref()).await,
        ModelAction::Thinking {
            id,
            spec,
            default,
            mandatory,
        } => model::set_thinking(&id, &spec, default.as_deref(), mandatory).await,
        ModelAction::Check { id } => model::check(&id).await,
    }
}

async fn run_credential(action: CredentialAction) -> anyhow::Result<()> {
    match action {
        CredentialAction::List => credential::list().await,
        CredentialAction::Add {
            provider,
            api_key,
            name,
            priority,
        } => credential::add(&provider, &api_key, priority, name.as_deref()).await,
        CredentialAction::Delete { credential_id } => credential::delete(&credential_id).await,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use clap::CommandFactory as _;

    #[test]
    fn cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn invite_create_defaults_to_a_day() {
        let cli = Cli::try_parse_from([
            "lanting",
            "invite",
            "create",
            "--channel",
            "telegram",
            "--account",
            "bot",
        ])
        .expect("parse");
        match cli.command {
            Command::Invite {
                action: InviteAction::Create { expires, .. },
            } => assert_eq!(expires, chrono::Duration::hours(24)),
            other => panic!("unexpected {other:?}"),
        }
        assert!(
            Cli::try_parse_from([
                "lanting",
                "invite",
                "create",
                "--channel",
                "telegram",
                "--account",
                "bot",
                "--expires",
                "1w",
            ])
            .is_err()
        );
    }

    #[test]
    fn access_revoke_takes_the_sender() {
        let cli = Cli::try_parse_from([
            "lanting",
            "access",
            "revoke",
            "--channel",
            "telegram",
            "--account",
            "bot",
            "tg:1",
        ])
        .expect("parse");
        assert!(matches!(
            cli.command,
            Command::Access {
                action: AccessAction::Revoke { ref sender, all: false, .. },
            } if sender.as_deref() == Some("tg:1")
        ));
        let all = Cli::try_parse_from(["lanting", "access", "revoke", "--all", "--account", "bot"])
            .expect("parse --all");
        assert!(matches!(
            all.command,
            Command::Access {
                action: AccessAction::Revoke {
                    channel: None,
                    sender: None,
                    all: true,
                    ..
                },
            }
        ));
        for bad in [
            &["lanting", "access", "revoke", "--account", "bot", "tg:1"][..],
            &[
                "lanting",
                "access",
                "revoke",
                "--channel",
                "telegram",
                "--account",
                "bot",
            ][..],
            &[
                "lanting",
                "access",
                "revoke",
                "--all",
                "--account",
                "bot",
                "tg:1",
            ][..],
        ] {
            assert!(Cli::try_parse_from(bad).is_err(), "{bad:?}");
        }
    }
}
