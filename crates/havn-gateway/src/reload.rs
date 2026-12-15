//! Config reload — gateway side of spec §8.4.
//!
//! At a high level:
//!
//! 1. A debounced fs-notify watcher observes the gateway's config file.
//! 2. On every settled change, the watcher reparses the file. Parse errors
//!    don't roll back the running config — the previous snapshot stays
//!    authoritative until the next valid edit.
//! 3. Old vs new is JSON-diffed into a flat list of changed dot-paths.
//! 4. Each path is matched against the static [`RULES`] table (longest
//!    prefix wins; unmatched paths default to `Restart`).
//! 5. Hot paths are applied in place via [`ReloadHandles::apply_hot`]. Restart
//!    paths are *reported*, not acted on: havn does not restart itself.
//!
//! Every `Restart` path is a deploy-time constant — `listen`, `db_path`, the
//! socket/workspace paths, the runtime binary — that an operator only changes
//! during a deliberate redeploy. A gateway that self-execs to apply them would
//! orphan every running agent, so instead the watcher logs exactly which
//! deploy-time fields changed and that they take effect on the next
//! `havn gateway restart`. This mirrors how nginx / PostgreSQL / systemd-managed
//! services treat the restart-only subset of their config: surface it, let the
//! operator (or their supervisor) restart.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;
use serde_json::Value;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use crate::config::GatewayConfig;

/// One row in the static rule table. Order doesn't matter — match is by
/// longest-matching prefix.
#[derive(Debug, Clone, Copy)]
pub struct ReloadRule {
    pub prefix: &'static str,
    pub kind: ReloadKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadKind {
    /// Hot-reload: in-place update with no service interruption.
    Hot,
    /// Restart required: the path touches state that can't be safely changed
    /// in a running process (listen address, db path, …).
    Restart,
    /// Path is intentionally ignored. Reserved for fields whose changes
    /// don't affect runtime behaviour (formatting, comments, …); no current
    /// rule uses this variant but it's kept so adding such rules later is a
    /// one-line change instead of a re-design.
    #[allow(
        dead_code,
        reason = "reserved for spec-driven additions like skills.* = none"
    )]
    None,
}

/// Static rule table — see spec §8.4.
///
/// We list more-specific paths first by convention, but the matcher picks the
/// longest-prefix match regardless of declaration order.
pub const RULES: &[ReloadRule] = &[
    ReloadRule {
        prefix: "allowed_origins",
        kind: ReloadKind::Hot,
    },
    // New config fields default to "restart required". `[[bindings]]` stays
    // restart-class (spec §3.5): an agent's routing is fixed while it runs.
    // `[channels]` is hot (issue #273): who may reach a bot is set from the
    // dashboard too, and an account's adapter uses a new token ref when it
    // next connects.
    ReloadRule {
        prefix: "channels",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "llm.models",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "llm.default_model",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "llm.title_model",
        kind: ReloadKind::Hot,
    },
    // The proxy calls the endpoints it started with (issue #232); a model
    // list naming others is not taken until a restart.
    ReloadRule {
        prefix: "llm.endpoints",
        kind: ReloadKind::Restart,
    },
    ReloadRule {
        prefix: "workspace.browse",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "tasks.enabled",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "dreaming",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "secrets",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "channel_texts",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "transcription",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "video",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "images",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "attachments",
        kind: ReloadKind::Hot,
    },
    ReloadRule {
        prefix: "reload",
        kind: ReloadKind::Restart,
    },
    ReloadRule {
        prefix: "listen",
        kind: ReloadKind::Restart,
    },
    ReloadRule {
        prefix: "db_path",
        kind: ReloadKind::Restart,
    },
    ReloadRule {
        prefix: "agent_socket_path",
        kind: ReloadKind::Restart,
    },
    ReloadRule {
        prefix: "workspace_root",
        kind: ReloadKind::Restart,
    },
    ReloadRule {
        prefix: "runtime_binary",
        kind: ReloadKind::Restart,
    },
];

/// Plan derived from a single config diff.
#[allow(
    clippy::struct_field_names,
    reason = "field names mirror ReloadKind variants"
)]
#[derive(Debug, Default, Clone)]
pub struct ReloadPlan {
    pub hot_paths: Vec<String>,
    pub restart_paths: Vec<String>,
    pub ignored_paths: Vec<String>,
}

impl ReloadPlan {
    pub fn build(diff_paths: &[String]) -> Self {
        let mut plan = Self::default();
        for path in diff_paths {
            match longest_match(path, RULES).kind {
                ReloadKind::Hot => plan.hot_paths.push(path.clone()),
                ReloadKind::Restart => plan.restart_paths.push(path.clone()),
                ReloadKind::None => plan.ignored_paths.push(path.clone()),
            }
        }
        plan
    }
}

fn longest_match(path: &str, rules: &[ReloadRule]) -> ReloadRule {
    rules
        .iter()
        .copied()
        .filter(|r| path == r.prefix || path.starts_with(&format!("{}.", r.prefix)))
        .max_by_key(|r| r.prefix.len())
        .unwrap_or(ReloadRule {
            prefix: "",
            kind: ReloadKind::Restart,
        })
}

/// Recursively diff two JSON values; produce a flat list of dot-path strings
/// where they differ. Map keys are joined with `.`; arrays are compared as a
/// whole (any element change emits the whole array's path). Matches spec §8.4
/// rule grammar — rules pivot on top-level config field names.
pub fn diff_paths(old: &Value, new: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk(old, new, "", &mut out);
    out.sort();
    out.dedup();
    out
}

fn walk(old: &Value, new: &Value, prefix: &str, out: &mut Vec<String>) {
    if old == new {
        return;
    }
    match (old, new) {
        (Value::Object(o), Value::Object(n)) => {
            let keys: BTreeSet<&String> = o.keys().chain(n.keys()).collect();
            for k in keys {
                let next_prefix = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                let null = Value::Null;
                let ov = o.get(k).unwrap_or(&null);
                let nv = n.get(k).unwrap_or(&null);
                walk(ov, nv, &next_prefix, out);
            }
        }
        _ => out.push(prefix.to_string()),
    }
}

/// Hot-reloadable handles `AppState` shares with the watcher. Add new fields
/// here when adding new hot paths to [`RULES`].
#[derive(Clone)]
pub struct ReloadHandles {
    pub allowed_origins: Arc<ArcSwap<Vec<String>>>,
    pub models: Arc<ArcSwap<crate::model_catalog::ModelCatalog>>,
    /// `[workspace] browse`.
    pub workspace_browse: Arc<std::sync::atomic::AtomicBool>,
    /// `[tasks] enabled`.
    pub tasks_enabled: Arc<std::sync::atomic::AtomicBool>,
    /// `[dreaming]`.
    pub dreaming: Arc<ArcSwap<crate::dreaming::Defaults>>,
    /// `[channel_texts]`.
    pub channel_texts: Arc<ArcSwap<crate::config::ChannelTexts>>,
    /// `[transcription]`.
    pub transcription: Arc<ArcSwap<Option<crate::transcribe::Transcription>>>,
    /// `[video]`.
    pub video: Arc<ArcSwap<Option<crate::video::Video>>>,
    /// `[images]`.
    pub images: Arc<ArcSwap<Option<crate::images::Images>>>,
    /// `[attachments]`.
    pub attachments: Arc<ArcSwap<crate::config::AttachmentLimits>>,
    /// `[channels]`: the accounts and who may reach them.
    pub channels: Arc<ArcSwap<std::collections::BTreeMap<String, crate::config::ChannelEntry>>>,
    /// `[llm.endpoints]` as the gateway started with them, which a reloaded
    /// model list may name.
    pub endpoints: Arc<crate::config::Endpoints>,
}

impl ReloadHandles {
    pub fn from_config(cfg: &GatewayConfig) -> Self {
        Self {
            allowed_origins: Arc::new(ArcSwap::from_pointee(cfg.allowed_origins.clone())),
            models: Arc::new(ArcSwap::from_pointee(cfg.llm.catalog())),
            workspace_browse: Arc::new(std::sync::atomic::AtomicBool::new(cfg.workspace.browse)),
            tasks_enabled: Arc::new(std::sync::atomic::AtomicBool::new(cfg.tasks.enabled)),
            dreaming: Arc::new(ArcSwap::from_pointee(cfg.dreaming.clamped())),
            channel_texts: Arc::new(ArcSwap::from_pointee(cfg.channel_texts.clone())),
            transcription: Arc::new(ArcSwap::from_pointee(cfg.transcription.clone())),
            video: Arc::new(ArcSwap::from_pointee(cfg.video.clone())),
            images: Arc::new(ArcSwap::from_pointee(cfg.images.clone())),
            attachments: Arc::new(ArcSwap::from_pointee(cfg.attachments.clone())),
            channels: Arc::new(ArcSwap::from_pointee(cfg.channels.clone())),
            endpoints: Arc::new(cfg.llm.endpoints.clone()),
        }
    }

    /// Apply a hot-reload set: swap the underlying values for any field
    /// whose dot-path appears in `paths`.
    pub fn apply_hot(&self, new: &GatewayConfig, paths: &[String]) {
        for path in paths {
            if path.starts_with("allowed_origins") {
                self.allowed_origins
                    .store(Arc::new(new.allowed_origins.clone()));
                info!(
                    new_count = new.allowed_origins.len(),
                    "hot-reloaded allowed_origins"
                );
            } else if path.starts_with("llm.models")
                || path.starts_with("llm.default_model")
                || path.starts_with("llm.title_model")
            {
                let catalog = new.llm.catalog();
                // Of the endpoints the proxy runs with: an endpoint added,
                // removed or changed since takes a restart.
                if let Err(e) = catalog.validate(&self.endpoints) {
                    warn!(
                        error = %e,
                        "the model list was not reloaded: it needs [llm.endpoints] the gateway \
                         does not run yet; run `havn gateway restart` to apply it"
                    );
                    continue;
                }
                info!(
                    models = catalog.models.len(),
                    default = ?catalog.default_entry().map(|m| m.id.as_str()),
                    "hot-reloaded the model list"
                );
                self.models.store(Arc::new(catalog));
            } else if path.starts_with("transcription") {
                self.transcription
                    .store(Arc::new(new.transcription.clone()));
                info!(
                    on = new.transcription.is_some(),
                    "hot-reloaded the transcription of audio"
                );
            } else if path.starts_with("video") {
                self.video.store(Arc::new(new.video.clone()));
                info!(
                    on = new.video.is_some(),
                    "hot-reloaded the model that watches videos"
                );
            } else if path.starts_with("images") {
                // Of the endpoints the proxy runs with, as for the models.
                if let Some(Err(e)) = new.images.as_ref().map(|i| i.check(&self.endpoints)) {
                    warn!(
                        error = %e,
                        "[images] was not reloaded: it needs [llm.endpoints] the gateway does not \
                         run yet; run `havn gateway restart` to apply it"
                    );
                    continue;
                }
                self.images.store(Arc::new(new.images.clone()));
                info!(
                    on = new.images.is_some(),
                    "hot-reloaded the model that makes pictures"
                );
            } else if path.starts_with("channels") {
                let mut waiting = Vec::new();
                self.channels.rcu(|running| {
                    let (merged, left) = crate::config::with_policies_of(running, &new.channels);
                    waiting = left;
                    Arc::new(merged)
                });
                info!("hot-reloaded who may reach the channel accounts");
                if !waiting.is_empty() {
                    warn!(
                        accounts = ?waiting,
                        "channel accounts were added, dropped or given another adapter_token_ref; \
                         run `havn gateway restart` to apply that"
                    );
                }
            } else if path.starts_with("attachments") {
                self.attachments.store(Arc::new(new.attachments.clone()));
                info!(limits = ?new.attachments, "hot-reloaded the limits of attachments");
            } else if path.starts_with("channel_texts") {
                new.warn_channel_texts();
                self.channel_texts
                    .store(Arc::new(new.channel_texts.clone()));
                info!("hot-reloaded the channel bots' texts");
            } else if path.starts_with("secrets") {
                crate::secrets::set_protect_all(new.secrets.protect);
                info!(
                    protect = new.secrets.protect,
                    "hot-reloaded whether every agent's secrets are protected; agents get it at \
                     their next start"
                );
            } else if path.starts_with("dreaming") {
                let defaults = new.dreaming.clamped();
                self.dreaming.store(Arc::new(defaults));
                info!(
                    every_hours = defaults.every_hours,
                    idle_minutes = defaults.idle_minutes,
                    "hot-reloaded the dreaming defaults"
                );
            } else if path.starts_with("tasks") {
                self.tasks_enabled
                    .store(new.tasks.enabled, std::sync::atomic::Ordering::Relaxed);
                info!(enabled = new.tasks.enabled, "hot-reloaded tasks");
            } else if path.starts_with("workspace") {
                self.workspace_browse
                    .store(new.workspace.browse, std::sync::atomic::Ordering::Relaxed);
                info!(
                    browse = new.workspace.browse,
                    "hot-reloaded workspace browsing"
                );
            } else {
                warn!(path, "hot path has no live applier — silently ignored");
            }
        }
    }
}

/// Spawn the watcher task. Returns immediately; the task runs forever or
/// until the channel from the underlying notify watcher closes.
pub fn spawn_watcher(
    config_path: PathBuf,
    initial: GatewayConfig,
    handles: ReloadHandles,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(e) = run_watcher(config_path, initial, handles).await {
            error!(error = ?e, "config watcher terminated with error");
        }
    })
}

async fn run_watcher(
    config_path: PathBuf,
    initial: GatewayConfig,
    handles: ReloadHandles,
) -> anyhow::Result<()> {
    use notify::{EventKind, RecursiveMode, Watcher};

    info!(path = %config_path.display(), "config watcher starting");
    let (notify_tx, mut notify_rx) = mpsc::unbounded_channel::<notify::Result<notify::Event>>();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = notify_tx.send(res);
    })?;
    // Watch the parent directory — many editors write a tempfile then rename,
    // which fires a Remove on the original path. Watching the dir catches both.
    let watch_target = config_path
        .parent()
        .map_or_else(|| config_path.clone(), std::path::Path::to_path_buf);
    watcher.watch(&watch_target, RecursiveMode::NonRecursive)?;

    let mut current = initial;
    let mut last_known_good = current.clone();

    let debounce = Duration::from_millis(u64::from(current.reload.debounce_ms.max(1)));

    loop {
        // Wait for any event referencing our config path.
        let Some(event) = notify_rx.recv().await else {
            warn!("notify channel closed; watcher exiting");
            return Ok(());
        };
        let Ok(event) = event else {
            continue;
        };
        let touches_us = event.paths.iter().any(|p| p == &config_path);
        if !touches_us {
            continue;
        }
        if !matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
        ) {
            continue;
        }

        // Drain any further events that arrive within the debounce window.
        // Editors typically emit a flurry of Create+Modify+Remove during save.
        let deadline = tokio::time::Instant::now() + debounce;
        while tokio::time::timeout_at(deadline, notify_rx.recv())
            .await
            .is_ok()
        {}

        match GatewayConfig::load_from(&config_path).map(|mut new_cfg| {
            // Defaults that follow trust_header follow the running gateway's too,
            // which HAVN_TRUST_HEADER may have turned on.
            new_cfg.settle_defaults(new_cfg.trust_header.enabled || current.trust_header.enabled);
            new_cfg
        }) {
            Ok(new_cfg) => {
                let old_v = serde_json::to_value(&current).unwrap_or(Value::Null);
                let new_v = serde_json::to_value(&new_cfg).unwrap_or(Value::Null);
                let changed = diff_paths(&old_v, &new_v);
                if changed.is_empty() {
                    debug!("config touched but content unchanged — ignoring");
                    continue;
                }
                let plan = ReloadPlan::build(&changed);
                debug!(?changed, hot = ?plan.hot_paths, restart = ?plan.restart_paths, "config change");

                // Apply hot paths in place.
                if !plan.hot_paths.is_empty() {
                    handles.apply_hot(&new_cfg, &plan.hot_paths);
                }

                // Report restart-only (deploy-time) paths to the operator. We
                // do not restart the gateway ourselves — these take effect on
                // the next `havn gateway restart`.
                if !plan.restart_paths.is_empty() {
                    warn!(
                        paths = ?plan.restart_paths,
                        "config changed deploy-time settings; run `havn gateway restart` to apply them"
                    );
                }

                current = new_cfg.clone();
                last_known_good = new_cfg;
            }
            Err(e) => {
                warn!(error = %e, snapshot = "rolling back to last known good", "config parse failed");
                // Last-known-good is the running config; we just don't update it.
                // Log enough detail that the operator can fix the file.
                let _ = &last_known_good; // explicitly preserved
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    // `run_watcher` watches the config's directory and compares each
    // event's paths with the config path: an editor's save (a temporary
    // file renamed over it) must name that path exactly.
    #[tokio::test]
    async fn a_save_by_rename_is_reported_at_the_config_path() {
        use notify::{RecursiveMode, Watcher};

        let dir = tempfile::tempdir().expect("dir");
        let config_path = dir.path().join("config.toml");
        std::fs::write(&config_path, "a = 1\n").expect("write");
        let (tx, mut rx) = mpsc::unbounded_channel::<notify::Result<notify::Event>>();
        let mut watcher = notify::recommended_watcher(move |res| {
            let _ = tx.send(res);
        })
        .expect("watcher");
        watcher
            .watch(dir.path(), RecursiveMode::NonRecursive)
            .expect("watch");
        let temporary = dir.path().join(".config.toml.tmp");
        std::fs::write(&temporary, "a = 2\n").expect("write");
        std::fs::rename(&temporary, &config_path).expect("rename");
        let seen = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(event) = rx.recv().await {
                if event.is_ok_and(|e| e.paths.iter().any(|p| p == &config_path)) {
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(seen, Ok(true), "no event named {}", config_path.display());
    }

    #[test]
    fn diff_paths_finds_top_level_change() {
        let a = json!({ "listen": "127.0.0.1:8080", "trust_header": { "enabled": false } });
        let b = json!({ "listen": "0.0.0.0:8080", "trust_header": { "enabled": false } });
        assert_eq!(diff_paths(&a, &b), vec!["listen".to_string()]);
    }

    #[test]
    fn diff_paths_finds_nested_change() {
        let a = json!({ "trust_header": { "enabled": false, "allowed_proxies": [] } });
        let b = json!({ "trust_header": { "enabled": true, "allowed_proxies": [] } });
        assert_eq!(diff_paths(&a, &b), vec!["trust_header.enabled".to_string()]);
    }

    #[test]
    fn diff_paths_finds_addition_and_removal() {
        let a = json!({ "x": 1 });
        let b = json!({ "y": 2 });
        let mut paths = diff_paths(&a, &b);
        paths.sort();
        assert_eq!(paths, vec!["x", "y"]);
    }

    #[test]
    fn diff_paths_array_change_emits_whole_field() {
        let a = json!({ "allowed_origins": ["http://a"] });
        let b = json!({ "allowed_origins": ["http://a", "http://b"] });
        assert_eq!(diff_paths(&a, &b), vec!["allowed_origins".to_string()]);
    }

    #[test]
    fn longest_match_picks_more_specific_rule() {
        // gateway.allowed_origins is a hot path even though "gateway" alone
        // would be restart-only (had we kept that rule).
        let r = longest_match("allowed_origins", RULES);
        assert_eq!(r.kind, ReloadKind::Hot);
    }

    #[test]
    fn unknown_path_defaults_to_restart() {
        let r = longest_match("invented.path", RULES);
        assert_eq!(r.kind, ReloadKind::Restart);
    }

    #[test]
    fn plan_routes_paths_by_kind() {
        let plan = ReloadPlan::build(&[
            "allowed_origins".to_string(),
            "listen".to_string(),
            "channels.telegram.accounts".to_string(),
            "totally_unknown".to_string(),
        ]);
        assert_eq!(
            plan.hot_paths,
            vec!["allowed_origins", "channels.telegram.accounts"]
        );
        assert_eq!(plan.restart_paths, vec!["listen", "totally_unknown"]);
    }

    #[test]
    fn plan_separates_hot_from_deploy_time_paths() {
        // The watcher applies hot_paths in place and only reports
        // restart_paths to the operator — no self-restart. bindings edits
        // are restart-class (spec §3.5).
        let plan = ReloadPlan::build(&[
            "allowed_origins".into(),
            "bindings".into(),
            "listen".into(),
            "db_path".into(),
        ]);
        assert_eq!(plan.hot_paths, vec!["allowed_origins"]);
        assert_eq!(plan.restart_paths, vec!["bindings", "listen", "db_path"]);
    }

    #[test]
    fn handles_apply_hot_swaps_the_channel_accounts() {
        let mut cfg = GatewayConfig::default();
        cfg.channels.insert(
            "telegram".into(),
            crate::config::ChannelEntry {
                accounts: vec![crate::config::ChannelAccount {
                    id: "bot".into(),
                    adapter_token_ref: "secret:channel:telegram:bot".into(),
                    dm_policy: crate::config::DmPolicy::Allowlist,
                    allow_from: Vec::new(),
                    admins: Vec::new(),
                    bot_username: None,
                    group_policy: crate::config::GroupPolicy::Off,
                    allow_groups: Vec::new(),
                }],
            },
        );
        let handles = ReloadHandles::from_config(&cfg);
        let mut new_cfg = cfg.clone();
        let account = &mut new_cfg
            .channels
            .get_mut("telegram")
            .expect("telegram")
            .accounts[0];
        account.group_policy = crate::config::GroupPolicy::Allowlist;
        account.dm_policy = crate::config::DmPolicy::Open;
        let plan = ReloadPlan::build(&["channels.telegram.accounts".to_string()]);
        assert!(plan.restart_paths.is_empty());
        handles.apply_hot(&new_cfg, &plan.hot_paths);
        let now = handles.channels.load_full();
        let account = &now["telegram"].accounts[0];
        assert_eq!(account.group_policy, crate::config::GroupPolicy::Allowlist);
        assert_eq!(account.dm_policy, crate::config::DmPolicy::Open);
    }

    #[test]
    fn handles_apply_hot_swaps_the_video_model() {
        let cfg = GatewayConfig::default();
        let handles = ReloadHandles::from_config(&cfg);
        assert!(handles.video.load().is_none());
        let mut edited = cfg.clone();
        edited.video = Some(crate::video::Video::Model {
            model: "openrouter:google/gemini-3.8-flash".into(),
            max_mb: 20,
        });
        let plan = ReloadPlan::build(&["video".to_string()]);
        assert!(plan.restart_paths.is_empty());
        handles.apply_hot(&edited, &plan.hot_paths);
        assert_eq!(*handles.video.load_full(), edited.video);
    }

    #[test]
    fn handles_apply_hot_swaps_allowed_origins() {
        let cfg = GatewayConfig::default();
        let handles = ReloadHandles::from_config(&cfg);

        let mut new_cfg = cfg.clone();
        new_cfg.allowed_origins = vec!["https://example.com".into()];
        handles.apply_hot(&new_cfg, &["allowed_origins".to_string()]);

        let live = handles.allowed_origins.load();
        assert_eq!(&**live, &vec!["https://example.com".to_string()]);
    }

    #[test]
    fn channel_texts_apply_in_place() {
        let old = GatewayConfig::default();
        let new: GatewayConfig =
            toml::from_str("[channel_texts.telegram.acme-bot]\nwelcome = \"欢迎\"\n")
                .expect("config");
        let handles = ReloadHandles::from_config(&old);
        let plan = ReloadPlan::build(&diff_paths(
            &serde_json::to_value(&old).expect("old"),
            &serde_json::to_value(&new).expect("new"),
        ));
        assert!(plan.restart_paths.is_empty(), "{:?}", plan.restart_paths);
        handles.apply_hot(&new, &plan.hot_paths);
        assert_eq!(
            handles.channel_texts.load()["telegram"]["acme-bot"]
                .welcome
                .as_deref(),
            Some("欢迎")
        );
    }

    #[test]
    fn workspace_browsing_applies_in_place() {
        let old = GatewayConfig::default();
        let mut new = GatewayConfig::default();
        new.workspace.browse = true;
        let handles = ReloadHandles::from_config(&old);
        let plan = ReloadPlan::build(&diff_paths(
            &serde_json::to_value(&old).expect("old"),
            &serde_json::to_value(&new).expect("new"),
        ));
        assert_eq!(plan.hot_paths, ["workspace.browse"]);
        assert!(plan.restart_paths.is_empty(), "{:?}", plan.restart_paths);
        handles.apply_hot(&new, &plan.hot_paths);
        assert!(
            handles
                .workspace_browse
                .load(std::sync::atomic::Ordering::Relaxed)
        );
    }

    #[test]
    fn model_list_changes_apply_in_place() {
        let old = GatewayConfig::default();
        let handles = ReloadHandles::from_config(&old);
        let mut new = old.clone();
        new.llm.models = vec![crate::model_catalog::ModelEntry {
            id: "openai:gpt-5".into(),
            label: None,
            max_output_tokens: None,
            vision: None,
            video: None,
            thinking: None,
            context_window: None,
            fallback: Vec::new(),
            price: None,
        }];
        new.llm.default_model = Some("openai:gpt-5".into());
        new.llm.title_model = Some("openai:gpt-5".into());
        let changed = diff_paths(
            &serde_json::to_value(&old).unwrap(),
            &serde_json::to_value(&new).unwrap(),
        );
        let plan = ReloadPlan::build(&changed);
        assert!(plan.restart_paths.is_empty(), "{changed:?}");
        handles.apply_hot(&new, &plan.hot_paths);
        assert_eq!(*handles.models.load_full(), new.llm.catalog());
    }

    #[test]
    fn endpoints_take_a_restart_and_a_list_of_others_waits_for_it() {
        let old = GatewayConfig::default();
        let handles = ReloadHandles::from_config(&old);
        let mut new = old.clone();
        new.llm.endpoints.0.insert(
            "ollama".into(),
            crate::config::Endpoint {
                api: crate::config::EndpointApi::Openai,
                base_url: "http://127.0.0.1:11434/v1".into(),
                command: None,
            },
        );
        new.llm.models = vec![serde_json::from_value(json!({"id": "ollama:qwen3"})).unwrap()];
        let changed = diff_paths(
            &serde_json::to_value(&old).unwrap(),
            &serde_json::to_value(&new).unwrap(),
        );
        let plan = ReloadPlan::build(&changed);
        assert_eq!(
            plan.restart_paths,
            vec!["llm.endpoints.ollama"],
            "{changed:?}"
        );
        assert_eq!(plan.hot_paths, vec!["llm.models"]);
        handles.apply_hot(&new, &plan.hot_paths);
        assert_eq!(
            *handles.models.load_full(),
            old.llm.catalog(),
            "not taken before the restart"
        );

        // Started with the endpoint, the list is taken.
        let mut running = old.clone();
        running.llm.endpoints = new.llm.endpoints.clone();
        let handles = ReloadHandles::from_config(&running);
        handles.apply_hot(&new, &plan.hot_paths);
        assert_eq!(*handles.models.load_full(), new.llm.catalog());
    }
}
