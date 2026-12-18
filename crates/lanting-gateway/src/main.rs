//! lanting gateway — message routing, auth, channel adapters, agent lifecycle,
//! credential resolver, LLM proxy, cron scheduler, config hot reload.

mod admin_rpc;
mod agent_files;
mod agent_registry;
mod agent_requests;
mod agent_socket;
mod api;
mod audit;
mod auth;
mod channel_id_codec;
mod channel_router;
mod choice;
mod commands;
mod config;
mod credential_resolver;
mod cron;
mod dashboard;
mod dreaming;
mod egress_proxy;
mod egress_tls;
mod heartbeat;
mod images;
mod keyring;
mod llm_proxy;
mod login;
mod mcp_oauth;
mod metrics;
mod model_catalog;
mod office;
mod outbox;
mod people;
mod perm;
mod policy_resolver;
mod reload;
mod schedule;
mod secrets;
mod shared_skills;
mod skill_install;
mod supervisor;
mod tasks;
mod timezone;
mod transcribe;
mod update_check;
mod video;
mod web_fetch;
mod web_search;
mod webchat;
mod workspace;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use arc_swap::ArcSwap;
use axum::{
    Router,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use lanting_core::UserId;
use lanting_spawner::{AgentSpawner, subprocess::SubprocessSpawner};
use sqlx::SqlitePool;
use tokio::net::TcpListener;
use tokio::signal;
use tower_http::trace::TraceLayer;
use tracing::{error, info, warn};
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

use crate::agent_registry::AgentRegistry;
use crate::agent_socket::AgentSocketCtx;
use crate::config::GatewayConfig;
use crate::reload::ReloadHandles;
use crate::webchat::WebChatRouter;

#[derive(Clone)]
struct AppState {
    db: SqlitePool,
    /// User created by `users::ensure_default` at first startup. The
    /// `auth::AuthedUser` extractor returns this when `trust_header`
    /// is off (single-user loopback mode).
    pub bootstrap_user_id: UserId,
    /// Hashes the passwords of the dashboard's login and slows down guessing.
    pub passwords: login::Passwords,
    /// `Some` when `trust_header` is enabled: the `auth::AuthedUser`
    /// extractor reads the identity header only from connections whose peer
    /// address is in this list (`allowed_proxies`, loopback when empty), then
    /// looks it up in the `users` table; anything else → 403. Required
    /// (gateway refuses to start) for any non-loopback listen address — see
    /// startup guard in [`enforce_listen_safety`].
    pub trusted_proxies: Option<Arc<Vec<auth::IpCidr>>>,
    /// Header carrying the identity (`trust_header.header`) and whether its
    /// value may match an internal user id.
    pub identity: auth::IdentityHeader,
    pub http: reqwest::Client,
    pub registry: AgentRegistry,
    /// Fires scheduled tasks; the API runs one now (issue #236).
    pub cron_scheduler: cron::CronScheduler,
    pub spawner: Arc<dyn AgentSpawner>,
    pub workspace_root: PathBuf,
    pub runtime_binary: PathBuf,
    /// `lanting-init` shim path — passed to `NamespaceSpawner` so
    /// the runtime ends up as PID 1 in its namespace. None on hosts where
    /// the file is missing; the spawner errors clearly in that case.
    pub init_binary: Option<PathBuf>,
    pub agent_socket_path: PathBuf,
    /// Operator-declared extra bind-mounts. Cloned
    /// from `GatewayConfig::extra_mounts` at startup and threaded into
    /// every `AgentSpawnConfig` plus every Welcome frame. Held by value
    /// (not ArcSwap) — adding/removing mounts requires a gateway
    /// restart anyway because already-running agents wouldn't pick up
    /// new mounts mid-namespace.
    pub extra_mounts: Vec<lanting_spawner::ExtraMount>,
    /// The directory of the skills for every agent, and the rules on skills
    /// (issue #447); one of `extra_mounts`.
    pub shared_skills: Arc<PathBuf>,
    /// Operator-declared in-namespace tmpfs mounts. Same
    /// lifetime / restart-required semantics as `extra_mounts`.
    pub tmpfs_mounts: Vec<lanting_spawner::TmpfsMount>,
    /// Operator-declared seccomp syscall allowances. Same
    /// lifetime / restart-required semantics as `extra_mounts`. The
    /// runtime validates names against `libc::SYS_*` at startup and
    /// refuses unknown ones.
    pub seccomp_allow_extra: Vec<String>,
    /// DNS servers written into agent ns `/etc/resolv.conf` when the
    /// agent has egress allowed. Operator-configurable
    /// via `[network] agent_dns`.
    pub agent_dns: Vec<String>,
    /// Channel-adapter accounts keyed by channel id. Source
    /// of truth for "which (channel, account) pairs are allowed to open
    /// a `/api/v1/channel` WS"; the WS handler rejects connections for
    /// pairs not declared here. Who may reach each account is reloaded
    /// live (issue #273); adding, dropping an account or changing its
    /// `adapter_token_ref` waits for `lanting gateway restart`.
    pub channels: std::sync::Arc<
        arc_swap::ArcSwap<std::collections::BTreeMap<String, crate::config::ChannelEntry>>,
    >,
    /// Cross-channel agent bindings. The router consults
    /// this to translate inbound `(channel, account)` → `agent_id`. Startup
    /// snapshot; `[[bindings]]` edits are restart-class.
    pub bindings: Arc<Vec<config::ChannelBindingConfig>>,
    /// Per-(channel, account) outbound mpsc map for connected channel
    /// adapter daemons. Populated when a `/api/v1/channel` WS opens;
    /// drained when an agent replies — see [`crate::channel_router`].
    pub channel_router: channel_router::ChannelRouter,
    /// Per-sender cooldown for dm_policy rejection messages
    /// (issue #23). Prevents the bot from becoming a traffic reflector
    /// when unauthorized senders spam it.
    pub dm_reject_limiter: crate::api::channel::DmRejectLimiter,
    /// Per-sender budget for invite-code attempts (issue #25).
    pub invite_attempt_limiter: crate::api::channel::InviteAttemptLimiter,
    pub webchat_router: WebChatRouter,
    /// Origins accepted on the `WebChat` WS endpoint. Hot-reloaded
    /// via the config watcher — readers swap-load atomically.
    pub allowed_origins: Arc<ArcSwap<Vec<String>>>,
    /// Pending admin RPC senders for `MemoryForget` / `SkillPin` —
    /// the dashboard's write paths. See [`crate::admin_rpc`].
    pub admin_rpc: admin_rpc::AdminRpc,
    /// Per-agent serialization lock for the lazy-spawn path. Two
    /// concurrent WS connect attempts to the same offline agent must
    /// not both spawn — the second one waits on this mutex, then
    /// re-checks `is_connected` and short-circuits. Map-of-mutexes
    /// keeps each agent's start independent (one slow agent doesn't
    /// block other agents from starting).
    pub start_locks: Arc<
        tokio::sync::Mutex<
            std::collections::HashMap<lanting_core::AgentId, Arc<tokio::sync::Mutex<()>>>,
        >,
    >,
    /// Credential encryption-at-rest handle.
    /// `None` means the operator hasn't set `LANTING_AGE_KEY` AND the
    /// credentials table is empty — in that mode the gateway runs
    /// but credential POSTs return a clear error. Once any
    /// credential exists the boot guard refuses startup without a
    /// key, so callers can assume `Some` whenever a credential read
    /// happens (the `Credential` row would not exist otherwise).
    pub keyring: Option<keyring::KeyRing>,
    /// The agents' secrets (issue #233).
    pub secrets: secrets::SecretStore,
    /// Restart bookkeeping for agents whose process exits or goes silent.
    pub supervisor: supervisor::Supervisor,
    /// `[llm]` settings, applied to the LLM test endpoint as to agent
    /// calls.
    pub llm: Arc<config::LlmConfig>,
    pub models: Arc<ArcSwap<model_catalog::ModelCatalog>>,
    /// `[workspace] browse`, hot-reloaded: whether owners may browse their
    /// agents' workspaces (issue #177).
    pub workspace_browse: Arc<std::sync::atomic::AtomicBool>,
    /// `[tasks] enabled`, hot-reloaded (issue #465).
    pub tasks_enabled: Arc<std::sync::atomic::AtomicBool>,
    /// `[dreaming]`, hot-reloaded: passes' defaults (issue #336).
    pub dreaming: Arc<ArcSwap<dreaming::Defaults>>,
    /// `[channel_texts]`, hot-reloaded: what channel bots tell senders
    /// who are not paired (issue #183).
    pub channel_texts: Arc<ArcSwap<config::ChannelTexts>>,
    /// `[transcription]`, hot-reloaded (issue #164).
    pub transcription: Arc<ArcSwap<Option<transcribe::Transcription>>>,
    /// `[video]`, hot-reloaded (issue #355).
    pub video: Arc<ArcSwap<Option<video::Video>>>,
    /// `[images]`, hot-reloaded (issue #443).
    pub images: Arc<ArcSwap<Option<images::Images>>>,
    pub config_path: PathBuf,
    pub models_write: Arc<tokio::sync::Mutex<()>>,
    pub search: Arc<web_search::WebSearch>,
    /// What people ask each other through their agents (issue #463).
    pub people: people::People,
}

fn main() -> anyhow::Result<()> {
    // The page converter of web_fetch runs before any async runtime: it is
    // one thread, under a tight address-space limit.
    if std::env::args().nth(1).as_deref() == Some(web_fetch::CONVERT_ARG) {
        let args: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(i32::from(!web_fetch::convert_main(&args)));
    }
    metrics::start();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?
        .block_on(serve())
}

#[allow(
    clippy::too_many_lines,
    reason = "serve wires every subsystem; extracting helpers obscures the startup path"
)]
async fn serve() -> anyhow::Result<()> {
    // The gateway takes no arguments (config comes from the file and env);
    // only `--version` and `--help` are answered, matching the other
    // binaries. `--convert-page` is internal and handled in `main`.
    {
        use std::io::Write as _;
        match std::env::args().nth(1).as_deref() {
            Some("--version" | "-V") => {
                writeln!(
                    std::io::stdout(),
                    "lanting-gateway {}",
                    env!("CARGO_PKG_VERSION")
                )?;
                return Ok(());
            }
            Some("--help" | "-h") => {
                writeln!(
                    std::io::stdout(),
                    "Usage: lanting-gateway [--version | --help]\n\nRuns the lanting gateway. It \
                     takes no other arguments: config comes from $LANTING_CONFIG or \
                     ~/.config/lanting/config.toml, credentials need LANTING_AGE_KEY."
                )?;
                return Ok(());
            }
            _ => {}
        }
        let _ = writeln!(
            std::io::stdout(),
            "{BANNER}lanting-gateway {}\n",
            env!("CARGO_PKG_VERSION")
        );
    }
    init_tracing();

    let mut cfg = GatewayConfig::load().context("loading gateway config")?;
    policy_resolver::set_operator_blocked_domains(cfg.network.blocked_domains.clone());
    policy_resolver::set_operator_mcp(cfg.mcp.clone());
    policy_resolver::set_default_egress(cfg.network.default_egress.clone());
    info!(
        version = env!("CARGO_PKG_VERSION"),
        listen = %cfg.listen,
        db = %cfg.db_path.display(),
        "starting lanting gateway"
    );

    enforce_listen_safety(&cfg.listen, cfg.trust_header.enabled)
        .context("listen-address safety check")?;
    if !cfg.dashboard_listen.is_empty() {
        enforce_listen_safety(&cfg.dashboard_listen, cfg.trust_header.enabled)
            .context("dashboard_listen safety check")?;
    }
    let identity = auth::IdentityHeader::from_config(&cfg.trust_header)
        .map_err(anyhow::Error::msg)
        .context("parsing gateway.trust_header.header")?;
    let trusted_proxies = if cfg.trust_header.enabled {
        let proxies = auth::trusted_proxies(&cfg.trust_header.allowed_proxies)
            .map_err(anyhow::Error::msg)
            .context("parsing gateway.trust_header.allowed_proxies")?;
        if cfg.trust_header.allowed_proxies.is_empty() && !is_loopback(&cfg.listen) {
            warn!(
                listen = %cfg.listen,
                header = %identity.name,
                "trust_header.allowed_proxies is empty, so only loopback peers may set \
                 the identity header; a reverse proxy on another host will get 403"
            );
        }
        info!(
            ?proxies,
            header = %identity.name,
            match_user_id = identity.match_user_id,
            "trust_header enabled; identity header accepted only from these peers"
        );
        Some(Arc::new(proxies))
    } else {
        None
    };

    // Surface bindings that reference nonexistent channels
    // or accounts. Warn-not-fail because operators commenting out an
    // account temporarily shouldn't crash every other binding's
    // gateway. Agent-id existence is checked at first inbound dispatch
    // (DB lookup unavailable here without a circular dep on the pool).
    for d in config::dangling_bindings(&cfg) {
        warn!(
            index = d.index,
            agent_id = %d.agent_id,
            channel = %d.channel,
            account_id = %d.account_id,
            reason = ?d.reason,
            "dangling binding — config references unknown channel/account"
        );
    }

    if let Some(parent) = cfg.db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("creating db parent dir {}", parent.display()))?;
    }
    tokio::fs::create_dir_all(&cfg.workspace_root)
        .await
        .with_context(|| format!("creating workspace root {}", cfg.workspace_root.display()))?;

    let db_path = cfg.db_path.clone();
    let prepared = tokio::task::spawn_blocking(move || shared_skills::prepare(&db_path)).await?;
    let shared_skills = Arc::new(prepared.with_context(|| {
        format!(
            "creating {}",
            shared_skills::dir_for(&cfg.db_path).display()
        )
    })?);
    let mut extra_mounts = cfg.extra_mounts.clone();
    extra_mounts.push(lanting_spawner::ExtraMount {
        path: shared_skills.as_ref().clone(),
        mode: lanting_spawner::MountMode::Ro,
    });

    // Taken before anything touches the database, the agent socket, agent
    // cgroups or the egress chain: a second gateway stops here instead of
    // killing the first one's agents and taking over its socket (#80).
    let _instance_locks = instance_locks(&cfg.db_path, &cfg.agent_socket_path, host_lock())?;
    // Images tools showed age out though their agents show no more (issue
    // #354).
    let root = cfg.workspace_root.clone();
    tokio::task::spawn_blocking(move || llm_proxy::KeptImages::prune_all(&root));

    let db = lanting_db::connect(&cfg.db_path)
        .await
        .with_context(|| format!("opening database at {}", cfg.db_path.display()))?;
    info!("database ready");

    // Warn on accounts whose dm_policy will reject everyone (allowlist
    // with no allow_from and nobody admitted by invite yet). The operator
    // likely forgot allow_from, an invite, or meant dm_policy = "open".
    // Better a startup warning than a silent "bot doesn't reply" mystery.
    for (channel_name, entry) in &cfg.channels {
        for acct in &entry.accounts {
            if acct.dm_policy != config::DmPolicy::Allowlist || !acct.allow_from.is_empty() {
                continue;
            }
            let admitted =
                lanting_db::repo::channel_access::count_allowed(&db, channel_name, &acct.id)
                    .await
                    .unwrap_or(0);
            if admitted == 0 {
                warn!(
                    channel = %channel_name,
                    account = %acct.id,
                    "dm_policy is 'allowlist' with empty allow_from and no invited senders — \
                     all inbound messages will be rejected; add entries to allow_from, admit \
                     senders with `lanting invite create`, or set dm_policy = 'open'"
                );
            }
        }
    }

    // Invite grants outlive config edits: flag the ones for accounts that
    // are gone or no longer `allowlist`, since they come back into effect
    // if the account returns.
    match lanting_db::repo::channel_access::list_allowed(&db).await {
        Ok(grants) => {
            let mut inactive: std::collections::BTreeMap<(&str, &str), (usize, &str)> =
                std::collections::BTreeMap::new();
            for g in &grants {
                if let Some(reason) =
                    config::inactive_grant_reason(&cfg.channels, &g.channel, &g.account_id)
                {
                    inactive
                        .entry((g.channel.as_str(), g.account_id.as_str()))
                        .or_insert((0, reason))
                        .0 += 1;
                }
            }
            for ((channel, account), (senders, reason)) in inactive {
                warn!(
                    channel,
                    account,
                    senders,
                    reason,
                    "invited senders are not in effect but are kept, and apply again if the \
                     account returns as 'allowlist'; remove them with \
                     `lanting access revoke --all --channel <channel> --account <account>`"
                );
            }
        }
        Err(e) => warn!(error = %e, "could not read the invite allowlist"),
    }

    let user = lanting_db::repo::users::ensure_default(&db)
        .await
        .context("bootstrapping default user")?;
    // A proxy and Lanting both saying who is calling could disagree.
    let login = lanting_db::repo::logins::is_on(&db)
        .await
        .context("reading whether the dashboard asks for a login")?;
    if login && cfg.trust_header.enabled {
        anyhow::bail!(
            "the dashboard's own login is on, and so is trust_header, where a proxy signs people \
             in: turn one of them off (`lanting login off`, or [trust_header] enabled = false)"
        );
    }
    info!(user_id = %user.id, name = %user.display_name, login, "the host acts as this user");

    // Credential encryption-at-rest boot guard.
    // Resolution table:
    //   LANTING_AGE_KEY set    + creds empty  → Some(ring); migration no-ops.
    //   LANTING_AGE_KEY set    + creds exist  → Some(ring); migration encrypts legacy rows.
    //   LANTING_AGE_KEY missing + creds empty → None; warn; first POST will reject.
    //   LANTING_AGE_KEY missing + creds exist → REFUSE START — visible breakage beats
    //                                         silent fallback to plaintext use.
    let keyring = match keyring::KeyRing::load_from_env() {
        Ok(ring) => {
            let migrated = encrypt_legacy_credential_rows(&db, &ring)
                .await
                .context("startup migration: encrypting legacy credential rows")?;
            if migrated > 0 {
                info!(
                    rows = migrated,
                    "credentials migrated to age ciphertext at rest"
                );
            }
            Some(ring)
        }
        Err(_) => {
            let count = lanting_db::repo::credentials::count_all(&db)
                .await
                .context("checking credentials table")?;
            if count > 0 {
                anyhow::bail!(
                    "LANTING_AGE_KEY env var is not set, but {count} credential(s) or agent \
                     secret(s) exist. \
                     Set LANTING_AGE_KEY to the operator passphrase before starting the gateway. \
                     Refusing to boot with credentials in an unmigrated / undecryptable state."
                );
            }
            tracing::warn!(
                "LANTING_AGE_KEY env var is not set; the gateway will run but credential POSTs \
                 will fail until you set the env and restart."
            );
            None
        }
    };

    let config_path = GatewayConfig::resolved_path();
    let catalog = model_catalog::upgrade(&db, &config_path, cfg.llm.catalog())
        .await
        .context("upgrading model names to provider:model")?;
    policy_resolver::upgrade_stored_overrides(&db)
        .await
        .context("upgrading per-agent policy overrides")?;
    match catalog.default_entry() {
        Some(default) => info!(
            models = catalog.models.len(),
            default = %default.id,
            "model list"
        ),
        None => warn!(
            "[[llm.models]] lists no model: agents cannot call an LLM until one is added in \
             config.toml, with `lanting model add`, or on the dashboard"
        ),
    }
    cfg.llm.default_model = catalog.default_model;
    cfg.llm.models = catalog.models;

    let http = llm_proxy::http_client().context("building HTTP client")?;

    let registry = AgentRegistry::new();
    let webchat_router = WebChatRouter::new();
    let channel_router_state = channel_router::ChannelRouter::new();
    let cron_scheduler = cron::CronScheduler::new(
        db.clone(),
        registry.clone(),
        webchat_router.clone(),
        cfg.workspace_root.clone(),
    )
    .with_multi_user(cfg.trust_header.enabled);
    let (spawner, isolated_agent_pool, egress_proxy_pool) = select_spawner(&cfg.network)?;
    if let Some(proxies) = trusted_proxies.as_deref() {
        match &isolated_agent_pool {
            Some(pool) => {
                auth::reject_agent_pool_overlap(proxies, pool).map_err(anyhow::Error::msg)?;
            }
            None => {
                warn!(
                    loopback_trusted = proxies.iter().any(|p| p.covers_loopback()),
                    "agents run without network isolation and share the host network: any \
                     trusted proxy range that contains a host address (loopback included) \
                     lets them send the identity header as any user"
                );
            }
        }
    } else if login && isolated_agent_pool.is_none() {
        warn!(
            "agents run without network isolation and share the host network: any of them, \
             whoever's, can use `listen`, which asks for no login, as the gateway's operator"
        );
    }
    let runtime_binary = cfg
        .resolved_runtime_binary()
        .context("resolving runtime binary path")?;
    info!(runtime = %runtime_binary.display(), "agent runtime binary");
    let init_binary = match cfg.resolved_init_binary() {
        Ok(p) if p.exists() => {
            info!(init = %p.display(), "agent PID-1 init shim available");
            Some(p)
        }
        Ok(p) => {
            tracing::warn!(
                init = %p.display(),
                "lanting-init not found at resolved path — NamespaceSpawner will fail \
                 with a clear error if it is selected. Subprocess fallback unaffected."
            );
            None
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not resolve lanting-init path");
            None
        }
    };
    let reload_handles = ReloadHandles::from_config(&cfg);
    let allowed_origins = reload_handles.allowed_origins.clone();
    let models = reload_handles.models.clone();
    let workspace_browse = reload_handles.workspace_browse.clone();
    let dreaming_defaults = reload_handles.dreaming.clone();
    let channel_texts = reload_handles.channel_texts.clone();
    let transcription = reload_handles.transcription.clone();
    let video = reload_handles.video.clone();
    let images = reload_handles.images.clone();
    info!(
        allowed_origins = ?allowed_origins.load(),
        "webchat origin allowlist"
    );

    let admin_rpc = admin_rpc::AdminRpc::new();
    let start_locks = Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new()));
    for (provider, url) in &cfg.llm.base_url {
        info!(provider = %provider, url = %url, "provider calls go to [llm.base_url]");
        if config::is_plaintext_to_another_host(url) {
            warn!(
                provider = %provider,
                url = %url,
                "[llm.base_url] is plain http to another host: API keys cross the network unencrypted"
            );
        }
    }
    for (name, endpoint) in &cfg.llm.endpoints.0 {
        info!(
            endpoint = %name,
            api = endpoint.api.as_str(),
            url = %endpoint.target(),
            "[llm.endpoints] calls go there"
        );
        if config::is_plaintext_to_another_host(&endpoint.base_url) {
            warn!(
                endpoint = %name,
                url = %endpoint.base_url,
                "[llm.endpoints] is plain http to another host: prompts, replies and any key \
                 cross the network unencrypted"
            );
        }
    }
    for (backend, url) in cfg
        .search
        .base_url
        .iter()
        .map(|(b, u)| (b.as_str(), u))
        .chain(cfg.search.searxng_url.iter().map(|u| ("searxng", u)))
    {
        info!(backend, url = %url, "web searches go to [search]");
        if config::is_plaintext_to_another_host(url) {
            warn!(
                backend,
                url = %url,
                "[search] URL is plain http to another host: queries and keys cross the network unencrypted"
            );
        }
    }
    let search = Arc::new(web_search::WebSearch::new(cfg.search.clone(), &cfg.llm));
    let llm = Arc::new(cfg.llm.clone());
    secrets::set_protect_all(cfg.secrets.protect);
    // The CA protected agents' tools trust, beside the database: only
    // where the egress proxy runs, as only it puts values in.
    let opener = match (egress_proxy_pool, cfg.db_path.parent()) {
        (Some(_), Some(dir)) => match egress_tls::Opener::load_or_create(dir) {
            Ok(opener) => Some(Arc::new(opener)),
            Err(e) => {
                warn!(error = %format!("{e:#}"), "the egress proxy has no CA: protected secrets cannot be used");
                None
            }
        },
        _ => None,
    };
    let secret_store = secrets::SecretStore::new(db.clone(), keyring.clone())
        .with_multi_user(cfg.trust_header.enabled)
        .with_egress_ca(opener.as_ref().map(|o| o.ca_pem().to_string()));
    let state = AppState {
        db: db.clone(),
        bootstrap_user_id: user.id,
        passwords: login::Passwords::default(),
        trusted_proxies,
        identity,
        http: http.clone(),
        registry: registry.clone(),
        cron_scheduler: cron_scheduler.clone(),
        spawner,
        workspace_root: cfg.workspace_root.clone(),
        runtime_binary,
        init_binary,
        agent_socket_path: cfg.agent_socket_path.clone(),
        extra_mounts: extra_mounts.clone(),
        shared_skills: Arc::clone(&shared_skills),
        tmpfs_mounts: cfg.tmpfs_mounts.clone(),
        seccomp_allow_extra: cfg.seccomp.allow_extra.clone(),
        agent_dns: cfg.network.agent_dns.clone(),
        channels: reload_handles.channels.clone(),
        bindings: Arc::new(cfg.bindings.clone()),
        channel_router: channel_router_state.clone(),
        dm_reject_limiter: crate::api::channel::DmRejectLimiter::new(),
        invite_attempt_limiter: crate::api::channel::InviteAttemptLimiter::new(),
        webchat_router: webchat_router.clone(),
        allowed_origins,
        admin_rpc: admin_rpc.clone(),
        start_locks,
        keyring: keyring.clone(),
        secrets: secret_store.clone(),
        supervisor: supervisor::Supervisor::new(
            supervisor::RestartPolicy::default(),
            lanting_proto::LIVENESS_PING_INTERVAL,
        ),
        llm: Arc::clone(&llm),
        models: models.clone(),
        workspace_browse,
        tasks_enabled: reload_handles.tasks_enabled.clone(),
        dreaming: dreaming_defaults,
        channel_texts,
        transcription,
        video,
        images,
        config_path: config_path.clone(),
        models_write: Arc::new(tokio::sync::Mutex::new(())),
        search: Arc::clone(&search),
        people: people::People::new(db.clone(), registry.clone(), cfg.workspace_root.clone()),
    };
    let start: agent_requests::Starter = {
        let state = state.clone();
        Arc::new(move |user, agent| {
            let state = state.clone();
            Box::pin(async move {
                api::agents::ensure_running(&state, user, agent)
                    .await
                    .map_err(|e| e.to_string())
            })
        })
    };
    state.people.starts_with(Arc::clone(&start));
    match lanting_db::repo::person_requests::close_unfinished(&db).await {
        Ok(0) => {}
        Ok(n) => info!(n, "requests between people that a restart cut short ended"),
        Err(e) => warn!(error = %e, "could not end requests a restart cut short"),
    }

    // Background task: agent socket listener.
    //
    // The agent socket no longer carries a fixed `current_user` — LLM
    // calls are billed against the **agent's owner_id**, looked up
    // from the `agents` table when an `LlmRequest` frame arrives.
    // This is what makes multi-user lanting correct: agent A's calls
    // bill agent A's owner regardless of which HTTP user happens to
    // be online.
    tokio::spawn(async {
        match web_fetch::self_test().await {
            Ok(()) => info!("web_fetch page converter ready"),
            Err(e) => warn!(
                error = %e,
                "web_fetch page converter cannot run; every web_fetch will fail. A gateway not \
                 running as root needs user namespaces for it"
            ),
        }
    });
    let egress = if let Some(pool) = egress_proxy_pool {
        let proxy = egress_proxy::EgressProxy::new(
            db.clone(),
            webchat_router.clone(),
            cfg.trust_header.enabled,
            pool,
            secret_store.clone(),
            opener,
        );
        // Bound before any agent starts, so no other program holds the
        // one host port agents are let through to.
        let port = cfg.network.egress_proxy_port;
        let listener = egress_proxy::EgressProxy::bind(port)
            .await
            .with_context(|| format!("the egress proxy cannot listen on port {port}"))?;
        tokio::spawn(Arc::clone(&proxy).serve(listener));
        Some(proxy)
    } else {
        None
    };
    let socket_ctx = AgentSocketCtx {
        vision_refused: agent_socket::VisionRefused::default(),
        attachments: reload_handles.attachments.clone(),
        workspace_root: cfg.workspace_root.clone(),
        registry: registry.clone(),
        db: db.clone(),
        http,
        webchat_router,
        channel_router: channel_router_state.clone(),
        bindings: Arc::new(cfg.bindings.clone()),
        channels: reload_handles.channels.clone(),
        cron_scheduler: cron_scheduler.clone(),
        admin_rpc,
        agent_requests: agent_requests::Requests::default(),
        start,
        people: state.people.clone(),
        tasks_enabled: state.tasks_enabled.clone(),
        multi_user: cfg.trust_header.enabled,
        reply_streams: agent_socket::ReplyStreams::default(),
        chat_replies: agent_socket::ChatReplies::default(),
        llm,
        models,
        verify_peer_cgroup: isolated_agent_pool.is_some(),
        extra_mounts: extra_mounts.clone(),
        shared_skills: Arc::clone(&shared_skills),
        tmpfs_mounts: cfg.tmpfs_mounts.clone(),
        seccomp_allow_extra: cfg.seccomp.allow_extra.clone(),
        keyring: keyring.clone(),
        secrets: secret_store,
        search,
        fetch: Arc::new(
            web_fetch::WebFetch::new(cfg.fetch.clone()).context("building the web_fetch client")?,
        ),
        timezone_rate: Arc::new(web_search::UserRate::new(
            timezone::TOOL_PER_USER_PER_MINUTE,
        )),
        egress_proxy: egress_proxy_pool.map(|pool| (pool, cfg.network.egress_proxy_port)),
        transcription: reload_handles.transcription.clone(),
        transcribe_rate: Arc::new(web_search::UserRate::new(
            transcribe::TOOL_PER_USER_PER_MINUTE,
        )),
        video: reload_handles.video.clone(),
        video_rate: Arc::new(web_search::UserRate::new(video::TOOL_PER_USER_PER_MINUTE)),
        images: reload_handles.images.clone(),
        images_rate: Arc::new(web_search::UserRate::new(images::TOOL_PER_USER_PER_MINUTE)),
    };
    if let Some(proxy) = &egress {
        proxy.ask_in_apps(socket_ctx.clone());
    }
    // The operators are told of lines that end (issue #459).
    tokio::spawn(people::remind_lines(socket_ctx.clone()));
    // What someone's agent asked on, its owner sent (issue #459).
    {
        let ctx = socket_ctx.clone();
        state
            .people
            .prepares_with(Arc::new(move |id| people::prepare_sent(&ctx, id)));
    }
    // Background task: the reminders of tasks (issue #465).
    let tasks_task = tokio::spawn(tasks::remind(
        socket_ctx.clone(),
        state.tasks_enabled.clone(),
    ));
    let socket_path = cfg.agent_socket_path.clone();
    let socket_task = tokio::spawn(async move {
        if let Err(e) = agent_socket::run_listener(&socket_path, socket_ctx).await {
            error!(error = ?e, "agent socket listener crashed");
        }
    });

    // Agents: clear what an earlier run left, bring back the ones that
    // were running, and keep watching their liveness pings.
    supervisor::reconcile(&state).await;
    let liveness_task = tokio::spawn(supervisor::run_liveness_checks(state.clone()));
    let shutdown_state = state.clone();

    // Background task: heartbeat scheduler.
    let heartbeat = heartbeat::HeartbeatScheduler::new(
        registry.clone(),
        db.clone(),
        state.bindings.clone(),
        state.channels.clone(),
    );
    let heartbeat_task = tokio::spawn(async move {
        heartbeat.run().await;
    });

    // Background task: the dreaming schedule (issue #336).
    let dreaming_task = tokio::spawn(dreaming::run(state.clone()));

    // Background task: refreshing remote MCP servers' OAuth tokens (issue #234).
    let oauth_task = tokio::spawn(mcp_oauth::refresh_loop(
        state.secrets.clone(),
        state.registry.clone(),
    ));

    // Background task: cron scheduler.
    let cron_task = tokio::spawn(async move {
        cron_scheduler.run().await;
    });
    drop(db);

    // Background task: a look for a newer release, once a day (issue #236).
    let update_task = cfg
        .update_check
        .then(|| update_check::spawn(state.http.clone()));

    // Background task: config watcher.
    let reload_task = reload::spawn_watcher(config_path, cfg.clone(), reload_handles);

    let metrics_state = state.clone();
    let management = management();
    let dashboard = (!cfg.dashboard_listen.is_empty())
        .then(|| dashboard::router(management.clone(), state.clone()));
    let app = management
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            dashboard::named_host,
        ))
        .route("/ws/chat/{agent_id}", get(api::webchat_ws::handler))
        .route("/api/v1/channel", get(api::channel::handler))
        .route("/api/v1/channel/files", post(api::channel::upload))
        .route(
            "/api/v1/channel/files/{agent}/{file}",
            get(api::channel::file),
        )
        .route("/v1/llm/anthropic", post(api::llm::anthropic))
        // Called from outside, often through a proxy under another name:
        // not limited to this host's names (issue #236).
        .route(
            "/hooks/{id}",
            post(api::webhooks::call).layer(axum::extract::DefaultBodyLimit::max(
                api::webhooks::MAX_BODY_BYTES,
            )),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            dashboard::forwarded_prefix,
        ))
        .with_state(state)
        .layer(TraceLayer::new_for_http().make_span_with(
            dashboard::request_span as fn(&axum::extract::Request) -> tracing::Span,
        ));

    let addr: SocketAddr = cfg.listen.parse().context("parsing listen address")?;
    let listener = TcpListener::bind(addr).await.context("binding listener")?;
    let signals = count_stop_signals();
    let dashboard_task = match dashboard {
        Some(dashboard) => {
            let addr: SocketAddr = cfg
                .dashboard_listen
                .parse()
                .context("parsing dashboard_listen")?;
            match TcpListener::bind(addr).await {
                Ok(listener) => {
                    info!(%addr, "serving the dashboard");
                    let service = dashboard.into_make_service_with_connect_info::<SocketAddr>();
                    let stop = stop_signals(signals.clone(), 1);
                    Some(tokio::spawn(async move {
                        if let Err(e) = axum::serve(listener, service)
                            .with_graceful_shutdown(stop)
                            .await
                        {
                            warn!(error = %e, "the dashboard stopped serving");
                        }
                    }))
                }
                // The API matters more; a dashboard from an older release may
                // still hold the port until its process is stopped.
                Err(e) => {
                    warn!(
                        %addr,
                        error = %e,
                        "cannot serve the dashboard on dashboard_listen (is an older dashboard \
                         process still running there?); serving the API without it"
                    );
                    None
                }
            }
        }
        None => None,
    };
    let metrics_task = if cfg.metrics_listen.is_empty() {
        None
    } else {
        let addr: SocketAddr = cfg
            .metrics_listen
            .parse()
            .context("parsing metrics_listen")?;
        // Metrics are not worth stopping the gateway for: a port taken
        // (by another exporter, say) is said, and the rest runs.
        match TcpListener::bind(addr).await {
            Ok(listener) => {
                if !addr.ip().is_loopback() {
                    warn!(
                        %addr,
                        "serving metrics beyond this host: anyone who can reach metrics_listen \
                         reads them"
                    );
                }
                info!(%addr, "serving metrics at /metrics");
                let service = Router::new()
                    .route("/metrics", get(metrics::handler))
                    .with_state(metrics_state);
                let stop = stop_signals(signals.clone(), 1);
                Some(tokio::spawn(async move {
                    if let Err(e) = axum::serve(listener, service)
                        .with_graceful_shutdown(stop)
                        .await
                    {
                        warn!(error = %e, "metrics stopped being served");
                    }
                }))
            }
            Err(e) => {
                warn!(%addr, error = %e, "cannot serve metrics on metrics_listen; running without them");
                None
            }
        }
    };
    let serve = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stop_signals(signals.clone(), 1));
    // A second signal stops waiting for open HTTP requests as well.
    tokio::select! {
        served = std::future::IntoFuture::into_future(serve) => served.context("serving HTTP")?,
        () = stop_signals(signals.clone(), 2) => {
            warn!("signalled again; not waiting for open HTTP requests");
        }
    }

    if let Some(task) = metrics_task {
        task.abort();
    }
    if let Some(task) = update_task {
        task.abort();
    }
    if let Some(mut task) = dashboard_task {
        tokio::select! {
            _ = &mut task => {}
            () = stop_signals(signals.clone(), 2) => task.abort(),
        }
    }
    // No new ticks, and no liveness verdicts on agents that are leaving.
    for task in [
        liveness_task,
        heartbeat_task,
        dreaming_task,
        cron_task,
        oauth_task,
        tasks_task,
    ] {
        task.abort();
        let _ = task.await;
    }
    // The agent socket stays up while agents finish their turns. A second
    // stop signal stops waiting for them.
    supervisor::drain(
        &shutdown_state,
        supervisor::DRAIN_LIMIT,
        stop_signals(signals, 2),
    )
    .await;
    supervisor::shut_down(&shutdown_state).await;
    socket_task.abort();
    let _ = socket_task.await;
    reload_task.abort();
    let _ = reload_task.await;
    Ok(())
}

/// What anyone may send, before they signed in.
fn few_bytes() -> axum::extract::DefaultBodyLimit {
    axum::extract::DefaultBodyLimit::max(8 * 1024)
}

/// The management API, served on `listen` and under the dashboard's `/api`.
fn management() -> Router<AppState> {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/auth/info", get(auth::info))
        .route("/me", get(api::me::get))
        .route("/me/language", put(api::me::language_put))
        .route("/me/theme", put(api::me::theme_put))
        .route(
            "/me/timezone",
            get(api::me::timezone_get).put(api::me::timezone_put),
        )
        .route("/me/audit-log", get(api::audit::list_for_self))
        .route("/me/password", put(api::login::change_password))
        .route(
            "/me/sessions",
            get(api::login::sessions).delete(api::login::end_other_sessions),
        )
        .route(
            "/me/sessions/{id}",
            axum::routing::delete(api::login::end_session),
        )
        .route("/login", post(api::login::sign_in).layer(few_bytes()))
        .route("/login/out", post(api::login::sign_out))
        .route("/login/link", post(api::login::link).layer(few_bytes()))
        .route(
            "/login/link/password",
            post(api::login::link_password).layer(few_bytes()),
        )
        .route("/settings/login", get(api::login::settings))
        .route("/settings/login/on", post(api::login::turn_on))
        .route("/settings/login/off", post(api::login::turn_off))
        .route(
            "/people",
            get(api::login::people).post(api::login::add_person),
        )
        .route("/tasks", get(api::tasks::list).post(api::tasks::send))
        .route("/tasks/waiting", get(api::tasks::waiting))
        .route("/tasks/{id}/answer", post(api::tasks::answer))
        .route("/tasks/{id}/withdraw", post(api::tasks::withdraw))
        .route("/tasks/{id}/reopen", post(api::tasks::reopen))
        .route("/tasks/{id}/remind", post(api::tasks::remind))
        .route("/tasks/drafts/{batch}/send", post(api::tasks::send_draft))
        .route("/tasks/drafts/{batch}/drop", post(api::tasks::drop_draft))
        .route(
            "/tasks/answer-drafts/{id}/send",
            post(api::tasks::send_answer_draft),
        )
        .route(
            "/tasks/answer-drafts/{id}/drop",
            post(api::tasks::drop_answer_draft),
        )
        .route(
            "/settings/tasks",
            get(api::tasks::switch_get).put(api::tasks::switch_put),
        )
        .route("/requests", get(api::requests::list))
        .route("/requests/waiting", get(api::requests::waiting))
        .route("/requests/{id}", delete(api::requests::withdraw))
        .route("/requests/{id}/release", post(api::requests::release))
        .route(
            "/requests/{id}/files/{file}",
            get(api::requests::file).delete(api::requests::drop_file),
        )
        .route("/requests/{id}/decision", post(api::requests::decide))
        .route("/requests/allowed/{user}", delete(api::requests::disallow))
        .route("/people/{id}/link", post(api::login::person_link))
        .route("/people/{id}/disabled", put(api::login::disable_person))
        .route(
            "/people/{id}/reach",
            put(api::login::set_reach).get(api::login::person_reach),
        )
        .route(
            "/people/lines",
            get(api::login::lines).post(api::login::add_line),
        )
        .route("/people/lines/{id}", delete(api::login::remove_line))
        .route("/people/tree", get(api::login::tree))
        .route("/people/lines/{id}/keep", post(api::login::keep_line))
        .route("/teams/{id}/lead", put(api::login::team_lead))
        .route("/teams/{id}/open", put(api::login::team_open))
        .route(
            "/me/domains",
            get(api::search::me_get).put(api::search::me_put),
        )
        .route("/search", get(api::search::status))
        .route("/commands", get(commands::list))
        .route(
            "/llm/models",
            get(api::models::get).put(api::models::put),
        )
        .route(
            "/credentials",
            get(api::credentials::list).post(api::credentials::create),
        )
        .route(
            "/credentials/{id}",
            patch(api::credentials::update).delete(api::credentials::delete),
        )
        .route("/agents", get(api::agents::list).post(api::agents::create))
        .route(
            "/agents/{id}",
            get(api::agents::get)
                .patch(api::agents::patch)
                .delete(api::agents::delete),
        )
        .route("/agents/{id}/start", post(api::agents::start))
        .route("/agents/{id}/stop", post(api::agents::stop))
        .route("/agents/{id}/main", put(api::agents::make_main))
        .route(
            "/agents/{id}/cron",
            get(api::cron::list).post(api::cron::create),
        )
        .route(
            "/agents/{id}/cron/{job_id}",
            patch(api::cron::update).delete(api::cron::delete),
        )
        .route("/agents/{id}/cron/{job_id}/runs", get(api::cron::list_runs))
        .route("/agents/{id}/cron/{job_id}/run", post(api::cron::run_now))
        .route(
            "/agents/{id}/webhooks",
            get(api::webhooks::list).post(api::webhooks::create),
        )
        .route(
            "/agents/{id}/webhooks/{hook}",
            patch(api::webhooks::update).delete(api::webhooks::delete),
        )
        .route("/agents/{id}/conversation", get(api::conversation::list))
        .route("/agents/{id}/chats", get(api::conversation::chats))
        .route("/agents/{id}/search", get(api::conversation::search))
        .route("/agents/{id}/models", get(api::models::for_agent))
        .route("/llm/models/check", post(api::models::check))
        .route(
            "/agents/{id}/chats/{chat}",
            patch(api::conversation::chat_patch).delete(api::conversation::chat_delete),
        )
        .route(
            "/agents/{id}/chats/{chat}/branch",
            post(api::conversation::chat_branch),
        )
        .route(
            "/agents/{id}/chats/{chat}/files",
            get(api::conversation::changed_files).post(api::conversation::restore_files),
        )
        .route(
            "/agents/{id}/chats/{chat}/restores",
            get(api::conversation::restores),
        )
        .route(
            "/agents/{id}/chats/{chat}/turns/{turn}/trace",
            get(api::conversation::turn_trace),
        )
        .route(
            "/agents/{id}/bootstrap",
            get(api::bootstrap::get).put(api::bootstrap::put),
        )
        .route(
            "/agents/{id}/mcp",
            get(api::mcp::get).patch(api::mcp::patch),
        )
        .route(
            "/agents/{id}/mcp/{server}/oauth",
            post(api::mcp::connect).delete(api::mcp::disconnect),
        )
        .route(mcp_oauth::CALLBACK_PATH, get(api::mcp::callback))
        .route("/agents/{id}/secrets", get(api::secrets::list))
        .route(
            "/agents/{id}/secrets/{name}",
            put(api::secrets::set).delete(api::secrets::remove),
        )
        .route(
            "/agents/{id}/secrets/{name}/hosts",
            put(api::secrets::put_hosts),
        )
        .route(
            "/agents/{id}/secrets/{name}/places",
            put(api::secrets::put_places),
        )
        .route("/agents/{id}/shell-env", put(api::secrets::put_shell_env))
        .route(
            "/settings/secrets",
            get(api::secrets::settings_get).put(api::secrets::settings_put),
        )
        .route(
            "/agents/{id}/web",
            get(api::search::agent_get).patch(api::search::agent_patch),
        )
        .route(
            "/agents/{id}/approvals",
            get(api::approvals::get).put(api::approvals::put),
        )
        .route(
            "/agents/{id}/titles",
            get(api::agents::titles_get).put(api::agents::titles_put),
        )
        .route(
            "/agents/{id}/capabilities",
            get(api::agents::capabilities_get).put(api::agents::capabilities_put),
        )
        .route(
            "/agents/{id}/access",
            get(api::agents::access_get).put(api::agents::access_put),
        )
        .route(
            "/agents/{id}/files",
            // The handler reads the body itself, up to its limit, once it
            // knows who is sending.
            post(api::files::upload).get(api::files::inbox_file),
        )
        .route("/agents/{id}/outbox", get(api::files::sent))
        .route("/agents/{id}/workspace", get(api::files::workspace_list))
        .route("/agents/{id}/pairing", post(api::channel::pairing_create))
        .route(
            "/agents/{id}/channel-access",
            get(api::channel::channel_access_get),
        )
        .route(
            "/agents/{id}/channel-access/invites",
            post(api::channel::channel_invite_create),
        )
        .route(
            "/agents/{id}/channel-access/invites/{invite}",
            axum::routing::delete(api::channel::channel_invite_revoke),
        )
        .route(
            "/agents/{id}/channel-access/senders",
            post(api::channel::channel_sender_allow).delete(api::channel::channel_sender_remove),
        )
        .route(
            "/agents/{id}/channel-access/policy",
            axum::routing::put(api::channel::channel_policy_set),
        )
        .route(
            "/agents/{id}/channel-access/refused",
            axum::routing::delete(api::channel::channel_refusal_forget),
        )
        .route("/agents/{id}/channel-chats", get(api::conversation::channel_chats))
        .route(
            "/agents/{id}/chats/{chat}/move",
            post(api::conversation::chat_move),
        )
        .route(
            "/me/channel-links",
            get(api::channel::links_list).delete(api::channel::links_remove),
        )
        .route("/agents/{id}/workspace/file", get(api::files::workspace_file))
        .route(
            "/agents/{id}/workspace/access",
            get(api::files::access_get).put(api::files::access_put),
        )
        .route(
            "/settings/media",
            get(api::media::get),
        )
        .route(
            "/settings/media/{what}",
            axum::routing::put(api::media::put),
        )
        .route("/settings/media/{what}/check", post(api::media::check))
        .route(
            "/settings/workspace",
            get(api::files::browse_get).put(api::files::browse_put),
        )
        .route(
            "/settings/dreaming",
            get(api::memory::dreaming_defaults_get).put(api::memory::dreaming_defaults_put),
        )
        .route("/agents/{id}/outbox/{file}", get(api::files::download))
        .route("/agents/{id}/memory", get(api::memory::list))
        .route(
            "/agents/{id}/memory/{key}",
            axum::routing::delete(api::memory::forget).put(api::memory::save),
        )
        .route(
            "/agents/{id}/memory/{key}/undo",
            axum::routing::post(api::memory::undo),
        )
        .route(
            "/agents/{id}/memory/{key}/visibility",
            axum::routing::put(api::memory::set_visibility),
        )
        .route("/agents/{id}/pages", get(api::memory::pages_list))
        .route(
            "/agents/{id}/pages/{slug}",
            get(api::memory::page_get)
                .put(api::memory::page_put)
                .delete(api::memory::page_delete),
        )
        .route(
            "/agents/{id}/dreaming",
            get(api::memory::dreaming).post(api::memory::dream),
        )
        .route(
            "/agents/{id}/dreaming/proposals/{proposal}",
            post(api::memory::decide_proposal),
        )
        .route("/skills", get(api::skills::shared))
        .route("/skills/rules", axum::routing::put(api::skills::set_rules))
        .route(
            "/skills/packages",
            post(api::skills::shared_upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route("/skills/packages/fetch", post(api::skills::shared_fetch))
        .route(
            "/skills/packages/{package}",
            axum::routing::delete(api::skills::shared_dismiss),
        )
        .route(
            "/skills/packages/{package}/install",
            post(api::skills::shared_install),
        )
        .route(
            "/skills/dirs/{dir}",
            axum::routing::delete(api::skills::shared_remove),
        )
        .route("/agents/{id}/skills", get(api::skills::list))
        .route(
            "/agents/{id}/skills/packages",
            post(api::skills::package_upload).layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            "/agents/{id}/skills/packages/fetch",
            post(api::skills::package_fetch),
        )
        .route(
            "/agents/{id}/skills/packages/{package}",
            axum::routing::delete(api::skills::package_dismiss),
        )
        .route(
            "/agents/{id}/skills/packages/{package}/install",
            post(api::skills::package_install),
        )
        .route(
            "/agents/{id}/skills/dirs/{dir}",
            axum::routing::delete(api::skills::remove),
        )
        .route("/agents/{id}/skills/{name}/pin", post(api::skills::pin))
        .route("/agents/{id}/skills/{name}/unpin", post(api::skills::unpin))
        .route(
            "/agents/{id}/curator/reports",
            get(api::skills::curator_reports),
        )
        // Team management surface (admin views).
        .route("/teams", get(api::teams::list).post(api::teams::create))
        .route(
            "/teams/{id}",
            get(api::teams::get)
                .patch(api::teams::patch)
                .delete(api::teams::delete),
        )
        .route("/teams/{id}/agents", get(api::teams::list_agents))
        .route("/teams/{id}/usage", get(api::teams::usage))
        .route("/usage", get(api::usage::usage))
        .route("/teams/{id}/audit-log", get(api::audit::list_for_team))
        .route(
            "/teams/{id}/members",
            get(api::members::list).post(api::members::add),
        )
        .route(
            "/teams/{id}/members/{user_id}",
            patch(api::members::patch).delete(api::members::remove),
        )
        .route(
            "/teams/{id}/roles",
            get(api::roles::list).post(api::roles::create),
        )
        .route(
            "/teams/{id}/roles/{role_id}",
            patch(api::roles::patch).delete(api::roles::delete),
        )
        .route(
            "/teams/{id}/credentials",
            get(api::team_credentials::list).post(api::team_credentials::create),
        )
        .route(
            "/teams/{id}/credentials/{cred_id}",
            patch(api::team_credentials::update).delete(api::team_credentials::delete),
        )
}

/// Where an isolated gateway marks that it owns this host's agent cgroup
/// root and egress chain.
const HOST_LOCK: &str = "/run/lanting-gateway.lock";

/// Locks that keep a second gateway from touching what a running one owns:
/// its database, its agent socket (a separate config key), and, when agents
/// run isolated (`host` is `Some`), this host's `/sys/fs/cgroup/lanting` and
/// `LANTING-AGENT-EGRESS`, which every isolated gateway shares whatever its
/// config.
fn instance_locks(
    db_path: &std::path::Path,
    socket_path: &std::path::Path,
    host: Option<&std::path::Path>,
) -> anyhow::Result<Vec<std::fs::File>> {
    let db_lock = lock_path_for(db_path);
    let mut locks = vec![instance_lock(
        &db_lock,
        &format!("the database {}", db_path.display()),
    )?];
    let socket_lock = lock_path_for(socket_path);
    if socket_lock != db_lock {
        // The listener creates this directory too, but only later; it may
        // be on a tmpfs that is empty after a reboot.
        if let Some(dir) = socket_lock.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        locks.push(instance_lock(
            &socket_lock,
            &format!("the agent socket {}", socket_path.display()),
        )?);
    }
    let Some(host) = host else {
        return Ok(locks);
    };
    match instance_lock(
        host,
        "agent isolation on this host (/sys/fs/cgroup/lanting, LANTING-AGENT-EGRESS)",
    ) {
        Ok(lock) => locks.push(lock),
        Err(e) if e.is::<LockHeld>() => return Err(e),
        // A lock file that cannot be opened (read-only or missing /run):
        // say that a second isolated gateway is not stopped here rather
        // than refuse a start that worked before.
        Err(e) => warn!(
            lock = %host.display(),
            error = %format!("{e:#}"),
            "could not take the host lock; nothing stops a second isolated gateway on this \
             host from killing this one's agents"
        ),
    }
    Ok(locks)
}

/// The host lock applies to gateways that isolate agents, which only root
/// can do.
fn host_lock() -> Option<&'static std::path::Path> {
    let isolated = cfg!(target_os = "linux")
        && !matches!(std::env::var("LANTING_SPAWNER").as_deref(), Ok("subprocess"))
        // SAFETY: geteuid has no preconditions and cannot fail.
        && unsafe { libc::geteuid() } == 0;
    isolated.then(|| std::path::Path::new(HOST_LOCK))
}

/// Another gateway holds the lock (as opposed to the lock file being
/// unusable).
#[derive(Debug)]
struct LockHeld(String);

impl std::fmt::Display for LockHeld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LockHeld {}

fn lock_path_for(path: &std::path::Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    path.with_file_name(name)
}

/// Lock `path` for as long as the returned file is open, recording this
/// process's pid in it, or fail naming the pid that holds it. A symlink is
/// not followed, so a planted link cannot make root truncate another file.
fn instance_lock(path: &std::path::Path, what: &str) -> anyhow::Result<std::fs::File> {
    use std::io::{Read as _, Seek as _, Write as _};

    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o644).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options
        .open(path)
        .map_err(anyhow::Error::from)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            let mut holder = String::new();
            let _ = file.read_to_string(&mut holder);
            let stop = match holder.trim() {
                "" => {
                    "stop it first (`systemctl stop lanting` or `lanting gateway stop`)".to_string()
                }
                pid => format!(
                    "stop it first (`systemctl stop lanting`, `lanting gateway stop`, or `kill {pid}` \
                     for one started in a shell)"
                ),
            };
            let holder = match holder.trim() {
                "" => "unknown pid".to_string(),
                pid => format!("pid {pid}"),
            };
            return Err(LockHeld(format!(
                "another lanting gateway ({holder}) is already running for {what}; {stop}. Lock: {}",
                path.display()
            ))
            .into());
        }
        Err(std::fs::TryLockError::Error(e)) => {
            return Err(e).with_context(|| format!("locking {}", path.display()));
        }
    }
    file.set_len(0)
        .and_then(|()| file.rewind())
        .and_then(|()| writeln!(file, "{}", std::process::id()))
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(file)
}

/// Pick the agent spawner: [`lanting_spawner::namespace::NamespaceSpawner`]
/// (namespaces + Landlock + seccomp + cgroup v2) on Linux. If it cannot
/// initialise, startup fails instead of silently running agents without
/// isolation; `LANTING_SPAWNER=subprocess` explicitly selects the unisolated
/// [`SubprocessSpawner`] for dev boxes and CI. Returns the isolated agent
/// pool CIDR, or `None` when agents are unisolated.
#[cfg(target_os = "linux")]
/// Split the network config into the IPv4 DNS servers agents may query
/// and the addresses they may reach despite the private-range block.
/// A malformed `agent_private_access` entry stops the gateway: guessing
/// would either block what the operator wanted open or open more.
fn isolation_exceptions(
    network: &config::NetworkConfig,
) -> anyhow::Result<(Vec<String>, Vec<String>)> {
    let mut dns = Vec::new();
    for server in &network.agent_dns {
        if matches!(
            lanting_spawner::network::parse_ipv4_net(server),
            Some((_, 32))
        ) {
            dns.push(server.clone());
        } else {
            warn!(
                server,
                "network.agent_dns entry is not an IPv4 address; agents cannot reach it"
            );
        }
    }
    let mut reachable = Vec::new();
    for entry in &network.agent_private_access {
        match lanting_spawner::network::parse_ipv4_net(entry) {
            // Multicast and reserved space (224.0.0.0 and up) is never a
            // useful destination for agents.
            Some((addr, prefix)) if prefix > 0 && addr.octets()[0] < 224 => {
                reachable.push(entry.clone());
            }
            _ => anyhow::bail!(
                "network.agent_private_access entry {entry:?} must be an IPv4 address or \
                 a.b.c.d/n CIDR with n > 0"
            ),
        }
    }
    Ok((dns, reachable))
}

#[cfg(target_os = "linux")]
fn nat_failure_hint(e: &lanting_spawner::network::NetworkError) -> &'static str {
    use lanting_spawner::network::NetworkError;
    match e {
        NetworkError::Unavailable(_) => {
            "install iptables (nft or legacy backend), iproute2 (`ip`) and util-linux \
             (`nsenter`), e.g. `apt-get install iptables iproute2 util-linux`; `lanting doctor` \
             checks for them"
        }
        NetworkError::PermissionDenied(_) => "run the gateway as root (CAP_NET_ADMIN)",
        _ => "see the error; the gateway needs working `iptables` and `ip` as root",
    }
}

/// The spawner, the agent pool when agents are isolated, and the pool
/// again when agent networking (and so the egress proxy) is in place.
type Spawning = (
    Arc<dyn AgentSpawner>,
    Option<String>,
    Option<lanting_spawner::network::AgentSubnetPool>,
);

fn select_spawner(network: &config::NetworkConfig) -> anyhow::Result<Spawning> {
    if matches!(
        std::env::var("LANTING_SPAWNER").as_deref(),
        Ok("subprocess")
    ) {
        warn!(
            "agent spawner: SubprocessSpawner (forced via LANTING_SPAWNER=subprocess); agents run \
             WITHOUT namespace, Landlock-at-spawn or cgroup isolation"
        );
        return Ok((Arc::new(SubprocessSpawner::new()), None, None));
    }

    #[cfg(target_os = "linux")]
    {
        use lanting_spawner::namespace::NamespaceSpawner;
        // Agents refuse to start without Landlock; refuse here instead, so
        // the operator sees one clear error rather than agents that exit
        // right after starting.
        let allow_no_landlock = std::env::var("LANTING_ALLOW_NO_LANDLOCK").as_deref() == Ok("1");
        match std::fs::read_to_string("/sys/kernel/security/lsm") {
            Ok(lsms) if !lsms.split(',').any(|m| m.trim() == "landlock") && !allow_no_landlock => {
                anyhow::bail!(
                    "Landlock is not enabled in this kernel (needs 5.13+ with landlock in the \
                     lsm= list), so agents would run without filesystem restriction; enable it, \
                     or set LANTING_ALLOW_NO_LANDLOCK=1 to run them anyway"
                );
            }
            Ok(_) => {}
            Err(e) => warn!(
                error = %e,
                "could not read /sys/kernel/security/lsm; each agent checks Landlock itself"
            ),
        }
        use lanting_spawner::network::AgentSubnetPool;
        // Parse the operator's pool CIDR. Bad config = warn + default.
        let pool = match AgentSubnetPool::parse(&network.agent_pool_cidr) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(
                    cidr = %network.agent_pool_cidr,
                    error = %e,
                    "invalid agent_pool_cidr; falling back to 10.42.0.0/16"
                );
                AgentSubnetPool::default()
            }
        };
        // Refuse to start if the pool conflicts with an existing host
        // route — VPN, Docker bridge, k8s pod network. Better a hard
        // fail at startup than silent breakage at first agent spawn.
        if let Err(e) = pool.refuse_on_route_conflict() {
            tracing::error!(
                error = %e,
                "agent pool conflicts with host routing; refusing to start. \
                 Edit `[network] agent_pool_cidr` in gateway config and retry."
            );
            std::process::exit(2);
        }
        let mut egress_proxy_pool = None;
        match NamespaceSpawner::try_init_with_pool(pool) {
            Ok(mut s) => {
                info!(pool_cidr = %pool.cidr(), "agent spawner: NamespaceSpawner (cgroup v2 isolation)");
                // Per-agent network. Idempotent
                // host-wide setup: MASQUERADE + FORWARD rules +
                // ip_forward sysctl, all targeting the operator-
                // configured pool. Failure is non-fatal — agents that
                // don't need outbound still work.
                let (dns, reachable) = isolation_exceptions(network)?;
                match lanting_spawner::network::ensure_global_nat(
                    &pool,
                    &dns,
                    &reachable,
                    Some(network.egress_proxy_port),
                ) {
                    Ok(primary) => {
                        s.set_network_ready();
                        egress_proxy_pool = Some(pool);
                        info!(primary_iface = %primary, pool_cidr = %pool.cidr(), "per-agent NAT ready");
                    }
                    Err(e) => {
                        tracing::error!(
                            error = %e,
                            fix = nat_failure_hint(&e),
                            "global NAT setup failed; EVERY agent will spawn WITHOUT outbound \
                             network until the gateway restarts with this fixed. Tools needing \
                             the internet (shell downloads, browser pack, network MCP) will surface \
                             their own errors at use time."
                        );
                    }
                }
                // GC orphaned veth-h-* interfaces from previous gateway
                // runs (clean shutdown reaps them via netns destruction;
                // crash / SIGKILL paths leak them). At startup we hold
                // the pid file lock — no other gateway is alive — so any
                // existing veth-h-* is by definition stale.
                match lanting_spawner::network::gc_orphaned_veth() {
                    Ok(0) => {}
                    Ok(n) => info!(
                        reaped = n,
                        "garbage-collected orphan veth from previous run"
                    ),
                    Err(e) => tracing::warn!(error = %e, "veth GC failed; orphans will accumulate"),
                }
                Ok((Arc::new(s), Some(pool.cidr()), egress_proxy_pool))
            }
            Err(e) => Err(anyhow::anyhow!(
                "agent isolation is unavailable: {e}. Run the gateway as root (directly or via \
                 contrib/systemd/lanting.service) on a cgroup v2 host, or set LANTING_SPAWNER=subprocess \
                 to run agents WITHOUT isolation (dev only)"
            )),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = network;
        anyhow::bail!(
            "agent isolation requires Linux; set LANTING_SPAWNER=subprocess to run agents WITHOUT \
             isolation (dev only)"
        )
    }
}

/// Refuse to start when the gateway is bound to a non-loopback address
/// without explicit trust-header opt-in. lanting does no
/// authentication itself; if you expose it raw to the network you've
/// turned it into an open relay for whichever LLM credentials live
/// in the database. This guard is the loudest no lanting can give.
///
/// Returns Ok in two cases:
/// - listen address is loopback (127/8 or `[::1]`) — any config goes
/// - trust_header.enabled is true (or `LANTING_TRUST_HEADER=1` was set,
///   which the config loader already merged in)
///
/// Walk the credentials table once at startup; for any row whose
/// stored bytes don't carry the age header, encrypt them in place
/// with the operator's `KeyRing`. Idempotent: a second run sees only
/// already-encrypted rows and is a no-op. Returns the count of rows
/// that needed migration so the boot log can surface it.
///
/// Why per-row UPDATE instead of one big transaction: row count is
/// small (single-digit-to-tens for typical lanting deployments), and
/// per-row commits keep partial failures recoverable — if the
/// gateway gets SIGKILL'd mid-migration, the next boot picks up
/// whichever rows are still plaintext.
async fn encrypt_legacy_credential_rows(
    db: &SqlitePool,
    ring: &keyring::KeyRing,
) -> anyhow::Result<u64> {
    use sqlx::Row as _;
    let rows: Vec<(String, Vec<u8>)> = sqlx::query("SELECT id, api_key FROM credentials")
        .fetch_all(db)
        .await?
        .into_iter()
        .map(|r| (r.get::<String, _>("id"), r.get::<Vec<u8>, _>("api_key")))
        .collect();
    let mut migrated = 0u64;
    for (id, bytes) in rows {
        if keyring::is_age_ciphertext(&bytes) {
            continue;
        }
        let ciphertext = ring
            .seal(&bytes)
            .await
            .with_context(|| format!("encrypting credential row {id}"))?;
        sqlx::query("UPDATE credentials SET api_key = ?1 WHERE id = ?2")
            .bind(ciphertext)
            .bind(&id)
            .execute(db)
            .await?;
        migrated += 1;
    }
    Ok(migrated)
}

fn enforce_listen_safety(listen: &str, trust_header_enabled: bool) -> anyhow::Result<()> {
    if trust_header_enabled {
        if !is_loopback(listen) {
            tracing::info!(
                listen,
                "non-loopback listen with trust_header enabled — gateway is \
                 expecting a reverse proxy to set the identity header. The gateway will \
                 NOT authenticate users itself; ensure the proxy is the only \
                 way packets reach this address."
            );
        }
        return Ok(());
    }
    if is_loopback(listen) {
        return Ok(());
    }
    anyhow::bail!(
        "gateway is configured to listen on {listen} (not loopback) but \
         trust_header is disabled. Exposing it without an upstream proxy + \
         trust_header would let any caller act as the bootstrap user, and a \
         password of the dashboard's own login (`lanting login on`) cross the \
         network in the clear: that one also wants a proxy on this host in \
         front.\n\
         \n\
         Fix: set [trust_header] enabled = true in config.toml \
         (or LANTING_TRUST_HEADER=1 in the env), put a reverse proxy that \
         sets the identity header in front of the gateway, and provision users \
         via `lanting user add --external-id <value> --display-name \"...\"`."
    );
}

/// Treat 127.0.0.0/8, ::1, and the unspecified-loopback variants as
/// loopback. Anything that parses as a non-loopback IP is a hard
/// error in `enforce_listen_safety`. Hostnames (the literal string
/// `"localhost"` is fine) get a string match.
fn is_loopback(listen: &str) -> bool {
    use std::net::SocketAddr;
    if let Ok(addr) = listen.parse::<SocketAddr>() {
        return addr.ip().is_loopback();
    }
    // Fall back to host-string matching for hostname:port forms.
    let host = listen.rsplit_once(':').map_or(listen, |(h, _)| h);
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

const BANNER: &str = r" _   _
| | | | __ ___   ___ __
| |_| |/ _` \ \ / / '_ \
|  _  | (_| |\ V /| | | |
|_| |_|\__,_| \_/ |_| |_|

";

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // rmcp's OAuth logs authorization codes at debug: never past info.
    let filter = match "rmcp::transport::auth=info".parse() {
        Ok(directive) => filter.add_directive(directive),
        Err(_) => filter,
    };
    tracing_subscriber::registry()
        .with(filter)
        .with(fmt::layer())
        .init();
}

async fn healthz(State(state): State<AppState>) -> Response {
    match sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(&state.db)
        .await
    {
        Ok(_) => (StatusCode::OK, "ok").into_response(),
        Err(e) => {
            error!(error = %e, "healthz: database probe failed");
            (StatusCode::SERVICE_UNAVAILABLE, "db error").into_response()
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_second_gateway_on_the_same_lock_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = lock_path_for(&dir.path().join("lanting.db"));
        assert_eq!(path, dir.path().join("lanting.db.lock"));
        let first = instance_lock(&path, "the database x").expect("first");
        let err = instance_lock(&path, "the database x")
            .expect_err("second")
            .to_string();
        let pid = std::process::id();
        assert!(
            err.contains(&format!("pid {pid}"))
                && err.contains(&format!("kill {pid}"))
                && err.contains("database x"),
            "{err}"
        );
        drop(first);
        drop(instance_lock(&path, "the database x").expect("free again"));
    }

    #[test]
    fn gateways_sharing_a_socket_or_the_host_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let d = dir.path();
        let host = d.join("host.lock");
        let first = instance_locks(&d.join("a.db"), &d.join("a.sock"), Some(&host)).expect("a");
        assert_eq!(first.len(), 3);

        let socket = instance_locks(&d.join("b.db"), &d.join("a.sock"), None)
            .expect_err("same socket")
            .to_string();
        assert!(socket.contains("agent socket"), "{socket}");
        let isolated = instance_locks(&d.join("c.db"), &d.join("c.sock"), Some(&host))
            .expect_err("same host")
            .to_string();
        assert!(isolated.contains("agent isolation"), "{isolated}");
        // Gateways that do not isolate agents only need their own data.
        drop(instance_locks(&d.join("d.db"), &d.join("d.sock"), None).expect("other data"));
        drop(first);
        drop(instance_locks(&d.join("c.db"), &d.join("c.sock"), Some(&host)).expect("freed"));
    }

    #[test]
    fn the_socket_directory_is_created_for_its_lock() {
        let dir = tempfile::tempdir().expect("tempdir");
        let d = dir.path();
        let locks = instance_locks(&d.join("a.db"), &d.join("run/lanting/agent.sock"), None)
            .expect("starts");
        assert_eq!(locks.len(), 2);
        assert!(d.join("run/lanting/agent.sock.lock").exists());
    }

    #[test]
    fn an_unusable_host_lock_does_not_stop_the_gateway() {
        let dir = tempfile::tempdir().expect("tempdir");
        let d = dir.path();
        let missing = d.join("no-such-dir/host.lock");
        let locks =
            instance_locks(&d.join("a.db"), &d.join("a.sock"), Some(&missing)).expect("starts");
        assert_eq!(locks.len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_lock_file_is_not_followed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("precious");
        std::fs::write(&target, "keep").expect("write");
        let link = dir.path().join("lanting.db.lock");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        assert!(instance_lock(&link, "x").is_err());
        assert_eq!(std::fs::read_to_string(&target).expect("read"), "keep");
    }

    #[test]
    fn loopback_addresses_pass() {
        assert!(is_loopback("127.0.0.1:8080"));
        assert!(is_loopback("localhost:8080"));
        assert!(is_loopback("[::1]:8080"));
        assert!(is_loopback("127.5.6.7:1234"));
    }

    #[test]
    fn external_addresses_fail() {
        assert!(!is_loopback("0.0.0.0:8080"));
        assert!(!is_loopback("192.168.1.5:8080"));
        assert!(!is_loopback("example.com:80"));
    }

    #[test]
    fn external_listen_without_trust_is_an_error() {
        let r = enforce_listen_safety("0.0.0.0:8080", false);
        assert!(r.is_err());
        let msg = format!("{:#}", r.unwrap_err());
        assert!(msg.contains("trust_header"), "{msg}");
    }

    #[test]
    fn external_listen_with_trust_passes() {
        assert!(enforce_listen_safety("0.0.0.0:8080", true).is_ok());
    }

    #[test]
    fn loopback_listen_passes_either_way() {
        assert!(enforce_listen_safety("127.0.0.1:8080", false).is_ok());
        assert!(enforce_listen_safety("127.0.0.1:8080", true).is_ok());
    }
}

/// Count the stop signals the gateway receives: Ctrl-C, SIGTERM, and
/// SIGHUP (the terminal running `lanting start` closed). The handlers are
/// installed once, here, so a signal that arrives while shutdown is busy
/// elsewhere is still counted.
#[allow(
    clippy::expect_used,
    reason = "startup-only signal handler installation"
)]
fn count_stop_signals() -> tokio::sync::watch::Receiver<u32> {
    let (count, signals) = tokio::sync::watch::channel(0_u32);
    #[cfg(unix)]
    {
        use signal::unix::{SignalKind, signal as listen};
        let mut interrupt = listen(SignalKind::interrupt()).expect("install SIGINT handler");
        let mut terminate = listen(SignalKind::terminate()).expect("install SIGTERM handler");
        let mut hangup = listen(SignalKind::hangup()).expect("install SIGHUP handler");
        tokio::spawn(async move {
            loop {
                let name = tokio::select! {
                    _ = interrupt.recv() => "ctrl-c",
                    _ = terminate.recv() => "SIGTERM",
                    _ = hangup.recv() => "SIGHUP",
                };
                count.send_modify(|n| *n += 1);
                info!(signal = name, "received {name}, shutting down");
            }
        });
    }
    #[cfg(not(unix))]
    tokio::spawn(async move {
        while signal::ctrl_c().await.is_ok() {
            count.send_modify(|n| *n += 1);
            info!("received ctrl-c, shutting down");
        }
    });
    signals
}

/// Resolves once the gateway has received `n` stop signals.
async fn stop_signals(mut signals: tokio::sync::watch::Receiver<u32>, n: u32) {
    if signals.wait_for(|count| *count >= n).await.is_err() {
        std::future::pending::<()>().await;
    }
}
