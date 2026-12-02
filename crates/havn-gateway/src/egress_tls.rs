//! The egress proxy opens an agent's HTTPS to a host its protected secrets
//! are bound to (issue #233, phase 2), to put their values in.
//!
//! A protected agent holds placeholders, never values, and its tools trust
//! a CA of the gateway's own, kept beside the database. For a tunnel to
//! such a host, the proxy answers the agent's TLS with a certificate for
//! the host made by that CA, offers HTTP/1.1 only, and sends each request
//! on over TLS verified against the system's roots. It puts a value in
//! only where a credential goes, and only for a placeholder that is all of
//! it: `Authorization`, as all of it or after its scheme (Basic decoded,
//! as user or password), the whole value of a header that carries keys
//! ([`KEY_HEADERS`]), or of a query parameter named as one
//! ([`KEY_PARAMETERS`]). A request with a placeholder anywhere else in its
//! head (the path, another header, other text) is refused, and a body is
//! never touched: a value put there could be posted where the agent reads
//! it back (a message's text, a file's name or type, an object's metadata,
//! a URL another service fetches). A request must have one `Host`, naming the tunnel's
//! host, as a shared front could route it elsewhere. In the response
//! headers, a value goes back to its placeholder, as it is, URL-escaped
//! and base64-encoded (a value within a longer base64 text is not found);
//! a host that echoes a request in a response body
//! would show the value, which is the owner's to weigh in binding a secret
//! to it. Every other tunnel stays closed to the proxy, as before.

use std::collections::HashMap;
use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use base64::Engine as _;
use http_body_util::{Either, Full};
use hyper::body::{Bytes, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use tokio::net::TcpStream;
use tracing::{debug, info, warn};

/// The CA's certificate and key, beside the database.
const CA_CERT_FILE: &str = "egress-ca.pem";
const CA_KEY_FILE: &str = "egress-ca.key";
const CA_NAME: &str = "Havn egress proxy";
const CA_YEARS: i64 = 10;
/// Days a host's certificate is valid, and how long one is used: well
/// before it ends.
const LEAF_DAYS: i64 = 7;
const LEAF_REUSE: Duration = Duration::from_secs(24 * 60 * 60);
/// Hosts' certificates kept.
const MAX_LEAVES: usize = 256;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long an opened connection waits for a request's head.
const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Values shorter than this are not put back to their placeholders in
/// response headers, as they would match too much.
const MIN_HIDDEN_CHARS: usize = havn_core::secret_ref::MIN_REDACTED_CHARS;

/// A secret of the agent's that goes to the host: what the agent holds,
/// and the value put in its place.
#[derive(Clone)]
pub struct Bound {
    pub name: String,
    pub placeholder: String,
    pub value: String,
}

impl std::fmt::Debug for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bound")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

type Body = Either<Incoming, Full<Bytes>>;

/// The CA, the hosts' certificates made so far, and the TLS the proxy
/// speaks to the hosts.
pub struct Opener {
    ca_pem: String,
    issuer: rcgen::Issuer<'static, rcgen::KeyPair>,
    provider: Arc<rustls::crypto::CryptoProvider>,
    leaves: std::sync::Mutex<HashMap<String, (Arc<rustls::ServerConfig>, Instant)>>,
    upstream: tokio_rustls::TlsConnector,
}

impl std::fmt::Debug for Opener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opener").finish_non_exhaustive()
    }
}

/// The CA's name and what it may do; the same each time, so a key read
/// back signs as the certificate made with it says.
fn ca_params() -> rcgen::CertificateParams {
    let mut params = rcgen::CertificateParams::default();
    let mut name = rcgen::DistinguishedName::new();
    name.push(rcgen::DnType::CommonName, CA_NAME);
    name.push(rcgen::DnType::OrganizationName, "Havn");
    params.distinguished_name = name;
    params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::CrlSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
    ];
    params
}

/// Make `params` valid from yesterday to `days` from today.
fn valid_for(params: &mut rcgen::CertificateParams, days: i64) {
    use chrono::Datelike as _;
    let day = |offset: i64| {
        let when = chrono::Utc::now().date_naive() + chrono::Duration::days(offset);
        let month = u8::try_from(when.month()).unwrap_or(1);
        let date = u8::try_from(when.day()).unwrap_or(1);
        rcgen::date_time_ymd(when.year(), month, date)
    };
    params.not_before = day(-1);
    params.not_after = day(days);
}

/// Write `contents` to `path`, readable by the gateway's user only.
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

impl Opener {
    /// Read the CA from `dir`, or make one there when there is none.
    pub fn load_or_create(dir: &Path) -> anyhow::Result<Self> {
        let cert_path = dir.join(CA_CERT_FILE);
        let key_path = dir.join(CA_KEY_FILE);
        let (ca_pem, key) = if key_path.exists() {
            let key_pem = std::fs::read_to_string(&key_path)
                .with_context(|| format!("reading {}", key_path.display()))?;
            let key = rcgen::KeyPair::from_pem(&key_pem)
                .with_context(|| format!("reading the key in {}", key_path.display()))?;
            let ca_pem = std::fs::read_to_string(&cert_path)
                .with_context(|| format!("reading {}", cert_path.display()))?;
            (ca_pem, key)
        } else {
            let key = rcgen::KeyPair::generate().context("making the egress proxy's CA key")?;
            let mut params = ca_params();
            valid_for(&mut params, CA_YEARS * 365);
            let cert = params
                .self_signed(&key)
                .context("making the egress proxy's CA certificate")?;
            let ca_pem = cert.pem();
            // The certificate first: a key without one is made again.
            let _ = std::fs::remove_file(&cert_path);
            write_private(&cert_path, &ca_pem)
                .with_context(|| format!("writing {}", cert_path.display()))?;
            write_private(&key_path, &key.serialize_pem())
                .with_context(|| format!("writing {}", key_path.display()))?;
            info!(path = %cert_path.display(), "made the egress proxy's CA");
            (ca_pem, key)
        };
        let issuer = rcgen::Issuer::new(ca_params(), key);
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let mut roots = rustls::RootCertStore::empty();
        let native = rustls_native_certs::load_native_certs();
        for error in &native.errors {
            warn!(error = %error, "a system root certificate could not be read");
        }
        let (added, _) = roots.add_parsable_certificates(native.certs);
        if added == 0 {
            warn!("no system root certificates: the proxy cannot verify the hosts it opens");
        }
        let mut client = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .context("TLS versions of the egress proxy")?
            .with_root_certificates(roots)
            .with_no_client_auth();
        client.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            ca_pem,
            issuer,
            provider,
            leaves: std::sync::Mutex::default(),
            upstream: tokio_rustls::TlsConnector::from(Arc::new(client)),
        })
    }

    /// The CA certificate, PEM, which protected agents' tools trust.
    pub fn ca_pem(&self) -> &str {
        &self.ca_pem
    }

    /// The TLS the proxy answers the agent with for `host`.
    fn server_config(&self, host: &str) -> Result<Arc<rustls::ServerConfig>, String> {
        let mut leaves = self
            .leaves
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((config, made)) = leaves.get(host)
            && made.elapsed() < LEAF_REUSE
        {
            return Ok(Arc::clone(config));
        }
        let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
        let mut params =
            rcgen::CertificateParams::new(vec![host.to_string()]).map_err(|e| e.to_string())?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, host);
        valid_for(&mut params, LEAF_DAYS);
        params.use_authority_key_identifier_extension = true;
        params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let cert = params
            .signed_by(&key, &self.issuer)
            .map_err(|e| e.to_string())?;
        let chain: Vec<CertificateDer<'static>> = vec![cert.der().clone()];
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::clone(&self.provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .map_err(|e| e.to_string())?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let config = Arc::new(config);
        if leaves.len() >= MAX_LEAVES {
            leaves.retain(|_, (_, made)| made.elapsed() < LEAF_REUSE);
            if leaves.len() >= MAX_LEAVES {
                leaves.clear();
            }
        }
        leaves.insert(host.to_string(), (Arc::clone(&config), Instant::now()));
        Ok(config)
    }

    /// Serve the agent's tunnel to `host`, which the proxy has answered
    /// with 200: its TLS, then its requests, with the agent's secrets bound
    /// to the host put in, as they are when each request is sent.
    pub async fn open(
        self: Arc<Self>,
        client: TcpStream,
        host: String,
        agent_id: havn_core::AgentId,
        secrets: crate::secrets::SecretStore,
    ) -> Result<(), String> {
        let acceptor = tokio_rustls::TlsAcceptor::from(self.server_config(&host)?);
        let tls = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(client))
            .await
            .map_err(|_| "the agent's TLS handshake timed out".to_string())?
            .map_err(|e| format!("the agent's TLS handshake failed: {e}"))?;
        let tunnel = Arc::new(Tunnel {
            opener: Arc::clone(&self),
            host,
            agent_id,
            secrets,
            upstream: tokio::sync::Mutex::new(None),
        });
        let service = hyper::service::service_fn(move |request| {
            let tunnel = Arc::clone(&tunnel);
            async move { Ok::<_, Infallible>(tunnel.forward(request).await) }
        });
        hyper::server::conn::http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(IDLE_TIMEOUT)
            .serve_connection(TokioIo::new(tls), service)
            .with_upgrades()
            .await
            .map_err(|e| e.to_string())
    }

    /// A connection to `host` for requests.
    async fn connect(&self, host: &str) -> Result<SendRequest<Incoming>, String> {
        let tcp = crate::egress_proxy::connect_public(host, 443).await?;
        let name = ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
        let tls = tokio::time::timeout(HANDSHAKE_TIMEOUT, self.upstream.connect(name, tcp))
            .await
            .map_err(|_| format!("the TLS handshake with {host} timed out"))?
            .map_err(|e| format!("the TLS handshake with {host} failed: {e}"))?;
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| e.to_string())?;
        let host = host.to_string();
        tokio::spawn(async move {
            if let Err(e) = connection.with_upgrades().await {
                debug!(host, error = %e, "an opened connection's upstream ended");
            }
        });
        Ok(sender)
    }
}

/// One opened tunnel: its host, whose secrets are put in, and its
/// connection to the host, made at the first request and again when the
/// host closes it.
struct Tunnel {
    opener: Arc<Opener>,
    host: String,
    agent_id: havn_core::AgentId,
    secrets: crate::secrets::SecretStore,
    upstream: tokio::sync::Mutex<Option<SendRequest<Incoming>>>,
}

impl Tunnel {
    async fn forward(&self, request: Request<Incoming>) -> Response<Body> {
        match self.send(request).await {
            Ok(response) => response,
            Err((status, why)) => {
                debug!(host = %self.host, error = %why, "an opened request was not sent");
                let mut response = Response::new(Either::Right(Full::new(Bytes::from(why))));
                *response.status_mut() = status;
                response.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/plain; charset=utf-8"),
                );
                response
            }
        }
    }

    async fn send(
        &self,
        mut request: Request<Incoming>,
    ) -> Result<Response<Body>, (StatusCode, String)> {
        let refused = |why: String| (StatusCode::BAD_REQUEST, why);
        let elsewhere = || refused(format!("this tunnel goes to {} only", self.host));
        if let Some(authority) = request.uri().authority()
            && !names_host(authority.as_str(), &self.host)
        {
            return Err(elsewhere());
        }
        // One Host, naming the tunnel's: a second could route the request
        // elsewhere behind a shared front. It goes on as the tunnel's.
        let mut named = request.headers().get_all(header::HOST).iter();
        match (named.next().map(HeaderValue::to_str), named.next()) {
            (Some(Ok(host)), None) if names_host(host, &self.host) => {}
            (None, None) if request.uri().authority().is_some() => {}
            _ => return Err(elsewhere()),
        }
        let host = HeaderValue::from_str(&self.host).map_err(|e| refused(e.to_string()))?;
        request.headers_mut().insert(header::HOST, host);
        // Read for each request: a secret removed, changed or unbound since
        // the tunnel opened is no longer put in.
        let bound = self.secrets.bound(self.agent_id, &self.host).await;
        if let Some(query) = request.uri().query()
            && let Some(query) = put_in_query(query, &bound)
        {
            let mut parts = request.uri().clone().into_parts();
            let target = format!("{}?{query}", request.uri().path());
            parts.path_and_query = Some(
                target
                    .parse()
                    .map_err(|_| refused("a secret's value does not fit in the URL".into()))?,
            );
            *request.uri_mut() = hyper::Uri::from_parts(parts)
                .map_err(|_| refused("a secret's value does not fit in the URL".into()))?;
        }
        put_in_headers(request.headers_mut(), &bound).map_err(refused)?;
        if let Some(name) = misplaced(request.uri(), request.headers(), &bound) {
            return Err(refused(format!(
                "the placeholder of the secret {name} goes only in Authorization, a header that \
                 carries keys (such as X-Api-Key) or a query parameter named as one (such as \
                 api_key), as all of its value; nowhere else"
            )));
        }
        let upgrading = request.headers().contains_key(header::UPGRADE);
        let client_side = upgrading.then(|| hyper::upgrade::on(&mut request));
        let mut slot = self.upstream.lock().await;
        let open = match slot.take() {
            Some(mut sender) => sender.ready().await.is_ok().then_some(sender),
            None => None,
        };
        let mut sender = match open {
            Some(sender) => sender,
            None => self
                .opener
                .connect(&self.host)
                .await
                .map_err(|e| (StatusCode::BAD_GATEWAY, e))?,
        };
        let mut response = sender
            .send_request(request)
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("{}: {e}", self.host)))?;
        if !upgrading {
            *slot = Some(sender);
        }
        drop(slot);
        hide_in_headers(response.headers_mut(), &bound);
        if response.status() == StatusCode::SWITCHING_PROTOCOLS
            && let Some(client_side) = client_side
        {
            let host_side = hyper::upgrade::on(&mut response);
            let host = self.host.clone();
            tokio::spawn(async move {
                match (client_side.await, host_side.await) {
                    (Ok(client), Ok(upstream)) => {
                        let (mut client, mut upstream) =
                            (TokioIo::new(client), TokioIo::new(upstream));
                        if let Err(e) =
                            tokio::io::copy_bidirectional(&mut client, &mut upstream).await
                        {
                            debug!(host, error = %e, "an opened upgrade ended");
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        debug!(host, error = %e, "an opened upgrade failed")
                    }
                }
            });
        }
        Ok(response.map(Either::Left))
    }
}

/// Whether `authority` (a `Host` value or a URL's) names `host`, on the
/// HTTPS port.
fn names_host(authority: &str, host: &str) -> bool {
    let authority = authority.trim().to_ascii_lowercase();
    let name = authority.strip_suffix(":443").unwrap_or(&authority);
    name.trim_end_matches('.') == host
}

/// The value of the secret whose placeholder is all of `text`.
fn whole<'a>(text: &str, bound: &'a [Bound]) -> Option<&'a Bound> {
    bound.iter().find(|b| b.placeholder == text)
}

/// Query parameters a value is put in, as APIs name a key, matched
/// exactly, in lowercase.
const KEY_PARAMETERS: [&str; 6] = [
    "key",
    "api_key",
    "apikey",
    "token",
    "access_token",
    "auth_token",
];

/// Headers other than `Authorization` a value is put in: those APIs carry
/// keys in. A host may still show a value back in a response body, which
/// the proxy does not touch, so a secret should be bound only to the hosts
/// that use it. `X-Vault-Token` is not here: Vault answers a token's lookup
/// with the token.
pub const KEY_HEADERS: [&str; 14] = [
    "x-api-key",
    "api-key",
    "apikey",
    "x-auth-token",
    "x-access-token",
    "private-token",
    "x-goog-api-key",
    "x-subscription-token",
    "ocp-apim-subscription-key",
    "x-figma-token",
    "dd-api-key",
    "x-shopify-access-token",
    "x-rapidapi-key",
    "x-auth-key",
];

/// `query` with the value put in each parameter named as a key whose value
/// is all a placeholder; `None` when there is none.
fn put_in_query(query: &str, bound: &[Bound]) -> Option<String> {
    let mut changed = false;
    let pairs: Vec<String> = query
        .split('&')
        .map(|pair| {
            let Some((name, value)) = pair.split_once('=') else {
                return pair.to_string();
            };
            match whole(value, bound) {
                Some(b) if KEY_PARAMETERS.contains(&name.to_ascii_lowercase().as_str()) => {
                    changed = true;
                    format!("{name}={}", escape_for_url(&b.value))
                }
                _ => pair.to_string(),
            }
        })
        .collect();
    changed.then(|| pairs.join("&"))
}

/// The name of a secret whose placeholder is still in the request's head
/// once the values are put in: somewhere a value does not go.
fn misplaced(uri: &hyper::Uri, headers: &HeaderMap, bound: &[Bound]) -> Option<String> {
    let target = uri.to_string();
    let found = |text: &str| bound.iter().find(|b| text.contains(&b.placeholder));
    if let Some(b) = found(&target) {
        return Some(b.name.clone());
    }
    for (name, value) in headers {
        let bytes = value.as_bytes();
        let mut texts = vec![String::from_utf8_lossy(bytes).into_owned()];
        if *name == header::AUTHORIZATION
            && let Some((_, credentials)) = texts[0].split_once(' ')
            && let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(credentials.trim())
        {
            texts.push(String::from_utf8_lossy(&raw).into_owned());
        }
        if let Some(b) = texts.iter().find_map(|text| found(text)) {
            return Some(b.name.clone());
        }
    }
    None
}

/// `value` with what a URL cannot carry as it is percent-encoded.
fn escape_for_url(value: &str) -> String {
    escaped(value, false)
}

/// `value` percent-encoded, its hex digits in lowercase when `lower`.
fn escaped(value: &str, lower: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else if lower {
            out.push_str(&format!("%{byte:02x}"));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What a header carries in place of placeholders, put only where a
/// credential goes: `Authorization` as all of it, or its credentials after
/// its scheme (Basic decoded, as user or password), and the whole value of
/// one of [`KEY_HEADERS`].
fn credential(name: &header::HeaderName, text: &str, bound: &[Bound]) -> Option<String> {
    if *name == header::AUTHORIZATION {
        // Some APIs take a bare key, with no scheme.
        if let Some(b) = whole(text.trim(), bound) {
            return Some(b.value.clone());
        }
        let (scheme, credentials) = text.split_once(' ')?;
        let credentials = credentials.trim();
        if scheme.eq_ignore_ascii_case("basic") {
            let raw = base64::engine::general_purpose::STANDARD
                .decode(credentials)
                .ok()?;
            let pair = String::from_utf8(raw).ok()?;
            let (user, password) = pair.split_once(':')?;
            let user_value = whole(user, bound).map(|b| b.value.as_str());
            let password_value = whole(password, bound).map(|b| b.value.as_str());
            if user_value.is_none() && password_value.is_none() {
                return None;
            }
            let pair = format!(
                "{}:{}",
                user_value.unwrap_or(user),
                password_value.unwrap_or(password)
            );
            return Some(format!(
                "{scheme} {}",
                base64::engine::general_purpose::STANDARD.encode(pair)
            ));
        }
        return whole(credentials, bound).map(|b| format!("{scheme} {}", b.value));
    }
    if !KEY_HEADERS.contains(&name.as_str()) {
        return None;
    }
    whole(text.trim(), bound).map(|b| b.value.clone())
}

/// Put the values of `bound` in where the headers carry a placeholder as a
/// credential.
fn put_in_headers(headers: &mut HeaderMap, bound: &[Bound]) -> Result<(), String> {
    for (name, value) in headers.iter_mut() {
        let Ok(text) = value.to_str() else {
            continue;
        };
        if let Some(changed) = credential(name, text, bound) {
            *value = HeaderValue::from_str(&changed)
                .map_err(|_| format!("a secret's value does not fit in the {name} header"))?;
        }
    }
    Ok(())
}

/// `haystack` with each `needle` in it replaced by `with`.
fn replace_bytes(haystack: &[u8], needle: &[u8], with: &[u8]) -> Option<Vec<u8>> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut changed = false;
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
            changed = true;
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    changed.then_some(out)
}

/// Put the placeholders of `bound` back for their values in a response's
/// header values: as they are, URL-escaped and base64-encoded.
fn hide_in_headers(headers: &mut HeaderMap, bound: &[Bound]) {
    for value in headers.values_mut() {
        let mut bytes = value.as_bytes().to_vec();
        let mut changed = false;
        for b in bound {
            if b.value.chars().count() < MIN_HIDDEN_CHARS {
                continue;
            }
            use base64::engine::general_purpose::{
                STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD,
            };
            // Padded forms first: an unpadded one is within it.
            let forms = [
                b.value.clone(),
                escaped(&b.value, true),
                escaped(&b.value, false),
                STANDARD.encode(&b.value),
                URL_SAFE.encode(&b.value),
                STANDARD_NO_PAD.encode(&b.value),
                URL_SAFE_NO_PAD.encode(&b.value),
            ];
            for form in forms {
                if let Some(hidden) =
                    replace_bytes(&bytes, form.as_bytes(), b.placeholder.as_bytes())
                {
                    bytes = hidden;
                    changed = true;
                }
            }
        }
        if changed {
            *value = HeaderValue::from_bytes(&bytes)
                .unwrap_or_else(|_| HeaderValue::from_static("[secret]"));
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    const PLACEHOLDER: &str = "havn-secret-github-0a1b2c3d4e5f";

    fn github() -> Vec<Bound> {
        vec![Bound {
            name: "github".into(),
            placeholder: PLACEHOLDER.into(),
            value: "ghp_Real/Value+1".into(),
        }]
    }

    fn sent(headers: &[(&'static str, String)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.append(*name, HeaderValue::from_str(value).unwrap());
        }
        put_in_headers(&mut map, &github()).unwrap();
        map
    }

    #[test]
    fn values_go_where_a_credential_goes_only() {
        let headers = sent(&[
            ("authorization", format!("Bearer {PLACEHOLDER}")),
            ("x-api-key", PLACEHOLDER.to_string()),
            ("x-title", format!("my token is {PLACEHOLDER}")),
            ("content-type", PLACEHOLDER.to_string()),
            ("cookie", format!("t={PLACEHOLDER}")),
            ("x-vault-token", PLACEHOLDER.to_string()),
        ]);
        assert_eq!(headers["authorization"], "Bearer ghp_Real/Value+1");
        assert_eq!(headers["x-api-key"], "ghp_Real/Value+1");
        // Left as they are, so the request is refused.
        assert_eq!(
            headers["x-title"],
            format!("my token is {PLACEHOLDER}").as_str()
        );
        assert_eq!(headers["content-type"], PLACEHOLDER);
        assert_eq!(headers["x-vault-token"], PLACEHOLDER);
        assert_eq!(headers["cookie"], format!("t={PLACEHOLDER}").as_str());

        let basic = |pair: &str| {
            let encoded = base64::engine::general_purpose::STANDARD.encode(pair);
            let headers = sent(&[("authorization", format!("Basic {encoded}"))]);
            let out = headers["authorization"].to_str().unwrap().to_string();
            let raw = base64::engine::general_purpose::STANDARD
                .decode(out.strip_prefix("Basic ").unwrap())
                .unwrap();
            String::from_utf8(raw).unwrap()
        };
        assert_eq!(
            basic(&format!("x-access-token:{PLACEHOLDER}")),
            "x-access-token:ghp_Real/Value+1"
        );
        assert_eq!(basic(&format!("{PLACEHOLDER}:")), "ghp_Real/Value+1:");
        assert_eq!(
            basic(&format!("me:pre-{PLACEHOLDER}")),
            format!("me:pre-{PLACEHOLDER}")
        );

        assert_eq!(
            put_in_query(&format!("api_key={PLACEHOLDER}&q=1"), &github()).as_deref(),
            Some("api_key=ghp_Real%2FValue%2B1&q=1")
        );
        // Not in a parameter that carries content, nor within other text.
        assert_eq!(
            put_in_query(&format!("text={PLACEHOLDER}"), &github()),
            None
        );
        assert_eq!(
            put_in_query(&format!("k_e_y={PLACEHOLDER}"), &github()),
            None
        );
        assert_eq!(
            put_in_query(&format!("token=x{PLACEHOLDER}"), &github()),
            None
        );
    }

    #[test]
    fn authorization_takes_a_bare_key() {
        let headers = sent(&[("authorization", PLACEHOLDER.to_string())]);
        assert_eq!(headers["authorization"], "ghp_Real/Value+1");
        let root = "/".parse::<hyper::Uri>().unwrap();
        assert_eq!(misplaced(&root, &headers, &github()), None);
        let headers = sent(&[("authorization", format!("token {PLACEHOLDER}"))]);
        assert_eq!(headers["authorization"], "token ghp_Real/Value+1");
        // Within other text it is left, so the request is refused.
        let headers = sent(&[("authorization", format!("{PLACEHOLDER}x"))]);
        assert_eq!(headers["authorization"], format!("{PLACEHOLDER}x").as_str());
        assert_eq!(
            misplaced(&root, &headers, &github()).as_deref(),
            Some("github")
        );
    }

    #[test]
    fn a_placeholder_left_anywhere_in_the_head_is_found() {
        let bound = github();
        let uri = |target: &str| target.parse::<hyper::Uri>().unwrap();
        let none = HeaderMap::new();
        assert_eq!(misplaced(&uri("/v1?q=1"), &none, &bound), None);
        assert_eq!(
            misplaced(
                &uri(&format!("/repos/o/r/contents/{PLACEHOLDER}")),
                &none,
                &bound
            )
            .as_deref(),
            Some("github")
        );
        let headers = sent(&[("content-type", PLACEHOLDER.to_string())]);
        assert_eq!(
            misplaced(&uri("/"), &headers, &bound).as_deref(),
            Some("github")
        );
        let pair = base64::engine::general_purpose::STANDARD.encode(format!("me:x{PLACEHOLDER}"));
        let headers = sent(&[("authorization", format!("Basic {pair}"))]);
        assert_eq!(
            misplaced(&uri("/"), &headers, &bound).as_deref(),
            Some("github")
        );
        let headers = sent(&[
            ("authorization", format!("Bearer {PLACEHOLDER}")),
            ("x-api-key", PLACEHOLDER.to_string()),
        ]);
        assert_eq!(misplaced(&uri("/"), &headers, &bound), None);
    }

    #[test]
    fn values_are_hidden_in_response_headers_in_each_form() {
        let mut response = HeaderMap::new();
        response.insert("x-echo", HeaderValue::from_static("token ghp_Real/Value+1"));
        response.insert(
            "location",
            HeaderValue::from_static("https://x.example/?t=ghp_Real%2FValue%2B1"),
        );
        let encoded = base64::engine::general_purpose::STANDARD.encode("ghp_Real/Value+1");
        response.insert("x-b64", HeaderValue::from_str(&encoded).unwrap());
        let url_safe = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("ghp_Real/Value+1");
        response.insert("x-b64url", HeaderValue::from_str(&url_safe).unwrap());
        response.insert(
            "x-lower",
            HeaderValue::from_static("t=ghp_Real%2fValue%2b1"),
        );
        response.insert(
            "x-bytes",
            HeaderValue::from_bytes(b"\xffghp_Real/Value+1").unwrap(),
        );
        hide_in_headers(&mut response, &github());
        assert_eq!(response["x-echo"], format!("token {PLACEHOLDER}").as_str());
        assert_eq!(
            response["location"],
            format!("https://x.example/?t={PLACEHOLDER}").as_str()
        );
        assert_eq!(response["x-b64"], PLACEHOLDER);
        assert_eq!(response["x-b64url"], PLACEHOLDER);
        assert_eq!(response["x-lower"], format!("t={PLACEHOLDER}").as_str());
        assert_eq!(
            response["x-bytes"].as_bytes(),
            [b"\xff".as_slice(), PLACEHOLDER.as_bytes()].concat()
        );
    }

    #[test]
    fn a_value_that_cannot_be_a_header_is_refused() {
        let bound = vec![Bound {
            name: "pem".into(),
            placeholder: "havn-secret-pem-000000000000".into(),
            value: "line one\nline two".into(),
        }];
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-api-key",
            HeaderValue::from_static("havn-secret-pem-000000000000"),
        );
        assert!(put_in_headers(&mut headers, &bound).is_err());
    }

    #[test]
    fn a_tunnel_names_its_own_host_only() {
        assert!(names_host("api.github.com", "api.github.com"));
        assert!(names_host("API.GitHub.com:443", "api.github.com"));
        assert!(!names_host("api.github.com:8443", "api.github.com"));
        assert!(!names_host("evil.example.com", "api.github.com"));
    }

    #[tokio::test]
    async fn the_ca_is_made_once_and_signs_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let first = Opener::load_or_create(dir.path()).unwrap();
        let again = Opener::load_or_create(dir.path()).unwrap();
        assert_eq!(first.ca_pem(), again.ca_pem());
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(dir.path().join(CA_KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        // A client trusting the CA read back accepts the host's
        // certificate the opener makes.
        use rustls::pki_types::pem::PemObject as _;
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(again.ca_pem().as_bytes()).unwrap())
            .unwrap();
        let client = rustls::ClientConfig::builder_with_provider(Arc::clone(&again.provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let server = again.server_config("api.github.com").unwrap();
        let (a, b) = tokio::io::duplex(64 * 1024);
        let accept = tokio::spawn(async move {
            tokio_rustls::TlsAcceptor::from(server)
                .accept(b)
                .await
                .map(|_| ())
        });
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
        let name = ServerName::try_from("api.github.com").unwrap();
        let opened = connector
            .connect(name, a)
            .await
            .expect("the client trusts the host's certificate");
        accept.await.unwrap().unwrap();
        drop(opened);
    }
}
