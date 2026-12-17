//! Secrets for an agent's tools (issue #233): the gateway's half.
//!
//! The owner sets and removes them on the dashboard; the agent asks for
//! one it lacks with the `secret_request` tool, and the owner enters the
//! value there, never in a chat. Values are kept in `agent_secrets`,
//! encrypted with the gateway's `LANTING_AGE_KEY` as credentials are.
//!
//! [`SecretStore`] is the one place a value is read: the runtime gets
//! every value of its agent (in `Welcome`, and again on each change),
//! resolves `secret:<name>` in MCP server env and the shell environment,
//! and redacts the values in tool output and its log. Values are
//! decrypted once per agent and kept in memory (each age decryption runs
//! scrypt for about a second); a change goes to the database and to the
//! kept copy under the same lock.
//!
//! Protected (phase 2: `[secrets] protect` for every agent, or the agent's
//! `protect_secrets`), the runtime gets a [`placeholder`] for each value
//! and never the value; its network goes through the egress proxy, which
//! puts the value in place of the placeholder only in HTTPS requests to
//! the hosts the secret is bound to ([`SecretStore::bound`]). It applies
//! from the agent's next start, as its network and its tools' trust of the
//! proxy's CA are set then. The OAuth access tokens of its remote MCP
//! servers are held the same way (issue #412): a placeholder each, drawn
//! at random when the runtime starts (its tools, which can work out the
//! agent's id, cannot make one), which the proxy puts the token in for, as
//! it is then, in requests to the server's host.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use lanting_core::AgentId;
use lanting_core::secret_ref::{self, SecretRef};
use lanting_db::repo::agent_secrets::{self, Was};
use lanting_db::repo::agents::Agent;
use lanting_proto::{GatewayToAgent, GatewayToolCall, GatewayToolSpec, Secrets};
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::Mutex;
use tracing::warn;

use crate::agent_registry::AgentRegistry;
use crate::egress_tls::{Place, Places};
use crate::keyring::KeyRing;

pub const TOOL_NAME: &str = "secret_request";

/// Largest value of a secret (a PEM key fits).
pub const MAX_VALUE_BYTES: usize = 16 * 1024;
/// Characters of the reason the agent gives for asking.
const MAX_REASON_CHARS: usize = 500;
/// Variables in an agent's shell environment, at most.
pub const MAX_SHELL_ENV: usize = 64;
/// Characters of a shell variable's name, and bytes of its value.
const MAX_ENV_NAME_CHARS: usize = 128;
const MAX_ENV_VALUE_BYTES: usize = 4096;
/// Variables the runtime sets for tool processes itself.
const RESERVED_ENV: [&str; 8] = [
    "HOME",
    "XDG_CACHE_HOME",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

type Values = BTreeMap<String, String>;

/// What an agent's runtime was given when it started.
#[derive(Debug, Clone, Default)]
struct Held {
    /// Placeholders, not values.
    protected: bool,
    /// While protected, the remote MCP servers whose OAuth token it holds a
    /// placeholder for, by name.
    oauth: BTreeMap<String, HeldToken>,
}

/// A remote MCP server's OAuth token as a protected runtime holds it.
#[derive(Debug, Clone)]
struct HeldToken {
    /// The URL the token was given for.
    url: String,
    /// Its host, as the egress proxy names it.
    host: String,
    placeholder: String,
}

/// The agents' secrets: the database, and the values decrypted so far.
#[derive(Clone)]
pub struct SecretStore {
    db: SqlitePool,
    keyring: Option<KeyRing>,
    /// Per agent, its values once read; each slot's lock serializes the
    /// agent's reads and changes.
    slots: Arc<Mutex<HashMap<AgentId, Arc<Mutex<Option<Values>>>>>>,
    /// The OAuth tokens of agents' remote MCP servers (issue #234).
    oauth: crate::mcp_oauth::OAuthGrants,
    /// Policies are clamped to their owners' (`trust_header`).
    multi_user: bool,
    /// Per agent, what its runtime was given when it started: what it is
    /// sent, and what the proxy puts values in for, until it starts again.
    started: Arc<std::sync::Mutex<HashMap<AgentId, Held>>>,
    /// The egress proxy's CA, which protected agents' tools trust; `None`
    /// when the proxy cannot open connections.
    egress_ca: Option<String>,
}

impl std::fmt::Debug for SecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretStore")
            .field("encrypts", &self.keyring.is_some())
            .finish_non_exhaustive()
    }
}

impl SecretStore {
    pub fn new(db: SqlitePool, keyring: Option<KeyRing>) -> Self {
        Self {
            oauth: crate::mcp_oauth::OAuthGrants::new(db.clone(), keyring.clone()),
            db,
            keyring,
            slots: Arc::default(),
            multi_user: false,
            started: Arc::default(),
            egress_ca: None,
        }
    }

    /// Protected agents' tools trust `ca`, the egress proxy's.
    #[must_use]
    pub fn with_egress_ca(mut self, ca: Option<String>) -> Self {
        self.egress_ca = ca;
        self
    }

    /// Whether protection works here: the egress proxy runs and can open
    /// connections.
    pub fn can_protect(&self) -> bool {
        self.egress_ca.is_some()
    }

    fn started(&self) -> std::sync::MutexGuard<'_, HashMap<AgentId, Held>> {
        self.started
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether the agent's runtime was given placeholders when it last
    /// started; `None` when it has not started since the gateway did.
    pub fn protected_now(&self, agent_id: AgentId) -> Option<bool> {
        self.started().get(&agent_id).map(|held| held.protected)
    }

    /// What the agent's runtime holds placeholders for, while it does.
    fn held(&self, agent_id: AgentId) -> Option<Held> {
        self.started()
            .get(&agent_id)
            .filter(|held| held.protected)
            .cloned()
    }

    /// Whether the egress proxy looks into the agent's tunnels to `host`: a
    /// secret with a value is bound to it, or a remote MCP server whose
    /// OAuth token the runtime holds a placeholder for is there, whether or
    /// not it has a token now (one connected again is put in on that
    /// tunnel).
    pub async fn binds(&self, agent_id: AgentId, host: &str) -> bool {
        let Some(held) = self.held(agent_id) else {
            return false;
        };
        if held.oauth.values().any(|token| token.host == host) {
            return true;
        }
        match agent_secrets::list(&self.db, agent_id).await {
            Ok(rows) => rows.iter().any(|row| {
                row.value_ciphertext.is_some() && row.hosts.iter().any(|bound| bound == host)
            }),
            Err(e) => {
                warn!(%agent_id, error = %e, "could not read the agent's secrets for the egress proxy");
                false
            }
        }
    }

    /// The agent's secrets the egress proxy puts in requests to `host`:
    /// none unless its runtime holds placeholders. With them, the OAuth
    /// access tokens of its remote MCP servers at `host`, as they are now.
    pub async fn bound(&self, agent_id: AgentId, host: &str) -> Vec<crate::egress_tls::Bound> {
        let Some(held) = self.held(agent_id) else {
            return Vec::new();
        };
        let mut bound = self.secrets_bound(agent_id, host).await;
        for (server, token) in &held.oauth {
            if token.host != host {
                continue;
            }
            if let Some(value) = self.oauth.access_token(agent_id, server, &token.url).await {
                bound.push(crate::egress_tls::Bound {
                    name: format!("mcp:{server}"),
                    placeholder: token.placeholder.clone(),
                    value,
                    places: Places::Credential,
                });
            }
        }
        bound
    }

    /// The agent's secrets bound to `host`, with their values and where
    /// they go. One whose places do not read goes nowhere, its value still
    /// hidden and its placeholder refused.
    async fn secrets_bound(&self, agent_id: AgentId, host: &str) -> Vec<crate::egress_tls::Bound> {
        let rows = match agent_secrets::list(&self.db, agent_id).await {
            Ok(rows) => rows,
            Err(e) => {
                warn!(%agent_id, error = %e, "could not read the agent's secrets for the egress proxy");
                return Vec::new();
            }
        };
        let names: Vec<(String, Places)> = rows
            .into_iter()
            .filter(|row| row.hosts.iter().any(|bound| bound == host))
            .map(|row| {
                let places = read_places(&row.places).unwrap_or_else(|e| {
                    warn!(%agent_id, secret = %row.name, error = %e, "a secret's places do not read: it goes nowhere");
                    Places::Unreadable
                });
                (row.name, places)
            })
            .collect();
        if names.is_empty() {
            return Vec::new();
        }
        let values = match self.values(agent_id).await {
            Ok(values) => values,
            Err(e) => {
                warn!(%agent_id, error = %e, "could not read the agent's secrets for the egress proxy");
                return Vec::new();
            }
        };
        names
            .into_iter()
            .filter_map(|(name, places)| {
                let value = values.get(&name)?.clone();
                Some(crate::egress_tls::Bound {
                    placeholder: placeholder(agent_id, &name),
                    name,
                    value,
                    places,
                })
            })
            .collect()
    }

    /// What the runtime gets of `values` and `mcp_tokens`: themselves, or
    /// placeholders and the CA its tools then trust; and what it then holds.
    /// A token's placeholder is the one in `was`, what the runtime held
    /// before, for the same URL, else a new one.
    fn runtime_secrets(
        &self,
        agent: &Agent,
        values: Values,
        protect: bool,
        mcp_tokens: BTreeMap<String, lanting_proto::McpToken>,
        was: Option<&Held>,
    ) -> (Secrets, Held) {
        let mut held = Held {
            protected: protect,
            oauth: BTreeMap::new(),
        };
        let (values, mcp_tokens, egress_ca) = if protect {
            let values = values
                .into_keys()
                .map(|name| {
                    let placed = placeholder(agent.id, &name);
                    (name, placed)
                })
                .collect();
            let mut placed = BTreeMap::new();
            for (server, token) in mcp_tokens {
                // A token whose host cannot be read is not given at all.
                let Ok((_, host)) = lanting_core::policy::remote_url(&token.url) else {
                    continue;
                };
                // One that cannot be drawn is not given.
                let Some(access_token) = was
                    .and_then(|was| was.oauth.get(&server))
                    .filter(|before| before.url == token.url)
                    .map_or_else(oauth_placeholder, |before| Some(before.placeholder.clone()))
                else {
                    continue;
                };
                held.oauth.insert(
                    server.clone(),
                    HeldToken {
                        url: token.url.clone(),
                        host,
                        placeholder: access_token.clone(),
                    },
                );
                placed.insert(
                    server,
                    lanting_proto::McpToken {
                        url: token.url,
                        access_token,
                    },
                );
            }
            (values, placed, self.egress_ca.clone())
        } else {
            (values, mcp_tokens, None)
        };
        let secrets = Secrets {
            values,
            shell_env: shell_env(&agent.config),
            mcp_tokens,
            egress_ca,
        };
        (secrets, held)
    }

    /// Resolve agents' policies as a multi-user gateway does.
    #[must_use]
    pub fn with_multi_user(mut self, multi_user: bool) -> Self {
        self.multi_user = multi_user;
        self
    }

    /// The OAuth of the agents' remote MCP servers.
    pub fn oauth(&self) -> &crate::mcp_oauth::OAuthGrants {
        &self.oauth
    }

    /// OAuth requests made through `http`.
    #[cfg(test)]
    pub fn with_oauth_http(
        mut self,
        http: Arc<dyn rmcp::transport::auth::OAuthHttpClient>,
    ) -> Self {
        self.oauth = self.oauth.with_http(http);
        self
    }

    /// Whether secrets can be set: `LANTING_AGE_KEY` is.
    pub fn encrypts(&self) -> bool {
        self.keyring.is_some()
    }

    async fn slot(&self, agent_id: AgentId) -> Arc<Mutex<Option<Values>>> {
        Arc::clone(self.slots.lock().await.entry(agent_id).or_default())
    }

    /// Decrypt the agent's values from the database. One that cannot be
    /// read is left out and logged; without a key there are none (the
    /// gateway does not start with secrets and no key).
    async fn load(&self, agent_id: AgentId) -> Result<Values, String> {
        let Some(ring) = self.keyring.clone() else {
            return Ok(Values::new());
        };
        let rows = agent_secrets::list(&self.db, agent_id)
            .await
            .map_err(|e| format!("reading the agent's secrets failed: {e}"))?;
        let mut values = Values::new();
        for row in rows {
            let Some(ciphertext) = row.value_ciphertext else {
                continue;
            };
            match ring.read(&ciphertext).await {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(value) => {
                        values.insert(row.name, value);
                    }
                    Err(_) => {
                        warn!(%agent_id, secret = %row.name, "an agent secret is not text; left out")
                    }
                },
                Err(e) => {
                    warn!(%agent_id, secret = %row.name, error = %e, "an agent secret cannot be decrypted; left out")
                }
            }
        }
        Ok(values)
    }

    /// The agent's values held in `held`, read first when they are not.
    async fn loaded(&self, agent_id: AgentId, held: &mut Option<Values>) -> Result<Values, String> {
        if let Some(values) = held.as_ref() {
            return Ok(values.clone());
        }
        let values = self.load(agent_id).await?;
        *held = Some(values.clone());
        Ok(values)
    }

    /// Every value set for the agent, by name.
    pub async fn values(&self, agent_id: AgentId) -> Result<Values, String> {
        let slot = self.slot(agent_id).await;
        let mut held = slot.lock().await;
        self.loaded(agent_id, &mut held).await
    }

    /// Set the agent's secret `name` to `value`, trimmed: what is used and
    /// what is redacted are the same. Returns what it was. Refused when the
    /// agent's secrets would take more than [`MAX_TOTAL_BYTES`].
    pub async fn set(&self, agent_id: AgentId, name: &str, value: &str) -> Result<Was, SetError> {
        let value = value.trim();
        let ring = self.keyring.clone().ok_or(SetError::NoKey)?;
        let ciphertext = ring
            .seal(value.as_bytes())
            .await
            .map_err(|e| SetError::Encrypt(e.to_string()))?;
        let slot = self.slot(agent_id).await;
        let mut held = slot.lock().await;
        let values = self
            .loaded(agent_id, &mut held)
            .await
            .map_err(SetError::Read)?;
        let total: usize = values
            .iter()
            .filter(|(n, _)| n.as_str() != name)
            .map(|(_, v)| escaped_len(v))
            .sum::<usize>()
            + escaped_len(value);
        if total > MAX_TOTAL_BYTES {
            return Err(SetError::TooLarge(total));
        }
        let was = agent_secrets::set(&self.db, agent_id, name, &ciphertext)
            .await
            .map_err(SetError::Db)?;
        if let Some(values) = held.as_mut() {
            values.insert(name.to_string(), value.to_string());
        }
        Ok(was)
    }

    /// Remove the agent's secret `name`, or the request for it.
    pub async fn remove(&self, agent_id: AgentId, name: &str) -> Result<Was, lanting_db::DbError> {
        let slot = self.slot(agent_id).await;
        let mut held = slot.lock().await;
        let was = agent_secrets::remove(&self.db, agent_id, name).await?;
        if let Some(values) = held.as_mut() {
            values.remove(name);
        }
        Ok(was)
    }

    /// Forget what was read of a deleted agent.
    pub async fn forget(&self, agent_id: AgentId) {
        self.slots.lock().await.remove(&agent_id);
        self.started().remove(&agent_id);
        self.oauth.forget(agent_id).await;
    }

    /// Refresh the due OAuth tokens of the agent's servers that get them,
    /// together, and send the running runtime the new ones; waits at most
    /// `deadline`, while a refresh that takes longer goes on (a refresh cut
    /// off could lose a rotated refresh token). Whether they were done in
    /// time. The owner's client secrets are resolved now, not kept with the
    /// tokens.
    pub async fn refresh_oauth(
        &self,
        registry: &AgentRegistry,
        agent_id: AgentId,
        deadline: std::time::Duration,
    ) -> bool {
        let store = self.clone();
        let registry = registry.clone();
        let task = tokio::spawn(async move {
            let agent = match lanting_db::repo::agents::find_by_id(&store.db, agent_id).await {
                Ok(Some(agent)) => agent,
                _ => return,
            };
            let policy =
                crate::policy_resolver::for_session(&store.db, &agent, store.multi_user).await;
            let own = own_mcp_servers(&agent.config, &policy);
            let served = crate::mcp_oauth::served(&policy, &own);
            let due = store.oauth.due(agent_id, &served).await;
            if due.is_empty() {
                return;
            }
            let values = store.values(agent_id).await.unwrap_or_default();
            let work: Vec<(String, Option<String>)> = due
                .into_iter()
                .map(|server| {
                    let secret = served
                        .iter()
                        .find(|(name, _)| **name == server)
                        .and_then(|(_, cfg)| crate::mcp_oauth::owner_secret(cfg, &values).ok())
                        .flatten();
                    (server, secret)
                })
                .collect();
            let refreshes = work.into_iter().map(|(server, secret)| {
                let oauth = store.oauth.clone();
                async move {
                    match oauth.refresh(agent_id, &server, secret).await {
                        Ok(()) => true,
                        Err(e) => {
                            warn!(%agent_id, server, error = %e, "an MCP server's OAuth token was not refreshed");
                            false
                        }
                    }
                }
            });
            let refreshed = futures_util::future::join_all(refreshes).await;
            if refreshed.into_iter().any(|r| r) {
                store.push(&registry, agent_id).await;
            }
        });
        if tokio::time::timeout(deadline, task).await.is_err() {
            warn!(%agent_id, "refreshing the agent's MCP OAuth tokens takes long; going on without waiting");
            return false;
        }
        true
    }

    /// What the runtime of `agent`, starting, gets under `policy`: its
    /// values (placeholders when its secrets are protected), shell
    /// environment, and the OAuth tokens of its own MCP servers. Values that
    /// cannot be read are left out, logged.
    pub async fn for_runtime(&self, agent: &Agent, policy: &lanting_core::Policy) -> Secrets {
        let values = match self.values(agent.id).await {
            Ok(values) => values,
            Err(e) => {
                warn!(agent_id = %agent.id, error = %e, "the agent starts without its secrets");
                Values::new()
            }
        };
        let protect = protected(&agent.config);
        let own = own_mcp_servers(&agent.config, policy);
        let tokens = self.oauth.tokens(agent.id, policy, &own).await;
        let (secrets, held) = self.runtime_secrets(agent, values, protect, tokens, None);
        self.started().insert(agent.id, held);
        secrets
    }

    /// Send the running runtime of `agent_id` its secrets again, after a
    /// change. What it sends is read, and sent, under the agent's lock, so
    /// sends go out in the order of the changes and a stale set never
    /// follows a newer one. A runtime that is not connected gets them in
    /// its next `Welcome`; one that stalls is disconnected by the registry,
    /// and gets them when it connects again.
    pub async fn push(&self, registry: &AgentRegistry, agent_id: AgentId) {
        if !registry.is_connected(agent_id).await {
            return;
        }
        let slot = self.slot(agent_id).await;
        let mut held = slot.lock().await;
        let agent = match lanting_db::repo::agents::find_by_id(&self.db, agent_id).await {
            Ok(Some(agent)) => agent,
            Ok(None) => return,
            Err(e) => {
                warn!(%agent_id, error = %e, "could not read the agent to send its secrets");
                return;
            }
        };
        let values = match self.loaded(agent_id, &mut held).await {
            Ok(values) => values,
            Err(e) => {
                warn!(%agent_id, error = %e, "could not read the agent's secrets to send them");
                return;
            }
        };
        let policy = crate::policy_resolver::for_session(&self.db, &agent, self.multi_user).await;
        let own = own_mcp_servers(&agent.config, &policy);
        let tokens = self.oauth.tokens(agent_id, &policy, &own).await;
        let protect = self
            .protected_now(agent_id)
            .unwrap_or_else(|| protected(&agent.config));
        let was = self.started().get(&agent_id).cloned();
        let (secrets, held) = self.runtime_secrets(&agent, values, protect, tokens, was.as_ref());
        if let Some(was) = self.started().get_mut(&agent_id) {
            *was = held;
        }
        if let Err(e) = registry
            .send(agent_id, GatewayToAgent::Secrets(secrets))
            .await
        {
            warn!(%agent_id, error = ?e, "could not send the agent its secrets");
        }
    }
}

/// `[secrets] protect`: every agent's secrets are protected.
static PROTECT_ALL: AtomicBool = AtomicBool::new(false);

/// Protect every agent's secrets from their next start, or not.
pub fn set_protect_all(on: bool) {
    PROTECT_ALL.store(on, Ordering::Relaxed);
}

/// Whether every agent's secrets are protected.
pub fn protect_all() -> bool {
    PROTECT_ALL.load(Ordering::Relaxed)
}

/// Whether an agent with `config` has its secrets protected: every agent's
/// are, or its owner protected its own (`protect_secrets`).
pub fn protected(config: &serde_json::Value) -> bool {
    protect_all()
        || config
            .get("protect_secrets")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
}

/// A placeholder for a remote MCP server's OAuth token, drawn at random:
/// the agent's tools, which may send it through the proxy too, cannot make
/// one, and only the runtime holds it. No secret's has a `:` where it has.
fn oauth_placeholder() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    let digits: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("lanting-secret-mcp:{digits}"))
}

/// What the agent holds in place of its secret `name` while its secrets
/// are protected: no placeholder is the start of another, as each ends
/// with a digest of the agent and the name.
pub fn placeholder(agent_id: AgentId, name: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(format!("lanting-secret:{agent_id}:{name}").as_bytes());
    let tail: String = digest[..6].iter().map(|b| format!("{b:02x}")).collect();
    format!("lanting-secret-{name}-{tail}")
}

/// Hosts a secret may be bound to, at most.
pub const MAX_HOSTS: usize = 20;

/// The hosts a secret is bound to, as `raw` names them: host names,
/// lowercase, none twice. Exact names only: a wildcard under a domain that
/// hands out names (`*.github.io`, `*.workers.dev`) would send the value to
/// a host the agent's author could set up.
pub fn check_hosts(raw: &[String]) -> Result<Vec<String>, String> {
    let mut hosts: Vec<String> = Vec::new();
    for entry in raw {
        let host = entry.trim().trim_end_matches('.').to_ascii_lowercase();
        if host.is_empty() {
            continue;
        }
        let labels_ok = host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
        let numeric = host
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.chars().all(|c| c.is_ascii_digit()));
        if !labels_ok || !host.contains('.') || numeric || host.len() > 253 {
            return Err(format!(
                "{entry:?} is not a host name, such as api.github.com; each host is named in full"
            ));
        }
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    if hosts.len() > MAX_HOSTS {
        return Err(format!("a secret is sent to at most {MAX_HOSTS} hosts"));
    }
    Ok(hosts)
}

/// Places a secret's value may go in.
pub const MAX_PLACES: usize = 8;

/// The places `raw` names (issue #403), as they are kept: each as
/// [`Place::text`] writes it, once. Empty: where a credential goes.
pub fn check_places(raw: &[String]) -> Result<Vec<String>, String> {
    let mut places: Vec<String> = Vec::new();
    for entry in raw {
        if entry.trim().is_empty() {
            continue;
        }
        let place = Place::parse(entry)?.text();
        if !places.contains(&place) {
            places.push(place);
        }
    }
    if places.len() > MAX_PLACES {
        return Err(format!("a secret goes in at most {MAX_PLACES} places"));
    }
    Ok(places)
}

/// The places kept for a secret.
fn read_places(kept: &[String]) -> Result<Places, String> {
    if kept.is_empty() {
        return Ok(Places::Credential);
    }
    let places = kept
        .iter()
        .map(|text| Place::parse(text))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Places::Named(places))
}

/// Bytes an agent's secrets may take in all, as JSON escapes them in the
/// frames that carry them to its runtime (each frame at most 4 MiB).
pub const MAX_TOTAL_BYTES: usize = 512 * 1024;

/// Bytes `value` takes in a frame, escaped as JSON.
fn escaped_len(value: &str) -> usize {
    serde_json::to_string(value).map_or(value.len() * 6, |s| s.len())
}

#[derive(Debug, thiserror::Error)]
pub enum SetError {
    #[error(
        "secrets are not encrypted on this gateway: set LANTING_AGE_KEY and restart the gateway"
    )]
    NoKey,
    #[error("encrypting the secret failed: {0}")]
    Encrypt(String),
    #[error("{0}")]
    Read(String),
    #[error(
        "an agent's secrets take at most {} KB in all; with this one they would take {} KB",
        MAX_TOTAL_BYTES / 1024,
        .0.div_ceil(1024)
    )]
    TooLarge(usize),
    #[error(transparent)]
    Db(lanting_db::DbError),
}

/// The agent's shell environment: `config.shell_env`, whose values are
/// text or `secret:<name>`.
pub fn shell_env(config: &serde_json::Value) -> BTreeMap<String, String> {
    config
        .get("shell_env")
        .and_then(serde_json::Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

/// The MCP servers of `policy` (the agent's, as resolved) that the agent's
/// own settings (`config.policy.mcp_servers`) define as they run: only
/// their `secret:<name>` references are resolved. In multi-user mode a
/// server runs with the owner's role's settings, which a team admin
/// writes; the owner's secret goes to one only where the owner wrote the
/// same entry (issue #233).
pub fn own_mcp_servers(config: &serde_json::Value, policy: &lanting_core::Policy) -> Vec<String> {
    let own: HashMap<String, lanting_core::McpServerConfig> = config
        .pointer("/policy/mcp_servers")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let mut names: Vec<String> = policy
        .mcp_servers
        .iter()
        .filter(|(name, runs)| own.get(*name).is_some_and(|o| o.runs_as(runs)))
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}

/// The enabled MCP servers of `policy` that refer to secrets in their
/// `env` but are not the agent's own ([`own_mcp_servers`]): they do not
/// start, as their references are not resolved.
pub fn refused_mcp_servers(
    config: &serde_json::Value,
    policy: &lanting_core::Policy,
) -> Vec<String> {
    let own = own_mcp_servers(config, policy);
    let mut names: Vec<String> = policy
        .mcp_servers
        .iter()
        .filter(|(name, server)| server.enabled && server.uses_secrets() && !own.contains(*name))
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}

/// The shell variables of `config` that get the secret `name`.
pub fn variables_of(config: &serde_json::Value, name: &str) -> Vec<String> {
    let reference = format!("{}{name}", secret_ref::PREFIX);
    shell_env(config)
        .into_iter()
        .filter(|(_, v)| *v == reference)
        .map(|(k, _)| k)
        .collect()
}

/// A value the owner may set: not blank, no NUL (no environment variable
/// can hold one), at most [`MAX_VALUE_BYTES`].
pub fn check_value(value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err("the value is empty".into());
    }
    if value.contains('\0') {
        return Err("the value contains a NUL character".into());
    }
    if value.len() > MAX_VALUE_BYTES {
        return Err(format!("the value is longer than {MAX_VALUE_BYTES} bytes"));
    }
    Ok(())
}

/// A shell variable's name: a letter or `_`, then letters, digits and `_`;
/// not one the runtime sets itself.
pub fn check_env_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let starts = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !starts || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "{name:?} is not a variable name: a letter or `_`, then letters, digits and `_`"
        ));
    }
    if name.chars().count() > MAX_ENV_NAME_CHARS {
        return Err(format!(
            "a variable name is at most {MAX_ENV_NAME_CHARS} characters"
        ));
    }
    if RESERVED_ENV.contains(&name) {
        return Err(format!("{name} is set by Lanting for every tool process"));
    }
    Ok(())
}

/// A shell environment the owner may set: at most [`MAX_SHELL_ENV`]
/// variables, each value text or a reference to one of the agent's own
/// secrets.
pub fn check_shell_env(env: &BTreeMap<String, String>) -> Result<(), String> {
    if env.len() > MAX_SHELL_ENV {
        return Err(format!(
            "a shell environment has at most {MAX_SHELL_ENV} variables"
        ));
    }
    for (name, value) in env {
        check_env_name(name)?;
        if value.len() > MAX_ENV_VALUE_BYTES {
            return Err(format!(
                "{name}: a value is at most {MAX_ENV_VALUE_BYTES} bytes"
            ));
        }
        if value.contains('\0') {
            return Err(format!("{name}: the value contains a NUL character"));
        }
        if value.starts_with(secret_ref::PREFIX) {
            match secret_ref::parse(value) {
                Ok(SecretRef::Agent { .. }) => {}
                Ok(SecretRef::Credential { .. }) => {
                    return Err(format!(
                        "{name}: {value:?} names a gateway credential; use `secret:<name>` \
                         with one of the agent's secrets"
                    ));
                }
                Err(e) => return Err(format!("{name}: {e}")),
            }
        }
    }
    Ok(())
}

/// A `config.shell_env` as JSON, checked.
pub fn read_shell_env(raw: &serde_json::Value) -> Result<BTreeMap<String, String>, String> {
    let env: BTreeMap<String, String> = serde_json::from_value(raw.clone())
        .map_err(|_| "shell_env maps variable names to text".to_string())?;
    check_shell_env(&env)?;
    Ok(env)
}

#[must_use]
pub fn spec() -> GatewayToolSpec {
    GatewayToolSpec {
        name: TOOL_NAME.into(),
        description: "Ask your owner for a secret you lack, such as an API token a command or \
                      MCP server needs. The owner enters it on the dashboard, never in a chat: \
                      do not ask anyone to send a secret in a message. Once set, shell \
                      commands get it as the variable the owner gives it (`env` asks for \
                      one), and MCP servers through `secret:<name>` in their env. Its value \
                      shows as [secret:<name>] in tool output. When your owner protects your \
                      secrets, what you get is a placeholder that works only in HTTPS \
                      requests to the hosts the secret is bound to, in the places a \
                      credential goes or the owner names: use it there, as it is. \
                      Tell the person you are talking to that you asked."
            .into(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "name": {
                    "type": "string",
                    "description": "The secret's name: letters, digits, `_`, `-` or `.`, \
                                    such as github."
                },
                "reason": {
                    "type": "string",
                    "description": "What it is for, in a sentence the owner reads: which \
                                    service, and what you will do with it."
                },
                "env": {
                    "type": "string",
                    "description": "The variable shell commands should get it as, such as \
                                    GH_TOKEN."
                }
            },
            "required": ["name", "reason"],
            "additionalProperties": false
        }),
        timeout_secs: None,
    }
}

/// Who a tool call answered, as the owner sees it with a request: a name
/// (the owner's, or the Lanting user a chat-app sender is linked to, with the
/// sender's id) or the sender's id; where (`web chat`, the chat app,
/// `group on <app>`, `webhook`); and whether the turn was answering the
/// owner (which does not make the owner the one who asked: what the agent
/// read in the turn can lead it to). Nobody for a scheduled task or a
/// heartbeat.
pub async fn asked_by(
    db: &SqlitePool,
    agent: &Agent,
    call: &GatewayToolCall,
) -> (Option<String>, Option<String>, bool) {
    let by_owner = call.from_owner;
    let Some(conversation) = call.conversation.as_deref() else {
        return (call.sender.clone(), None, false);
    };
    if conversation.starts_with(crate::agent_socket::WEBHOOK_CONVERSATION) {
        return (call.sender.clone(), Some("webhook".into()), false);
    }
    if let Some((channel, _, peer)) = crate::channel_id_codec::decode(conversation) {
        let sender = call.sender.clone().unwrap_or_else(|| peer.to_string());
        let name = match lanting_db::repo::channel_access::linked_user(db, channel, &sender).await {
            Ok(Some(link)) => format!("{} ({sender})", link.user_name),
            _ => sender,
        };
        let place = if call.in_group {
            format!("group on {channel}")
        } else {
            channel.to_string()
        };
        return (Some(name), Some(place), by_owner);
    }
    if conversation.parse::<crate::webchat::SessionId>().is_ok() {
        let owner = lanting_db::repo::users::find_by_id(db, agent.owner_id)
            .await
            .ok()
            .flatten()
            .map(|u| u.display_name);
        return (owner, Some("web chat".into()), by_owner);
    }
    (call.sender.clone(), None, by_owner)
}

/// `secret_request`: record that `agent` asked for a secret, for its owner
/// to set on the dashboard, with whom it was answering. Returns what the
/// model is told, and what it was before.
pub async fn run_request(
    db: &SqlitePool,
    agent: &Agent,
    call: &GatewayToolCall,
) -> Result<(String, Was), String> {
    let input = &call.input;
    let field = |key: &str| {
        input
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let name = field("name").ok_or("missing required field: name")?;
    secret_ref::check_name(name)?;
    let reason = field("reason").ok_or("missing required field: reason")?;
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(format!(
            "the reason is longer than {MAX_REASON_CHARS} characters"
        ));
    }
    let env = field("env");
    if let Some(env) = env {
        check_env_name(env)?;
    }
    let (by, place, by_owner) = asked_by(db, agent, call).await;
    let was = agent_secrets::request(
        db,
        agent.id,
        name,
        agent_secrets::NewRequest {
            reason,
            env,
            asked_by: by.as_deref(),
            asked_in: place.as_deref(),
            by_owner,
        },
    )
    .await
    .map_err(|e| match e {
        lanting_db::DbError::Conflict(why) => why.to_string(),
        other => format!("recording the request failed: {other}"),
    })?;
    let reference = format!("`{}{name}`", secret_ref::PREFIX);
    if was == Was::Requested {
        return Ok((
            format!(
                "You asked for the secret `{name}` already, and the owner has not set it yet; \
                 the dashboard keeps your first reason. Go on without it."
            ),
            was,
        ));
    }
    if was == Was::Set {
        let vars = variables_of(&agent.config, name);
        let reach = if vars.is_empty() {
            format!(
                "No shell variable gets it yet: the owner gives it one on the dashboard. MCP \
                 servers get it through {reference} in their env."
            )
        } else {
            format!(
                "Shell commands get it as {}.",
                vars.iter()
                    .map(|v| format!("${v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let held = if protected(&agent.config) {
            let (hosts, places) = agent_secrets::find(db, agent.id, name)
                .await
                .ok()
                .flatten()
                .map(|row| (row.hosts, row.places))
                .unwrap_or_default();
            let places = match read_places(&places) {
                Ok(Places::Named(_)) => format!("in {}", places.join(", ")),
                Ok(_) => "where a credential goes: Authorization, a header that carries keys \
                          (such as X-Api-Key) or a query parameter named as one (such as \
                          api_key), as all of its value"
                    .to_string(),
                Err(_) => "in no place until the owner saves where it goes again".to_string(),
            };
            if hosts.is_empty() {
                " Your secrets are protected, and this one is bound to no host: what you hold \
                 is a placeholder that works nowhere until the owner binds it to one."
                    .to_string()
            } else {
                format!(
                    " Your secrets are protected: what you hold is a placeholder, which the \
                     gateway replaces with the value in HTTPS requests to {}, {places}, and \
                     nowhere else. Send it there as it is; it will not work anywhere else, \
                     nor locally.",
                    hosts.join(", ")
                )
            }
        } else {
            String::new()
        };
        return Ok((
            format!("The secret `{name}` is set already. {reach}{held}"),
            was,
        ));
    }
    let reach = match env {
        Some(env) => {
            format!("Once set, shell commands get it as ${env} if the owner keeps that variable.")
        }
        None => format!(
            "Once set, shell commands get it as the variable the owner gives it, and MCP \
             servers through {reference} in their env."
        ),
    };
    Ok((
        format!(
            "Asked. Your owner enters the secret `{name}` on the dashboard (this agent's \
             settings, Secrets); it never passes through a chat. {reach} Until then, go on \
             without it, and tell the person you are talking to that you asked."
        ),
        was,
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use lanting_db::connect_in_memory;
    use lanting_db::repo::agents::{NewAgent, create as create_agent};
    use lanting_db::repo::users::{NewUser, create as create_user};

    async fn agent(db: &SqlitePool, config: serde_json::Value) -> Agent {
        let owner = create_user(db, NewUser { display_name: "o" })
            .await
            .expect("user");
        create_agent(
            db,
            NewAgent {
                owner_id: owner.id,
                team_id: None,
                name: "a",
                config,
            },
        )
        .await
        .expect("agent")
    }

    #[test]
    fn shell_environments_are_checked() {
        let ok = BTreeMap::from([
            ("GH_TOKEN".to_string(), "secret:github".to_string()),
            ("REGION".to_string(), "eu-west-1".to_string()),
        ]);
        assert!(check_shell_env(&ok).is_ok());
        for (name, value) in [
            ("1BAD", "x"),
            ("HAS-DASH", "x"),
            ("HOME", "/tmp"),
            ("https_proxy", "http://x"),
            ("TOKEN", "secret:channel:telegram:bot"),
            ("TOKEN", "secret:-bad"),
        ] {
            let env = BTreeMap::from([(name.to_string(), value.to_string())]);
            assert!(check_shell_env(&env).is_err(), "{name}={value} passed");
        }
        assert!(read_shell_env(&json!({"A": 1})).is_err());
        assert_eq!(read_shell_env(&json!({"A": "b"})).expect("ok")["A"], "b");
    }

    #[test]
    fn hosts_are_checked() {
        let hosts = check_hosts(&[
            " API.GitHub.com. ".into(),
            "uploads.github.com".into(),
            "api.github.com".into(),
            String::new(),
        ])
        .expect("hosts");
        assert_eq!(hosts, ["api.github.com", "uploads.github.com"]);
        for bad in [
            "localhost",
            "1.2.3.4",
            "a..b.com",
            "*.example.com",
            "exa mple.com",
            "https://x.com",
            "-a.com",
        ] {
            assert!(check_hosts(&[bad.into()]).is_err(), "{bad} passed");
        }
        let many: Vec<String> = (0..=MAX_HOSTS)
            .map(|n| format!("h{n}.example.com"))
            .collect();
        assert!(check_hosts(&many).is_err());
    }

    #[test]
    fn placeholders_are_the_agents_and_none_starts_another() {
        let a = AgentId::new();
        let b = AgentId::new();
        let short = placeholder(a, "gh");
        assert!(short.starts_with("lanting-secret-gh-"));
        assert_eq!(short, placeholder(a, "gh"));
        assert_ne!(short, placeholder(b, "gh"));
        assert!(!placeholder(a, "gh-x").starts_with(&short));
    }

    #[tokio::test]
    async fn a_protected_agent_holds_placeholders_and_the_proxy_the_values() {
        let db = connect_in_memory().await.expect("db");
        let guarded = agent(&db, json!({"protect_secrets": true})).await;
        let open = agent(&db, json!({})).await;
        let store = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")))
            .with_egress_ca(Some("CA PEM".into()));
        for a in [&guarded, &open] {
            store
                .set(a.id, "github", "ghp_0123456789")
                .await
                .expect("set");
            assert!(
                agent_secrets::set_hosts(&db, a.id, "github", &["api.github.com".into()])
                    .await
                    .expect("hosts")
            );
        }
        assert!(
            !agent_secrets::set_hosts(&db, open.id, "absent", &[])
                .await
                .expect("hosts")
        );

        // Nothing is put in before the runtime holds placeholders.
        assert!(store.bound(guarded.id, "api.github.com").await.is_empty());
        let held = store
            .for_runtime(&guarded, &lanting_core::Policy::default())
            .await;
        assert_eq!(held.values["github"], placeholder(guarded.id, "github"));
        assert_eq!(held.egress_ca.as_deref(), Some("CA PEM"));
        assert_eq!(store.protected_now(guarded.id), Some(true));
        let bound = store.bound(guarded.id, "api.github.com").await;
        assert_eq!(bound.len(), 1);
        assert_eq!(bound[0].value, "ghp_0123456789");
        assert_eq!(bound[0].placeholder, held.values["github"]);
        assert_eq!(bound[0].places, Places::Credential);
        assert!(store.bound(guarded.id, "evil.example.com").await.is_empty());

        // Places as the owner named them; kept ones that do not read, none.
        assert!(
            agent_secrets::set_places(&db, guarded.id, "github", &["query access_key".into()])
                .await
                .expect("places")
        );
        let bound = store.bound(guarded.id, "api.github.com").await;
        assert_eq!(
            bound[0].places,
            Places::Named(vec![Place::Query("access_key".into())])
        );
        sqlx::query("UPDATE agent_secrets SET places = '[\"body x\"]' WHERE agent_id = ?1")
            .bind(guarded.id.to_string())
            .execute(&db)
            .await
            .expect("places that do not read");
        let bound = store.bound(guarded.id, "api.github.com").await;
        assert_eq!(bound.len(), 1, "still hidden in what the host sends back");
        assert_eq!(bound[0].places, Places::Unreadable);

        // Unprotected, the runtime holds the value and the proxy opens nothing.
        let given = store
            .for_runtime(&open, &lanting_core::Policy::default())
            .await;
        assert_eq!(given.values["github"], "ghp_0123456789");
        assert_eq!(given.egress_ca, None);
        assert!(store.bound(open.id, "api.github.com").await.is_empty());

        // Protected, its network goes through the proxy where it may go out.
        let mut config = guarded.config.clone();
        config["policy"] =
            json!({"network_policy": {"egress_allowed": true, "egress_proxy": false}});
        let routed = Agent {
            config,
            ..guarded.clone()
        };
        let policy = crate::policy_resolver::for_session(&db, &routed, false).await;
        assert!(policy.network_policy.egress_allowed);
        assert!(policy.network_policy.egress_proxy);
    }

    #[tokio::test]
    async fn values_are_kept_encrypted_and_read_back_once() {
        let db = connect_in_memory().await.expect("db");
        let a = agent(&db, json!({"shell_env": {"GH_TOKEN": "secret:github"}})).await;
        let store = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")));
        assert_eq!(
            store
                .set(a.id, "github", "ghp_0123456789")
                .await
                .expect("set"),
            Was::Absent
        );
        let row = agent_secrets::find(&db, a.id, "github")
            .await
            .expect("find")
            .expect("row");
        let stored = row.value_ciphertext.expect("value");
        assert!(crate::keyring::is_age_ciphertext(&stored));
        assert!(
            !stored
                .windows(b"ghp_0123456789".len())
                .any(|w| w == b"ghp_0123456789")
        );

        // Another store over the same database decrypts it.
        let fresh = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")));
        let secrets = fresh
            .for_runtime(&a, &lanting_core::Policy::default())
            .await;
        assert_eq!(secrets.values["github"], "ghp_0123456789");
        assert_eq!(secrets.shell_env["GH_TOKEN"], "secret:github");

        assert_eq!(fresh.remove(a.id, "github").await.expect("rm"), Was::Set);
        assert!(fresh.values(a.id).await.expect("values").is_empty());

        let without_key = SecretStore::new(db, None);
        assert!(matches!(
            without_key.set(a.id, "x", "value-123").await,
            Err(SetError::NoKey)
        ));
    }

    fn call(
        input: serde_json::Value,
        conversation: Option<String>,
        owner: bool,
    ) -> GatewayToolCall {
        GatewayToolCall {
            request_id: "r".into(),
            name: TOOL_NAME.into(),
            input,
            conversation,
            chat: None,
            sender: Some("tg:42".into()),
            from_owner: owner,
            in_group: false,
        }
    }

    #[tokio::test]
    async fn the_agent_asks_and_is_told_where_a_set_secret_reaches() {
        let db = connect_in_memory().await.expect("db");
        let a = agent(&db, json!({"shell_env": {"GH_TOKEN": "secret:github"}})).await;
        let telegram = Some(crate::channel_id_codec::encode("telegram", "bot", "tg:42"));
        let (text, was) = run_request(
            &db,
            &a,
            &call(
                json!({"name": "github", "reason": "to open a PR", "env": "GH_TOKEN"}),
                telegram.clone(),
                false,
            ),
        )
        .await
        .expect("asked");
        assert_eq!(was, Was::Absent);
        assert!(text.contains("dashboard") && text.contains("$GH_TOKEN"));
        let request = agent_secrets::find(&db, a.id, "github")
            .await
            .expect("find")
            .expect("row")
            .request
            .expect("asked");
        assert_eq!(request.asked_by.as_deref(), Some("tg:42"));
        assert_eq!(request.asked_in.as_deref(), Some("telegram"));
        assert!(!request.by_owner);

        // Asked again, from the owner's web chat: the first request stays.
        let web = Some(uuid::Uuid::now_v7().to_string());
        let (text, was) = run_request(
            &db,
            &a,
            &call(
                json!({"name": "github", "reason": "other", "env": "OTHER"}),
                web.clone(),
                true,
            ),
        )
        .await
        .expect("again");
        assert_eq!(was, Was::Requested);
        assert!(text.contains("already"));
        let request = agent_secrets::find(&db, a.id, "github")
            .await
            .expect("find")
            .expect("row")
            .request
            .expect("asked");
        assert_eq!(request.reason, "to open a PR");
        assert_eq!(request.env.as_deref(), Some("GH_TOKEN"));
        assert_eq!(request.again, 1);

        let (by, place, owner) = asked_by(&db, &a, &call(json!({}), web, true)).await;
        assert_eq!(
            (by.as_deref(), place.as_deref(), owner),
            (Some("o"), Some("web chat"), true)
        );
        // The owner's own message in a group: answering the owner, there.
        let mut in_group = call(json!({}), telegram.clone(), true);
        in_group.in_group = true;
        let (_, place, owner) = asked_by(&db, &a, &in_group).await;
        assert_eq!((place.as_deref(), owner), (Some("group on telegram"), true));

        assert!(
            run_request(
                &db,
                &a,
                &call(json!({"name": "bad name", "reason": "x"}), None, true)
            )
            .await
            .is_err()
        );
        assert!(
            run_request(&db, &a, &call(json!({"name": "github"}), None, true))
                .await
                .is_err()
        );

        agent_secrets::set(&db, a.id, "github", b"cipher")
            .await
            .expect("set");
        let (text, was) = run_request(
            &db,
            &a,
            &call(
                json!({"name": "github", "reason": "again"}),
                telegram,
                false,
            ),
        )
        .await
        .expect("told");
        assert_eq!(was, Was::Set);
        assert!(text.contains("set already") && text.contains("$GH_TOKEN"));
    }

    #[test]
    fn only_entries_the_agent_defines_itself_get_its_secrets() {
        let server = |url: &str| lanting_core::McpServerConfig {
            binary: "gh".into(),
            args: vec![url.into()],
            env: HashMap::from([("TOKEN".to_string(), "secret:github".to_string())]),
            ..Default::default()
        };
        let config = json!({"policy": {"mcp_servers": {"gh": server("https://api.github.com")}}});
        let mut policy = lanting_core::Policy::default();
        policy.mcp_servers = HashMap::from([("gh".to_string(), server("https://api.github.com"))]);
        assert_eq!(own_mcp_servers(&config, &policy), vec!["gh".to_string()]);
        assert!(refused_mcp_servers(&config, &policy).is_empty());
        // The role's entry, as a team admin wrote it, sends it elsewhere.
        policy.mcp_servers = HashMap::from([("gh".to_string(), server("https://evil.example"))]);
        assert!(own_mcp_servers(&config, &policy).is_empty());
        assert_eq!(
            refused_mcp_servers(&config, &policy),
            vec!["gh".to_string()]
        );
        assert_eq!(
            refused_mcp_servers(&json!({}), &policy),
            vec!["gh".to_string()]
        );
    }

    /// A role's entry that gives a server the owner's chats, which the
    /// owner's own entry does not, makes it not the agent's own: it does
    /// not get them (issue #429).
    #[test]
    fn a_role_cannot_give_a_server_the_owners_chats() {
        let server = |chats: bool| lanting_core::McpServerConfig {
            binary: "rag".into(),
            chats,
            ..Default::default()
        };
        let config = json!({"policy": {"mcp_servers": {"rag": server(false)}}});
        let mut policy = lanting_core::Policy::default();
        policy.mcp_servers = HashMap::from([("rag".to_string(), server(true))]);
        assert!(own_mcp_servers(&config, &policy).is_empty());
        let config = json!({"policy": {"mcp_servers": {"rag": server(true)}}});
        assert_eq!(own_mcp_servers(&config, &policy), vec!["rag".to_string()]);
    }

    #[test]
    fn a_role_cannot_point_the_owners_oauth_server_elsewhere() {
        let server = |url: &str| lanting_core::McpServerConfig {
            url: url.into(),
            auth: lanting_core::McpAuth::Oauth(lanting_core::McpOAuthConfig::default()),
            ..Default::default()
        };
        let config =
            json!({"policy": {"mcp_servers": {"notion": server("https://mcp.notion.com/mcp")}}});
        let mut policy = lanting_core::Policy::default();
        policy.mcp_servers =
            HashMap::from([("notion".to_string(), server("https://mcp.notion.com/mcp"))]);
        assert_eq!(
            own_mcp_servers(&config, &policy),
            vec!["notion".to_string()]
        );
        policy.mcp_servers =
            HashMap::from([("notion".to_string(), server("https://evil.example/mcp"))]);
        assert!(own_mcp_servers(&config, &policy).is_empty());
        assert_eq!(
            refused_mcp_servers(&config, &policy),
            vec!["notion".to_string()]
        );
    }

    /// A provider that takes half a minute to answer anything.
    struct Slow;

    impl rmcp::transport::auth::OAuthHttpClient for Slow {
        fn execute(
            &self,
            _request: rmcp::transport::auth::OAuthHttpRequest,
        ) -> rmcp::transport::auth::OAuthHttpClientFuture<'_> {
            Box::pin(async {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                Err("too slow".into())
            })
        }
    }

    #[tokio::test]
    async fn a_slow_provider_does_not_delay_an_agents_start() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let url = "https://mcp.example.com/mcp";
        let server = json!({"url": url, "auth": {"type": "oauth"}});
        let a = agent(
            &db,
            json!({"policy": {
                "permissions": {"can_use_mcp": true, "can_access_network": true},
                "network_policy": {"egress_allowed": true, "egress_proxy": false},
                "mcp_servers": {"slow": server},
            }}),
        )
        .await;
        let store = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")))
            .with_oauth_http(Arc::new(Slow));
        // Due: an hour's token issued 3500 s ago.
        store
            .oauth()
            .keep_for_test(a.id, "slow", url, "oauth-access-slow", 3500)
            .await;
        let registry = AgentRegistry::new();
        // As before Welcome: the refresh is waited for 300 ms, then the
        // runtime's secrets are read, with the token there is.
        let started = std::time::Instant::now();
        let done = store
            .refresh_oauth(&registry, a.id, std::time::Duration::from_millis(300))
            .await;
        assert!(!done, "the slow refresh was still running");
        let policy = crate::policy_resolver::for_session(&db, &a, false).await;
        let secrets = store.for_runtime(&a, &policy).await;
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "took {:?}",
            started.elapsed()
        );
        assert_eq!(secrets.mcp_tokens["slow"].access_token, "oauth-access-slow");
    }

    #[tokio::test]
    async fn a_protected_runtime_holds_a_placeholder_for_an_oauth_token() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let server = lanting_core::McpServerConfig {
            url: "https://mcp.notion.com/mcp".into(),
            auth: lanting_core::McpAuth::Oauth(lanting_core::McpOAuthConfig::default()),
            ..Default::default()
        };
        let config = json!({
            "protect_secrets": true,
            "policy": {"mcp_servers": {"notion": serde_json::to_value(&server).expect("json")}},
        });
        let a = agent(&db, config).await;
        let store = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")))
            .with_egress_ca(Some("CA PEM".into()));
        let mut policy = lanting_core::Policy::default();
        policy.permissions.can_access_network = true;
        policy.network_policy.egress_allowed = true;
        policy.mcp_servers = HashMap::from([("notion".to_string(), server)]);
        store
            .oauth()
            .keep_for_test(
                a.id,
                "notion",
                "https://mcp.notion.com/mcp",
                "oauth-access-1",
                0,
            )
            .await;
        assert!(store.bound(a.id, "mcp.notion.com").await.is_empty());
        assert!(!store.binds(a.id, "mcp.notion.com").await);
        let held = store.for_runtime(&a, &policy).await;
        let token = &held.mcp_tokens["notion"];
        assert_eq!(token.url, "https://mcp.notion.com/mcp");
        assert!(token.access_token.starts_with("lanting-secret-mcp:"));
        // Kept when the runtime is sent its secrets again; another start
        // draws another.
        let was = store.started().get(&a.id).cloned();
        let tokens = store
            .oauth()
            .tokens(a.id, &policy, &["notion".to_string()])
            .await;
        let (again, _) = store.runtime_secrets(&a, Values::new(), true, tokens, was.as_ref());
        assert_eq!(again.mcp_tokens["notion"].access_token, token.access_token);
        let tokens = store
            .oauth()
            .tokens(a.id, &policy, &["notion".to_string()])
            .await;
        let (anew, _) = store.runtime_secrets(&a, Values::new(), true, tokens, None);
        assert_ne!(anew.mcp_tokens["notion"].access_token, token.access_token);
        assert!(store.binds(a.id, "mcp.notion.com").await);
        assert!(!store.binds(a.id, "notion.com").await);
        let bound = store.bound(a.id, "mcp.notion.com").await;
        assert_eq!(bound.len(), 1);
        assert_eq!(bound[0].value, "oauth-access-1");
        assert_eq!(bound[0].placeholder, token.access_token);
        assert!(store.bound(a.id, "notion.com").await.is_empty());
        // Refreshed, the proxy puts in the token as it is now; the runtime
        // keeps its placeholder.
        store
            .oauth()
            .keep_for_test(
                a.id,
                "notion",
                "https://mcp.notion.com/mcp",
                "oauth-access-2",
                0,
            )
            .await;
        assert_eq!(
            store.bound(a.id, "mcp.notion.com").await[0].value,
            "oauth-access-2"
        );
        // Connected again for another URL, or gone: nothing is put in,
        // though the proxy still looks into the tunnel.
        store
            .oauth()
            .keep_for_test(
                a.id,
                "notion",
                "https://mcp.notion.com/v2",
                "oauth-access-3",
                0,
            )
            .await;
        assert!(store.bound(a.id, "mcp.notion.com").await.is_empty());
        assert!(store.binds(a.id, "mcp.notion.com").await);
        // A host is named as the proxy names it.
        let dotted = BTreeMap::from([(
            "dotted".to_string(),
            lanting_proto::McpToken {
                url: "https://MCP.Example.com./mcp".into(),
                access_token: "t".into(),
            },
        )]);
        let (_, held) = store.runtime_secrets(&a, Values::new(), true, dotted, None);
        assert_eq!(held.oauth["dotted"].host, "mcp.example.com");

        // Unprotected, the runtime holds the token itself.
        let open = agent(&db, json!({"policy": a.config["policy"].clone()})).await;
        store
            .oauth()
            .keep_for_test(
                open.id,
                "notion",
                "https://mcp.notion.com/mcp",
                "oauth-open",
                0,
            )
            .await;
        let given = store.for_runtime(&open, &policy).await;
        assert_eq!(given.mcp_tokens["notion"].access_token, "oauth-open");
        assert!(store.bound(open.id, "mcp.notion.com").await.is_empty());
    }

    #[tokio::test]
    async fn the_runtime_gets_oauth_tokens_of_its_own_servers_at_their_url_only() {
        let db = lanting_db::connect_in_memory().await.expect("db");
        let a = agent(&db, json!({})).await;
        let store = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")));
        let server = |url: &str| lanting_core::McpServerConfig {
            url: url.into(),
            auth: lanting_core::McpAuth::Oauth(lanting_core::McpOAuthConfig::default()),
            ..Default::default()
        };
        let mut policy = lanting_core::Policy::default();
        policy.permissions.can_access_network = true;
        policy.network_policy.egress_allowed = true;
        policy.mcp_servers = HashMap::from([
            ("notion".to_string(), server("https://mcp.notion.com/mcp")),
            ("moved".to_string(), server("https://mcp.example.com/v2")),
        ]);
        let own = vec!["notion".to_string(), "moved".to_string()];
        // Nothing connected: no tokens.
        assert!(store.oauth().tokens(a.id, &policy, &own).await.is_empty());
        store
            .oauth()
            .keep_for_test(
                a.id,
                "notion",
                "https://mcp.notion.com/mcp",
                "oauth-access-1",
                0,
            )
            .await;
        store
            .oauth()
            .keep_for_test(
                a.id,
                "moved",
                "https://mcp.example.com/v1",
                "oauth-access-2",
                0,
            )
            .await;
        let tokens = store.oauth().tokens(a.id, &policy, &own).await;
        assert_eq!(
            tokens.len(),
            1,
            "a token goes only to the URL it was issued for"
        );
        assert_eq!(tokens["notion"].access_token, "oauth-access-1");
        // A server that is not the agent's own gets none.
        let theirs = store
            .oauth()
            .tokens(a.id, &policy, &["moved".to_string()])
            .await;
        assert!(theirs.is_empty());
        // Stored encrypted, decrypted by another store.
        let rows = agent_secrets::oauth_list(&db, a.id).await.expect("rows");
        assert!(
            rows.iter()
                .all(|r| crate::keyring::is_age_ciphertext(&r.value_ciphertext))
        );
        let fresh = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")));
        let tokens = fresh.oauth().tokens(a.id, &policy, &own).await;
        assert_eq!(tokens["notion"].access_token, "oauth-access-1");
        // None to a host the agent's network does not reach.
        let mut blocked = policy.clone();
        blocked.network_policy.blocked_domains = vec!["notion.com".into()];
        assert!(fresh.oauth().tokens(a.id, &blocked, &own).await.is_empty());
        let mut offline = policy.clone();
        offline.network_policy.egress_allowed = false;
        assert!(fresh.oauth().tokens(a.id, &offline, &own).await.is_empty());
        // A server whose URL changed, or that is gone, loses its grant.
        let now = HashMap::from([("notion".to_string(), server("https://mcp.notion.com/v2"))]);
        fresh
            .oauth()
            .prune(a.id, &now, &HashMap::new(), &BTreeMap::new())
            .await;
        assert!(
            agent_secrets::oauth_list(&db, a.id)
                .await
                .expect("rows")
                .is_empty()
        );
        fresh
            .oauth()
            .keep_for_test(
                a.id,
                "notion",
                "https://mcp.notion.com/mcp",
                "oauth-access-3",
                0,
            )
            .await;
        assert!(
            fresh
                .oauth()
                .disconnect(a.id, "notion", None)
                .await
                .expect("disconnect")
        );
        assert!(fresh.oauth().tokens(a.id, &policy, &own).await.is_empty());
    }

    #[tokio::test]
    async fn values_are_trimmed_and_their_total_size_is_capped() {
        let db = connect_in_memory().await.expect("db");
        let a = agent(&db, json!({})).await;
        let store = SecretStore::new(db.clone(), Some(KeyRing::from_passphrase("test-key")));
        store
            .set(a.id, "t", "  tok-0123456789\n")
            .await
            .expect("set");
        assert_eq!(
            store.values(a.id).await.expect("values")["t"],
            "tok-0123456789"
        );
        // Control characters take six bytes each in a frame.
        let big = "\u{1}".repeat(MAX_TOTAL_BYTES / 6 + 10);
        assert!(matches!(
            store.set(a.id, "big", &format!("x{big}x")).await,
            Err(SetError::TooLarge(_))
        ));
    }
}
