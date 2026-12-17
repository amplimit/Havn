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
//! ([`KEY_PARAMETERS`]); or, when the secret's owner named where it goes
//! (issue #403, [`Place`]), there only, a path fixed from its start among
//! them. A request with a placeholder anywhere else in its head (the path
//! but where its owner named, another header, other text) is refused, and
//! a body is never touched: a value put there could be posted where the
//! agent reads it back (a message's text, a file's name or type, an
//! object's metadata, a URL another service fetches). A request must have
//! one `Host`, naming the tunnel's host, as a shared front could route it
//! elsewhere.
//!
//! The agent never holds a value, so what the host sends back is looked
//! through as well: in its headers, body and trailers a value goes back to
//! its placeholder in each of its forms ([`forms_of`]); one the host
//! changes otherwise is not found. What the proxy cannot look through it
//! refuses: the request asks for no coding and no range, a response in a
//! coding all the same is answered with 502, and an upgrade (a WebSocket)
//! is refused, as what comes after one is framed. A reason phrase of the
//! host's own is not passed on. Every other tunnel stays closed to the
//! proxy, as before.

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
const CA_NAME: &str = "Lanting egress proxy";
const CA_YEARS: i64 = 10;
/// Days before its end a CA is made again, at a start.
const CA_RENEW_DAYS: i64 = 365;
/// Days a host's certificate is valid, and how long one is used: well
/// before it ends.
const LEAF_DAYS: i64 = 7;
const LEAF_REUSE: Duration = Duration::from_secs(24 * 60 * 60);
/// Hosts' certificates kept.
const MAX_LEAVES: usize = 256;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
/// How long an opened connection waits for a request's head.
const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Values shorter than this are not looked for in what a host sends back,
/// as they would match too much; they are still put in requests.
const MIN_HIDDEN_CHARS: usize = lanting_core::secret_ref::MIN_REDACTED_CHARS;

/// A secret of the agent's that goes to the host: what the agent holds,
/// the value put in its place, and where in a request it goes.
#[derive(Clone)]
pub struct Bound {
    pub name: String,
    pub placeholder: String,
    pub value: String,
    pub places: Places,
}

/// Where in a request a secret goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Places {
    /// Where a credential goes: its owner named no place.
    Credential,
    /// Only where its owner named.
    Named(Vec<Place>),
    /// Nowhere: the places kept for it do not read. Its value is still
    /// looked for in what the host sends back, and its placeholder refused.
    Unreadable,
}

impl std::fmt::Debug for Bound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bound")
            .field("name", &self.name)
            .field("places", &self.places)
            .finish_non_exhaustive()
    }
}

impl Bound {
    /// Whether the value goes `at` that part of a request.
    fn goes(&self, at: &At<'_>) -> bool {
        match &self.places {
            Places::Credential => match at {
                At::Scheme => true,
                At::Header(name) => *name == "authorization" || KEY_HEADERS.contains(name),
                At::Query(name) => KEY_PARAMETERS.contains(&name.to_ascii_lowercase().as_str()),
            },
            Places::Named(places) => places.iter().any(|place| match (place, at) {
                (Place::Authorization, At::Scheme) => true,
                (Place::Header(named), At::Header(name)) => named == name,
                (Place::Query(named), At::Query(name)) => named == name,
                _ => false,
            }),
            Places::Unreadable => false,
        }
    }

    /// The path places named for it.
    fn paths(&self) -> impl Iterator<Item = (&str, bool)> {
        let named = match &self.places {
            Places::Named(places) => places.as_slice(),
            Places::Credential | Places::Unreadable => &[],
        };
        named.iter().filter_map(|place| match place {
            Place::Path { prefix, slash } => Some((prefix.as_str(), *slash)),
            _ => None,
        })
    }

    /// Where the value goes, as the agent is told.
    fn where_it_goes(&self) -> String {
        match &self.places {
            Places::Credential => "Authorization, a header that carries keys (such as \
                                   X-Api-Key) or a query parameter named as one (such as \
                                   api_key), as all of its value"
                .to_string(),
            Places::Named(places) => places
                .iter()
                .map(Place::text)
                .collect::<Vec<_>>()
                .join(", "),
            Places::Unreadable => "no place now: the places kept for it do not read, and its \
                                   owner has to save them again"
                .to_string(),
        }
    }
}

/// Where in a request the value of a protected secret goes, as its owner
/// named it (issue #403): one of these, as text, for each place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// `authorization`: `Authorization` after its scheme, Basic decoded
    /// (as user or password).
    Authorization,
    /// `header <name>`: all of the header's value. `header authorization`
    /// is all of `Authorization`, for an API that takes a bare key there.
    Header(String),
    /// `query <name>`: all of the query parameter's value, named exactly.
    Query(String),
    /// `path <prefix>{}` or `path <prefix>{}/`: the path, from its start,
    /// is `prefix`, then the value, ending its segment (followed by `/`
    /// when `slash`), as Telegram's `/bot{}/`. Fixed from the start, so the
    /// agent cannot make a file or object named after the value.
    Path { prefix: String, slash: bool },
}

/// Headers a value never goes in: those that frame the message or route
/// it, and those the proxy sets or takes away itself.
const NOT_PLACES: [&str; 21] = [
    "host",
    "content-length",
    "transfer-encoding",
    "connection",
    "upgrade",
    "te",
    "trailer",
    "keep-alive",
    "expect",
    "proxy-authorization",
    "proxy-connection",
    "accept-encoding",
    "content-encoding",
    "range",
    "if-range",
    "forwarded",
    "x-forwarded-host",
    "x-forwarded-for",
    "x-original-url",
    "x-rewrite-url",
    "x-http-method-override",
];

/// Characters of a place's name or path past the kind: those a header
/// name, a query parameter name and a path take as they are.
fn unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~')
}

impl Place {
    /// The place `text` names, as [`Place::text`] writes it.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (kind, rest) = text
            .split_once(char::is_whitespace)
            .map_or((text, ""), |(kind, rest)| (kind, rest.trim()));
        let wrong = || {
            format!(
                "{text:?} is not a place: authorization, header <name>, query <name> or path \
                 <pattern>, such as header X-Api-Key, query key or path /bot{{}}/"
            )
        };
        match kind.to_ascii_lowercase().as_str() {
            "authorization" if rest.is_empty() => Ok(Self::Authorization),
            "header" => {
                let name = rest.to_ascii_lowercase();
                let token = |c: char| unreserved(c) || "!#$%&'*+^`|".contains(c);
                if name.is_empty() || name.len() > 64 || !name.chars().all(token) {
                    return Err(wrong());
                }
                if NOT_PLACES.contains(&name.as_str()) {
                    return Err(format!(
                        "a secret's value does not go in {rest}: it frames or routes the request"
                    ));
                }
                Ok(Self::Header(name))
            }
            "query" => {
                if rest.is_empty() || rest.len() > 64 || !rest.chars().all(unreserved) {
                    return Err(wrong());
                }
                Ok(Self::Query(rest.to_string()))
            }
            "path" => {
                let (prefix, slash) = match rest.strip_suffix("{}/") {
                    Some(prefix) => (prefix, true),
                    None => (rest.strip_suffix("{}").ok_or_else(wrong)?, false),
                };
                // Past the leading `/`, every segment but the one the value
                // ends; empty, `.` and `..` segments are read otherwise by
                // hosts.
                let whole_segments = || {
                    let mut segments: Vec<&str> = prefix.get(1..)?.split('/').collect();
                    segments.pop();
                    Some(
                        segments
                            .iter()
                            .all(|s| !s.is_empty() && *s != "." && *s != ".."),
                    )
                };
                let fits = prefix.starts_with('/')
                    && prefix.len() <= 128
                    && prefix.chars().all(|c| unreserved(c) || c == '/')
                    && whole_segments() == Some(true);
                if !fits {
                    return Err(format!(
                        "{text:?} is not a path a value goes in: it begins with /, names the \
                         path from its start, and ends with {{}} or {{}}/, where the value \
                         goes, as /bot{{}}/"
                    ));
                }
                Ok(Self::Path {
                    prefix: prefix.to_string(),
                    slash,
                })
            }
            _ => Err(wrong()),
        }
    }

    /// The place as text, as it is kept.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Authorization => "authorization".into(),
            Self::Header(name) => format!("header {name}"),
            Self::Query(name) => format!("query {name}"),
            Self::Path { prefix, slash } => {
                format!("path {prefix}{{}}{}", if *slash { "/" } else { "" })
            }
        }
    }
}

/// A part of a request's head a placeholder can be all of.
enum At<'a> {
    /// `Authorization` after its scheme.
    Scheme,
    /// A header, by its name in lowercase.
    Header(&'a str),
    /// A query parameter, by its name.
    Query(&'a str),
}

type Body = Either<Hidden<Incoming>, Full<Bytes>>;

/// The CA, the hosts' certificates made so far, and the TLS the proxy
/// speaks to the hosts.
pub struct Opener {
    ca_pem: String,
    issuer: rcgen::Issuer<'static, rcgen::KeyPair>,
    provider: Arc<rustls::crypto::CryptoProvider>,
    leaves: std::sync::Mutex<HashMap<String, (Arc<rustls::ServerConfig>, Instant)>>,
    upstream: tokio_rustls::TlsConnector,
    /// In tests, where every host is served: a local server, not a public
    /// address on 443.
    #[cfg(test)]
    upstream_at: Option<std::net::SocketAddr>,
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
    name.push(rcgen::DnType::OrganizationName, "Lanting");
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

/// Write `contents` to `path` whole, readable by the gateway's user only:
/// to a file beside it first, then in its place.
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut next = path.as_os_str().to_owned();
    next.push(".next");
    let next = std::path::PathBuf::from(next);
    let _ = std::fs::remove_file(&next);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&next)
        .and_then(|mut file| {
            file.write_all(contents.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&next, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    written
}

/// The CA in `cert_path` and `key_path`; `Err(None)` when there is none,
/// and `Err(Some(why))` when it is to be made again: cut short, not of its
/// key, or ending within [`CA_RENEW_DAYS`]. A file that cannot be read for
/// another reason is an error, and the CA is not made again over it.
fn read_ca(
    cert_path: &Path,
    key_path: &Path,
) -> anyhow::Result<Result<(String, rcgen::KeyPair), Option<String>>> {
    let read = |path: &Path| match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        // Bytes that are no text: cut short or overwritten.
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Ok(Some(String::new())),
        Err(e) => Err(anyhow::Error::new(e).context(format!("reading {}", path.display()))),
    };
    let (cert, key) = match (read(cert_path)?, read(key_path)?) {
        (None, None) => return Ok(Err(None)),
        (Some(cert), Some(key)) => (cert, key),
        _ => return Ok(Err(Some("its certificate or its key is missing".into()))),
    };
    let Ok(key) = rcgen::KeyPair::from_pem(&key) else {
        return Ok(Err(Some("its key cannot be read".into())));
    };
    let ends = match ca_ends(&cert, &key) {
        Ok(ends) => ends,
        Err(why) => return Ok(Err(Some(why))),
    };
    if ends - chrono::Utc::now().timestamp() < CA_RENEW_DAYS * 24 * 60 * 60 {
        return Ok(Err(Some(format!("it ends within {CA_RENEW_DAYS} days"))));
    }
    Ok(Ok((cert, key)))
}

/// When the CA certificate `pem` ends, in seconds since the epoch, if it is
/// the certificate of `key`.
fn ca_ends(pem: &str, key: &rcgen::KeyPair) -> Result<i64, String> {
    let unread = || "its certificate cannot be read".to_string();
    let (_, pem) = x509_parser::pem::parse_x509_pem(pem.as_bytes()).map_err(|_| unread())?;
    let cert = pem.parse_x509().map_err(|_| unread())?;
    use rcgen::PublicKeyData as _;
    if cert.public_key().raw != key.subject_public_key_info().as_slice() {
        return Err("its certificate is not of its key".into());
    }
    Ok(cert.validity().not_after.timestamp())
}

/// Make a CA and write it to `cert_path` and `key_path`.
fn make_ca(cert_path: &Path, key_path: &Path) -> anyhow::Result<(String, rcgen::KeyPair)> {
    let key = rcgen::KeyPair::generate().context("making the egress proxy's CA key")?;
    let mut params = ca_params();
    valid_for(&mut params, CA_YEARS * 365);
    let cert = params
        .self_signed(&key)
        .context("making the egress proxy's CA certificate")?;
    let ca_pem = cert.pem();
    // Each written whole; one left from before the other is written is not
    // of its key, and both are made again at the next start.
    write_private(cert_path, &ca_pem)
        .with_context(|| format!("writing {}", cert_path.display()))?;
    write_private(key_path, &key.serialize_pem())
        .with_context(|| format!("writing {}", key_path.display()))?;
    info!(path = %cert_path.display(), "made the egress proxy's CA");
    Ok((ca_pem, key))
}

impl Opener {
    /// Read the CA from `dir`, or make one there when there is none or the
    /// one there is to be made again.
    pub fn load_or_create(dir: &Path) -> anyhow::Result<Self> {
        let cert_path = dir.join(CA_CERT_FILE);
        let key_path = dir.join(CA_KEY_FILE);
        let (ca_pem, key) = match read_ca(&cert_path, &key_path)? {
            Ok(ca) => ca,
            Err(why) => {
                if let Some(why) = why {
                    warn!(
                        path = %cert_path.display(),
                        why,
                        "making the egress proxy's CA again: protected agents started before \
                         trust the old one until they are restarted"
                    );
                }
                make_ca(&cert_path, &key_path)?
            }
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
            #[cfg(test)]
            upstream_at: None,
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
        agent_id: lanting_core::AgentId,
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
        #[cfg(test)]
        let tcp = match self.upstream_at {
            Some(at) => TcpStream::connect(at).await.map_err(|e| e.to_string())?,
            None => crate::egress_proxy::connect_public(host, 443).await?,
        };
        #[cfg(not(test))]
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
    agent_id: lanting_core::AgentId,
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
        let path = put_in_path(request.uri().path(), &bound);
        let query = request
            .uri()
            .query()
            .and_then(|query| put_in_query(query, &bound));
        if path.is_some() || query.is_some() {
            let mut parts = request.uri().clone().into_parts();
            let path = path.unwrap_or_else(|| request.uri().path().to_string());
            let target = match query.or_else(|| request.uri().query().map(str::to_string)) {
                Some(query) => format!("{path}?{query}"),
                None => path,
            };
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
            let places = bound
                .iter()
                .find(|b| b.name == name)
                .map(Bound::where_it_goes)
                .unwrap_or_default();
            return Err(refused(format!(
                "the placeholder of the secret {name} goes only in {places}; nowhere else"
            )));
        }
        let hider = Hider::new(&bound).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let upgrading = request.headers().contains_key(header::UPGRADE);
        if !hider.is_empty() {
            if upgrading {
                return Err(refused(
                    "a connection to a host a protected secret is bound to takes no upgrade \
                     (such as a WebSocket): the proxy cannot look through what comes after one \
                     for the secret's value"
                        .into(),
                ));
            }
            ask_for_plain(request.headers_mut());
        }
        let head = request.method() == hyper::Method::HEAD;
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
        // A reason phrase of the host's own is not passed on: the status's
        // is sent in its place.
        response
            .extensions_mut()
            .remove::<hyper::ext::ReasonPhrase>();
        hider.hide_headers(response.headers_mut());
        if !hider.is_empty() {
            let status = response.status();
            let bodiless = head
                || status.is_informational()
                || status == StatusCode::NO_CONTENT
                || status == StatusCode::NOT_MODIFIED;
            if !bodiless {
                if let Some(coding) = unplain(response.headers()) {
                    return Err((
                        StatusCode::BAD_GATEWAY,
                        format!(
                            "{} answered in the {coding} coding though asked for none, and the \
                             proxy cannot look through that for a secret's value",
                            self.host
                        ),
                    ));
                }
                // A value hidden changes the body's length.
                response.headers_mut().remove(header::CONTENT_LENGTH);
            }
        }
        // Only with nothing to look for: an upgrade is refused otherwise.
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
        Ok(response.map(|inner| Either::Left(Hidden::new(inner, hider))))
    }
}

/// Whether `authority` (a `Host` value or a URL's) names `host`, on the
/// HTTPS port.
fn names_host(authority: &str, host: &str) -> bool {
    let authority = authority.trim().to_ascii_lowercase();
    let name = authority.strip_suffix(":443").unwrap_or(&authority);
    name.trim_end_matches('.') == host
}

/// The secret whose placeholder is all of `text`, when its value goes
/// `at` that part of the request.
fn whole<'a>(text: &str, bound: &'a [Bound], at: &At<'_>) -> Option<&'a Bound> {
    bound.iter().find(|b| b.placeholder == text && b.goes(at))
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
/// keys in. `X-Vault-Token` is not here: Vault answers a token's lookup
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

/// `query` with the value put in each parameter whose value is all a
/// placeholder, where the secret goes; `None` when there is none.
fn put_in_query(query: &str, bound: &[Bound]) -> Option<String> {
    let mut changed = false;
    let pairs: Vec<String> = query
        .split('&')
        .map(|pair| {
            let Some((name, value)) = pair.split_once('=') else {
                return pair.to_string();
            };
            match whole(value, bound, &At::Query(name)) {
                Some(b) => {
                    changed = true;
                    format!("{name}={}", escape_for_url(&b.value))
                }
                None => pair.to_string(),
            }
        })
        .collect();
    changed.then(|| pairs.join("&"))
}

/// `path` with the value put in where a secret's [`Place::Path`] says,
/// the placeholder being all of that segment past the prefix; `None` when
/// it is nowhere so.
fn put_in_path(path: &str, bound: &[Bound]) -> Option<String> {
    for b in bound {
        for (prefix, slash) in b.paths() {
            let Some(rest) = path
                .strip_prefix(prefix)
                .and_then(|rest| rest.strip_prefix(b.placeholder.as_str()))
            else {
                continue;
            };
            if rest.starts_with('/') || (!slash && rest.is_empty()) {
                return Some(format!(
                    "{prefix}{}{rest}",
                    escape_for_path(&b.value, false)
                ));
            }
        }
    }
    None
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

/// `value` as one path segment: percent-encoded but for `:` and `@`, which
/// a segment carries as they are (a Telegram bot's token has a `:`), the
/// hex digits in lowercase when `lower`. A value of dots alone is all
/// encoded, so it is never a `.` or `..` segment.
fn escape_for_path(value: &str, lower: bool) -> String {
    if value.chars().all(|c| c == '.') {
        return value.replace('.', if lower { "%2e" } else { "%2E" });
    }
    value
        .split_inclusive([':', '@'])
        .map(|part| match part.strip_suffix([':', '@']) {
            Some(before) => format!("{}{}", escaped(before, lower), &part[before.len()..]),
            None => escaped(part, lower),
        })
        .collect()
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

/// What a header carries in place of placeholders, put only where the
/// secret goes ([`Bound::goes`]): by default `Authorization` as all of it,
/// or its credentials after its scheme (Basic decoded, as user or
/// password), and the whole value of one of [`KEY_HEADERS`].
fn credential(name: &header::HeaderName, text: &str, bound: &[Bound]) -> Option<String> {
    let as_whole = At::Header(name.as_str());
    if *name == header::AUTHORIZATION {
        // Some APIs take a bare key, with no scheme.
        if let Some(b) = whole(text.trim(), bound, &as_whole) {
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
            let user_value = whole(user, bound, &At::Scheme).map(|b| b.value.as_str());
            let password_value = whole(password, bound, &At::Scheme).map(|b| b.value.as_str());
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
        return whole(credentials, bound, &At::Scheme).map(|b| format!("{scheme} {}", b.value));
    }
    whole(text.trim(), bound, &as_whole).map(|b| b.value.clone())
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

/// The forms a value is found in: as it is and escaped as in a JSON or
/// other quoted string (as output is redacted), URL-escaped (either case,
/// and as the proxy puts it in a path), and base64-encoded (standard or
/// URL-safe, padded or not, alone or within a longer base64 text, as the
/// proxy sends it in Basic credentials).
fn forms_of(b: &Bound) -> Vec<String> {
    use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
    let value = b.value.as_str();
    let mut forms: Vec<String> = lanting_core::secret_ref::redaction_list([(&b.name, &b.value)])
        .into_iter()
        .map(|(form, _)| form)
        .collect();
    // JSON that escapes `/` too, as PHP's does.
    let json = serde_json::to_string(value).unwrap_or_default();
    forms.push(
        json.get(1..json.len().saturating_sub(1))
            .unwrap_or_default()
            .replace('/', "\\/"),
    );
    forms.extend([
        escaped(value, true),
        escaped(value, false),
        escape_for_path(value, true),
        escape_for_path(value, false),
        STANDARD.encode(value),
        URL_SAFE.encode(value),
    ]);
    for engine in [&STANDARD_NO_PAD, &URL_SAFE_NO_PAD] {
        forms.push(engine.encode(value));
        forms.extend((0..3).map(|offset| base64_within(engine, value.as_bytes(), offset)));
    }
    forms.retain(|form| !form.is_empty());
    forms.sort();
    forms.dedup();
    forms
}

/// The base64 of `value` within a longer text, `offset` bytes (0 to 2) past
/// the start of a group of three: the characters that depend on its bytes
/// only, not on those around it.
fn base64_within(engine: &base64::engine::GeneralPurpose, value: &[u8], offset: usize) -> String {
    let mut bytes = vec![0u8; offset];
    bytes.extend_from_slice(value);
    let encoded = engine.encode(&bytes);
    // The first characters carry the bytes before; the last, when the value
    // ends within a group, those after.
    let front = [0, 2, 3][offset.min(2)];
    let back = usize::from(!bytes.len().is_multiple_of(3));
    encoded
        .get(front..encoded.len().saturating_sub(back))
        .unwrap_or_default()
        .to_string()
}

/// Puts the placeholders of a tunnel's secrets back for their values in
/// what the host sends, each value in each of its forms ([`forms_of`]), the
/// longest found first, so a value that begins another does not leave the
/// other's end. What it is given in parts it hides as one text: the end of
/// a part that may begin a value waits for the next part.
struct Hider {
    forms: Vec<Vec<u8>>,
    placeholders: Vec<Vec<u8>>,
    matcher: Option<aho_corasick::AhoCorasick>,
    tail: Vec<u8>,
}

impl Hider {
    fn new(bound: &[Bound]) -> Result<Self, String> {
        let mut forms = Vec::new();
        let mut placeholders = Vec::new();
        for b in bound
            .iter()
            .filter(|b| b.value.chars().count() >= MIN_HIDDEN_CHARS)
        {
            for form in forms_of(b) {
                forms.push(form.into_bytes());
                placeholders.push(b.placeholder.as_bytes().to_vec());
            }
        }
        let matcher = if forms.is_empty() {
            None
        } else {
            Some(
                aho_corasick::AhoCorasick::builder()
                    .match_kind(aho_corasick::MatchKind::LeftmostLongest)
                    .build(&forms)
                    .map_err(|e| format!("the secrets' values cannot be looked for: {e}"))?,
            )
        };
        Ok(Self {
            forms,
            placeholders,
            matcher,
            tail: Vec::new(),
        })
    }

    /// Whether there is no value to hide.
    fn is_empty(&self) -> bool {
        self.matcher.is_none()
    }

    /// `text` with the values found in it that begin before `before`
    /// hidden, up to the end of the last one; and where that ends.
    fn replace(&self, text: &[u8], before: usize) -> (Vec<u8>, usize) {
        let mut out = Vec::with_capacity(text.len());
        let mut at = 0;
        if let Some(matcher) = &self.matcher {
            for found in matcher.find_iter(text) {
                if found.start() >= before {
                    break;
                }
                out.extend_from_slice(&text[at..found.start()]);
                out.extend_from_slice(&self.placeholders[found.pattern().as_usize()]);
                at = found.end();
            }
        }
        (out, at)
    }

    /// How many bytes at the end of `text` begin a form without being all
    /// of it.
    fn partial(&self, text: &[u8]) -> usize {
        let most = self
            .forms
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(1)
            .saturating_sub(1)
            .min(text.len());
        (1..=most)
            .rev()
            .find(|&k| {
                let end = &text[text.len() - k..];
                self.forms
                    .iter()
                    .any(|form| form.len() > k && form.starts_with(end))
            })
            .unwrap_or(0)
    }

    /// `text`, whole, with the values in it hidden; `None` when there is
    /// none.
    fn hide_whole(&self, text: &[u8]) -> Option<Vec<u8>> {
        let (mut out, at) = self.replace(text, text.len());
        if at == 0 {
            return None;
        }
        out.extend_from_slice(&text[at..]);
        Some(out)
    }

    /// The next part of what the host sends, hidden, but for an end that
    /// may begin a value, kept for the next part; with `last`, all of it.
    fn hide(&mut self, part: &[u8], last: bool) -> Vec<u8> {
        let mut text = std::mem::take(&mut self.tail);
        text.extend_from_slice(part);
        if self.is_empty() {
            return text;
        }
        let keep_from = if last {
            text.len()
        } else {
            text.len() - self.partial(&text)
        };
        let (mut out, at) = self.replace(&text, keep_from);
        let cut = keep_from.max(at);
        out.extend_from_slice(&text[at..cut]);
        self.tail = text[cut..].to_vec();
        out
    }

    /// The values hidden in each of `headers`.
    fn hide_headers(&self, headers: &mut HeaderMap) {
        for value in headers.values_mut() {
            if let Some(hidden) = self.hide_whole(value.as_bytes()) {
                *value = HeaderValue::from_bytes(&hidden)
                    .unwrap_or_else(|_| HeaderValue::from_static("[secret]"));
            }
        }
    }
}

/// A host's response body, with the values hidden in its data and its
/// trailers.
struct Hidden<B> {
    inner: B,
    hider: Hider,
    trailers: Option<HeaderMap>,
    ended: bool,
}

impl<B> Hidden<B> {
    fn new(inner: B, hider: Hider) -> Self {
        Self {
            inner,
            hider,
            trailers: None,
            ended: false,
        }
    }
}

impl<B> hyper::body::Body for Hidden<B>
where
    B: hyper::body::Body<Data = Bytes> + Unpin,
{
    type Data = Bytes;
    type Error = B::Error;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, B::Error>>> {
        use hyper::body::Frame;
        use std::task::Poll;
        let this = &mut *self;
        loop {
            if let Some(trailers) = this.trailers.take() {
                return Poll::Ready(Some(Ok(Frame::trailers(trailers))));
            }
            if this.ended {
                return Poll::Ready(None);
            }
            let frame = match std::pin::Pin::new(&mut this.inner).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Some(Err(e))),
                Poll::Ready(Some(Ok(frame))) => frame,
                Poll::Ready(None) => {
                    this.ended = true;
                    let rest = this.hider.hide(&[], true);
                    if rest.is_empty() {
                        continue;
                    }
                    return Poll::Ready(Some(Ok(Frame::data(Bytes::from(rest)))));
                }
            };
            match frame.into_data() {
                Ok(data) => {
                    let out = this.hider.hide(&data, false);
                    if !out.is_empty() {
                        return Poll::Ready(Some(Ok(Frame::data(Bytes::from(out)))));
                    }
                }
                Err(frame) => {
                    if let Ok(mut trailers) = frame.into_trailers() {
                        this.hider.hide_headers(&mut trailers);
                        this.trailers = Some(trailers);
                        let rest = this.hider.hide(&[], true);
                        if !rest.is_empty() {
                            return Poll::Ready(Some(Ok(Frame::data(Bytes::from(rest)))));
                        }
                    }
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.ended && self.trailers.is_none() && self.hider.tail.is_empty()
    }
}

/// Ask the host for what the proxy can look through: the body in no coding
/// (`Accept-Encoding: identity`, and no transfer coding but chunked, which
/// hyper takes off), and all of it, not a range.
fn ask_for_plain(headers: &mut HeaderMap) {
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    headers.remove(header::TE);
    headers.remove(header::RANGE);
    headers.remove(header::IF_RANGE);
}

/// A coding a response's body is in that the proxy cannot look through: a
/// content coding but `identity`, or a transfer coding but `chunked`, in
/// any of the header's lines and lists.
fn unplain(headers: &HeaderMap) -> Option<String> {
    let codings = |name: header::HeaderName, plain: &'static str| {
        headers
            .get_all(name)
            .iter()
            .flat_map(|value| {
                String::from_utf8_lossy(value.as_bytes())
                    .split(',')
                    .map(|coding| coding.trim().to_ascii_lowercase())
                    .collect::<Vec<_>>()
            })
            .find(|coding| !coding.is_empty() && coding != plain)
    };
    codings(header::CONTENT_ENCODING, "identity")
        .or_else(|| codings(header::TRANSFER_ENCODING, "chunked"))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    const PLACEHOLDER: &str = "lanting-secret-github-0a1b2c3d4e5f";

    fn github() -> Vec<Bound> {
        vec![Bound {
            name: "github".into(),
            placeholder: PLACEHOLDER.into(),
            value: "ghp_Real/Value+1".into(),
            places: Places::Credential,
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

    fn placed(places: &[&str]) -> Vec<Bound> {
        let mut bound = github();
        bound[0].places = Places::Named(places.iter().map(|p| Place::parse(p).unwrap()).collect());
        bound
    }

    #[test]
    fn places_read_as_they_are_written() {
        for (text, kept) in [
            ("authorization", "authorization"),
            ("Authorization", "authorization"),
            ("header X-Bot-Token", "header x-bot-token"),
            ("header  authorization", "header authorization"),
            ("query access_key", "query access_key"),
            ("path /bot{}/", "path /bot{}/"),
            ("path /{}", "path /{}"),
            ("path /v1/keys/k-{}/", "path /v1/keys/k-{}/"),
        ] {
            assert_eq!(Place::parse(text).unwrap().text(), kept, "{text}");
        }
        for wrong in [
            "",
            "authorization basic",
            "header",
            "header x y",
            "header Transfer-Encoding",
            "header accept-encoding",
            "query",
            "query a&b",
            "path",
            "path {}",
            "path /bot",
            "path /bot{}/x",
            "path /a/../b/{}",
            "path /a/./{}",
            "path //{}",
            "path /a b/{}",
            "path /a%2f/{}",
            "path /{}{}",
            "body x",
        ] {
            assert!(Place::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_secret_whose_owner_named_places_goes_there_only() {
        let bound = placed(&["header x-bot-token", "query access_key"]);
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("x-bot-token", PLACEHOLDER.to_string()),
            ("x-api-key", PLACEHOLDER.to_string()),
            ("authorization", format!("Bearer {PLACEHOLDER}")),
        ] {
            headers.append(name, HeaderValue::from_str(&value).unwrap());
        }
        put_in_headers(&mut headers, &bound).unwrap();
        assert_eq!(headers["x-bot-token"], "ghp_Real/Value+1");
        // Where a credential goes by default, it no longer does.
        assert_eq!(headers["x-api-key"], PLACEHOLDER);
        assert_eq!(
            headers["authorization"],
            format!("Bearer {PLACEHOLDER}").as_str()
        );
        assert_eq!(
            misplaced(&"/".parse().unwrap(), &headers, &bound).as_deref(),
            Some("github")
        );
        assert_eq!(
            put_in_query(&format!("access_key={PLACEHOLDER}"), &bound).as_deref(),
            Some("access_key=ghp_Real%2FValue%2B1")
        );
        // Named exactly.
        assert_eq!(
            put_in_query(&format!("Access_Key={PLACEHOLDER}"), &bound),
            None
        );
        assert_eq!(
            put_in_query(&format!("api_key={PLACEHOLDER}"), &bound),
            None
        );
        assert!(bound[0].where_it_goes().contains("header x-bot-token"));
    }

    #[test]
    fn authorization_bare_or_after_a_scheme_is_as_the_owner_names_it() {
        let scheme = placed(&["authorization"]);
        let mut headers = HeaderMap::new();
        headers.insert("authorization", HeaderValue::from_str(PLACEHOLDER).unwrap());
        put_in_headers(&mut headers, &scheme).unwrap();
        assert_eq!(headers["authorization"], PLACEHOLDER, "no bare key");
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {PLACEHOLDER}")).unwrap(),
        );
        put_in_headers(&mut headers, &scheme).unwrap();
        assert_eq!(headers["authorization"], "Bearer ghp_Real/Value+1");

        let bare = placed(&["header authorization"]);
        headers.insert("authorization", HeaderValue::from_str(PLACEHOLDER).unwrap());
        put_in_headers(&mut headers, &bare).unwrap();
        assert_eq!(headers["authorization"], "ghp_Real/Value+1");
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {PLACEHOLDER}")).unwrap(),
        );
        put_in_headers(&mut headers, &bare).unwrap();
        assert_eq!(
            headers["authorization"],
            format!("Bearer {PLACEHOLDER}").as_str(),
            "after a scheme only when named"
        );
    }

    #[test]
    fn a_path_place_takes_the_value_at_its_place_only() {
        let bound = placed(&["path /bot{}/"]);
        assert_eq!(
            put_in_path(&format!("/bot{PLACEHOLDER}/sendMessage"), &bound).as_deref(),
            Some("/botghp_Real%2FValue%2B1/sendMessage")
        );
        for elsewhere in [
            format!("/files/bot{PLACEHOLDER}/x"),
            format!("/bot{PLACEHOLDER}x/sendMessage"),
            format!("/bot{PLACEHOLDER}"),
            format!("/bots{PLACEHOLDER}/"),
            format!("/bot/{PLACEHOLDER}/"),
        ] {
            assert_eq!(put_in_path(&elsewhere, &bound), None, "{elsewhere}");
            let uri: hyper::Uri = elsewhere.parse().unwrap();
            assert_eq!(
                misplaced(&uri, &HeaderMap::new(), &bound).as_deref(),
                Some("github"),
                "{elsewhere}"
            );
        }
        // Ending the path, when the pattern does not ask for a `/`.
        let end = placed(&["path /v1/keys/{}"]);
        assert_eq!(
            put_in_path(&format!("/v1/keys/{PLACEHOLDER}"), &end).as_deref(),
            Some("/v1/keys/ghp_Real%2FValue%2B1")
        );
        // A token's `:` stays as a path carries it.
        let mut telegram = placed(&["path /bot{}/"]);
        telegram[0].value = "123456:AAH-x_y".into();
        assert_eq!(
            put_in_path(&format!("/bot{PLACEHOLDER}/getMe"), &telegram).as_deref(),
            Some("/bot123456:AAH-x_y/getMe")
        );
        // Never by default.
        assert_eq!(
            put_in_path(&format!("/bot{PLACEHOLDER}/getMe"), &github()),
            None
        );
        // Nor past its segment, nor twice.
        for elsewhere in [
            format!("/bot{PLACEHOLDER};v=1/getMe"),
            format!("/bot{PLACEHOLDER}%2FgetMe"),
            format!("/bot{PLACEHOLDER}{PLACEHOLDER}/"),
        ] {
            assert_eq!(put_in_path(&elsewhere, &bound), None, "{elsewhere}");
        }
        let twice = put_in_path(&format!("/bot{PLACEHOLDER}/{PLACEHOLDER}"), &bound).unwrap();
        let uri: hyper::Uri = twice.parse().unwrap();
        assert_eq!(
            misplaced(&uri, &HeaderMap::new(), &bound).as_deref(),
            Some("github")
        );
        // A value of dots alone is never a dot segment.
        let mut dots = placed(&["path /bot{}/"]);
        dots[0].value = "..".into();
        assert_eq!(
            put_in_path(&format!("/bot{PLACEHOLDER}/x"), &dots).as_deref(),
            Some("/bot%2E%2E/x")
        );
    }

    #[test]
    fn a_value_put_in_a_path_is_hidden_as_the_host_shows_the_path_back() {
        let mut bound = placed(&["path /bot{}/"]);
        bound[0].value = "12:ab/cd@ef+gh=".into();
        let sent = put_in_path(&format!("/bot{PLACEHOLDER}/x"), &bound).unwrap();
        assert_eq!(sent, "/bot12:ab%2Fcd@ef%2Bgh%3D/x");
        let mut hider = Hider::new(&bound).unwrap();
        let mut out = hider.hide(format!("Cannot GET {sent}").as_bytes(), false);
        out.extend(hider.hide(&[], true));
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("Cannot GET /bot{PLACEHOLDER}/x")
        );
        let mut response = HeaderMap::new();
        response.insert(
            "location",
            HeaderValue::from_str(&format!("{}/", sent.to_lowercase())).unwrap(),
        );
        hider.hide_headers(&mut response);
        assert!(
            !response["location"]
                .to_str()
                .unwrap()
                .contains("%2fcd@ef%2bgh%3d"),
            "{:?}",
            response["location"]
        );
    }

    #[test]
    fn a_secret_whose_places_do_not_read_goes_nowhere_and_is_still_hidden() {
        let mut bound = github();
        bound[0].places = Places::Unreadable;
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {PLACEHOLDER}")).unwrap(),
        );
        headers.insert("x-api-key", HeaderValue::from_str(PLACEHOLDER).unwrap());
        put_in_headers(&mut headers, &bound).unwrap();
        assert_eq!(headers["x-api-key"], PLACEHOLDER);
        assert_eq!(
            misplaced(&"/".parse().unwrap(), &headers, &bound).as_deref(),
            Some("github")
        );
        assert_eq!(
            put_in_query(&format!("api_key={PLACEHOLDER}"), &bound),
            None
        );
        assert!(bound[0].where_it_goes().contains("save them again"));
        let mut response = HeaderMap::new();
        response.insert("x-echo", HeaderValue::from_static("ghp_Real/Value+1"));
        Hider::new(&bound).unwrap().hide_headers(&mut response);
        assert_eq!(response["x-echo"], PLACEHOLDER);
    }

    #[test]
    fn basic_credentials_go_in_an_authorization_place() {
        let bound = placed(&["authorization"]);
        let pair = base64::engine::general_purpose::STANDARD.encode(format!("me:{PLACEHOLDER}"));
        let mut headers = HeaderMap::new();
        headers.insert(
            "authorization",
            HeaderValue::from_str(&format!("Basic {pair}")).unwrap(),
        );
        put_in_headers(&mut headers, &bound).unwrap();
        let sent = headers["authorization"].to_str().unwrap();
        let raw = base64::engine::general_purpose::STANDARD
            .decode(sent.strip_prefix("Basic ").unwrap())
            .unwrap();
        assert_eq!(raw, b"me:ghp_Real/Value+1");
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
        Hider::new(&github()).unwrap().hide_headers(&mut response);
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
    fn values_are_hidden_in_a_body_sent_in_parts() {
        let mut hider = Hider::new(&github()).unwrap();
        let mut out = Vec::new();
        for part in [
            b"{\"echo\": \"ghp_Re".as_slice(),
            b"al/Value+1\", \"url\": \"?t=ghp_Real%2F",
            b"Value%2B1\"}\n",
        ] {
            out.extend(hider.hide(part, false));
        }
        out.extend(hider.hide(&[], true));
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("{{\"echo\": \"{PLACEHOLDER}\", \"url\": \"?t={PLACEHOLDER}\"}}\n")
        );

        // Only an end that may begin a value waits for the next part.
        let mut hider = Hider::new(&github()).unwrap();
        assert_eq!(hider.hide(b"data: {}\n\n", false), b"data: {}\n\n");
        assert_eq!(hider.hide(b"tail gh", false), b"tail ");
        assert_eq!(hider.hide(b"ost\n", false), b"ghost\n");
        assert_eq!(hider.hide(b"ends gh", false), b"ends ");
        assert_eq!(hider.hide(&[], true), b"gh");

        // A value too short to look for is not looked for.
        let short = vec![Bound {
            name: "pin".into(),
            placeholder: "lanting-secret-pin-000000000000".into(),
            value: "1234".into(),
            places: Places::Credential,
        }];
        assert!(Hider::new(&short).unwrap().is_empty());
    }

    #[test]
    fn a_value_that_begins_another_leaves_none_of_it() {
        let bound = vec![
            Bound {
                name: "short".into(),
                placeholder: "lanting-secret-short-000000000000".into(),
                value: "sk-live-12345678".into(),
                places: Places::Credential,
            },
            Bound {
                name: "long".into(),
                placeholder: "lanting-secret-long-000000000000".into(),
                value: "sk-live-12345678-extended".into(),
                places: Places::Credential,
            },
        ];
        let hider = Hider::new(&bound).unwrap();
        assert_eq!(
            hider.hide_whole(b"a=sk-live-12345678-extended b=sk-live-12345678;"),
            Some(
                b"a=lanting-secret-long-000000000000 b=lanting-secret-short-000000000000;".to_vec()
            )
        );
        assert_eq!(hider.hide_whole(b"nothing here"), None);
    }

    #[tokio::test]
    async fn values_are_hidden_in_a_body_s_data_and_trailers() {
        use http_body_util::BodyExt as _;
        let mut trailers = HeaderMap::new();
        trailers.insert("x-echo", HeaderValue::from_static("ghp_Real/Value+1"));
        let frames: Vec<Result<hyper::body::Frame<Bytes>, Infallible>> = vec![
            Ok(hyper::body::Frame::data(Bytes::from_static(
                b"one ghp_Real",
            ))),
            Ok(hyper::body::Frame::data(Bytes::from_static(
                b"/Value+1 two gh",
            ))),
            Ok(hyper::body::Frame::trailers(trailers)),
        ];
        let body = http_body_util::StreamBody::new(futures_util::stream::iter(frames));
        let collected = Hidden::new(body, Hider::new(&github()).unwrap())
            .collect()
            .await
            .unwrap();
        let trailers = collected.trailers().cloned().unwrap();
        assert_eq!(trailers["x-echo"], PLACEHOLDER);
        assert_eq!(
            String::from_utf8(collected.to_bytes().to_vec()).unwrap(),
            format!("one {PLACEHOLDER} two gh")
        );
    }

    #[test]
    fn any_split_hides_as_the_whole_does() {
        let bound = vec![
            github()[0].clone(),
            Bound {
                name: "long".into(),
                placeholder: "lanting-secret-long-000000000000".into(),
                value: "ghp_Real/Value+1/more".into(),
                places: Places::Credential,
            },
        ];
        let encoded = base64::engine::general_purpose::STANDARD.encode("me2:ghp_Real/Value+1");
        let text = format!(
            "a ghp_Real/Value+1/more b ghp_Real%2fValue%2b1 c {encoded} d \"ghp_Real\\/Value+1\" e"
        );
        let text = text.as_bytes();
        let hider = Hider::new(&bound).unwrap();
        let whole = hider.hide_whole(text).unwrap();
        for form in forms_of(&bound[0]) {
            assert!(
                !String::from_utf8_lossy(&whole).contains(&form),
                "{form} left in {}",
                String::from_utf8_lossy(&whole)
            );
        }
        for i in 0..=text.len() {
            for j in i..=text.len() {
                let mut hider = Hider::new(&bound).unwrap();
                let mut out = hider.hide(&text[..i], false);
                out.extend(hider.hide(&text[i..j], false));
                out.extend(hider.hide(&text[j..], false));
                out.extend(hider.hide(&[], true));
                assert_eq!(out, whole, "split at {i} and {j}");
            }
        }
    }

    #[test]
    fn a_value_is_found_within_a_longer_base64_text() {
        use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
        let hider = Hider::new(&github()).unwrap();
        for pair in [
            "ghp_Real/Value+1:",
            "me2:ghp_Real/Value+1",
            "me:ghp_Real/Value+1:x",
            "x-access-token:ghp_Real/Value+1",
        ] {
            for encoded in [STANDARD.encode(pair), URL_SAFE_NO_PAD.encode(pair)] {
                let hidden = hider.hide_whole(encoded.as_bytes()).unwrap();
                assert!(
                    String::from_utf8(hidden).unwrap().contains(PLACEHOLDER),
                    "{pair}"
                );
            }
        }
    }

    #[test]
    fn what_cannot_be_looked_through_is_not_asked_for_or_is_refused() {
        let mut request = HeaderMap::new();
        request.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, br"),
        );
        request.insert(header::TE, HeaderValue::from_static("gzip"));
        request.insert(header::RANGE, HeaderValue::from_static("bytes=0-3"));
        request.insert(header::IF_RANGE, HeaderValue::from_static("\"e\""));
        ask_for_plain(&mut request);
        assert_eq!(request[header::ACCEPT_ENCODING], "identity");
        for gone in [header::TE, header::RANGE, header::IF_RANGE] {
            assert!(!request.contains_key(&gone), "{gone}");
        }

        let response = |lines: &[(&'static str, &'static str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in lines {
                headers.append(*name, HeaderValue::from_static(value));
            }
            unplain(&headers)
        };
        assert_eq!(response(&[]), None);
        assert_eq!(response(&[("content-encoding", "Identity")]), None);
        assert_eq!(response(&[("transfer-encoding", "chunked")]), None);
        assert_eq!(
            response(&[("content-encoding", "gzip")]).as_deref(),
            Some("gzip")
        );
        assert_eq!(
            response(&[("content-encoding", "identity, br")]).as_deref(),
            Some("br")
        );
        assert_eq!(
            response(&[
                ("content-encoding", "identity"),
                ("content-encoding", "gzip")
            ])
            .as_deref(),
            Some("gzip")
        );
        assert_eq!(
            response(&[("transfer-encoding", "gzip, chunked")]).as_deref(),
            Some("gzip")
        );
    }

    #[test]
    fn a_ca_cut_short_not_of_its_key_or_ending_is_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let cert_path = dir.path().join(CA_CERT_FILE);
        let key_path = dir.path().join(CA_KEY_FILE);
        let first = Opener::load_or_create(dir.path()).unwrap();

        std::fs::write(&key_path, "-----BEGIN PRIVATE KEY-----\nMIIE").unwrap();
        let second = Opener::load_or_create(dir.path()).unwrap();
        assert_ne!(first.ca_pem(), second.ca_pem());

        // Bytes that are no text.
        std::fs::write(&cert_path, b"\xff\xfe\x00").unwrap();
        let again = Opener::load_or_create(dir.path()).unwrap();
        assert_ne!(second.ca_pem(), again.ca_pem());
        let second = again;

        // The key of another CA.
        let other = tempfile::tempdir().unwrap();
        Opener::load_or_create(other.path()).unwrap();
        std::fs::copy(other.path().join(CA_KEY_FILE), &key_path).unwrap();
        let third = Opener::load_or_create(dir.path()).unwrap();
        assert_ne!(second.ca_pem(), third.ca_pem());
        assert_eq!(
            Opener::load_or_create(dir.path()).unwrap().ca_pem(),
            third.ca_pem()
        );

        // One ending within a year.
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = ca_params();
        valid_for(&mut params, 30);
        let ending = params.self_signed(&key).unwrap().pem();
        std::fs::write(&cert_path, &ending).unwrap();
        std::fs::write(&key_path, key.serialize_pem()).unwrap();
        let fourth = Opener::load_or_create(dir.path()).unwrap();
        assert_ne!(fourth.ca_pem(), ending);

        // Its certificate gone, its key left.
        std::fs::remove_file(&cert_path).unwrap();
        let fifth = Opener::load_or_create(dir.path()).unwrap();
        assert_ne!(fifth.ca_pem(), fourth.ca_pem());
        assert_eq!(std::fs::read_to_string(&cert_path).unwrap(), fifth.ca_pem());

        let left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".next"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_value_that_cannot_be_a_header_is_refused() {
        let bound = vec![Bound {
            name: "pem".into(),
            placeholder: "lanting-secret-pem-000000000000".into(),
            value: "line one\nline two".into(),
            places: Places::Credential,
        }];
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-api-key",
            HeaderValue::from_static("lanting-secret-pem-000000000000"),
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

    type BoxedBody = http_body_util::combinators::UnsyncBoxBody<Bytes, Infallible>;

    /// The host the tunnels below open, and the value of the secret bound
    /// to it.
    const HOST: &str = "api.example.com";
    const VALUE: &str = "ghp_0123456789abcdef";

    /// A request as the host got it.
    #[derive(Debug)]
    struct Got {
        target: String,
        headers: HeaderMap,
        body: String,
    }

    /// The host: a local server with a certificate for [`HOST`] by a CA of
    /// its own, noting each connection it takes and each request it gets.
    struct Host {
        at: std::net::SocketAddr,
        roots: rustls::RootCertStore,
        got: Arc<std::sync::Mutex<Vec<Got>>>,
        connections: Arc<std::sync::atomic::AtomicUsize>,
    }

    /// `parts` as a body sent in chunks, a while apart.
    fn chunked(parts: Vec<String>) -> BoxedBody {
        use futures_util::StreamExt as _;
        let frames = futures_util::stream::iter(parts).then(|part| async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok::<_, Infallible>(hyper::body::Frame::data(Bytes::from(part)))
        });
        http_body_util::BodyExt::boxed_unsync(http_body_util::StreamBody::new(frames))
    }

    /// What the host answers: the `Authorization` it got in `X-Echo`, and
    /// in its body the credentials of it, cut in two chunks, then the body
    /// it got.
    async fn answer(
        request: Request<Incoming>,
        got: Arc<std::sync::Mutex<Vec<Got>>>,
    ) -> Result<Response<BoxedBody>, Infallible> {
        use http_body_util::BodyExt as _;
        let (parts, body) = request.into_parts();
        let body = String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap();
        let authorization = parts
            .headers
            .get(header::AUTHORIZATION)
            .map(|v| v.to_str().unwrap().to_string())
            .unwrap_or_default();
        let credentials = authorization
            .split_once(' ')
            .map_or(authorization.as_str(), |(_, credentials)| credentials)
            .to_string();
        got.lock().unwrap().push(Got {
            target: parts.uri.to_string(),
            headers: parts.headers,
            body: body.clone(),
        });
        let cut = credentials.len() / 2;
        let mut response = Response::new(chunked(vec![
            format!("auth={}", &credentials[..cut]),
            credentials[cut..].to_string(),
            format!(";body={body}"),
        ]));
        response
            .headers_mut()
            .insert("x-echo", HeaderValue::from_str(&authorization).unwrap());
        Ok(response)
    }

    async fn host() -> Host {
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca = rcgen::CertificateParams::default();
        ca.distinguished_name
            .push(rcgen::DnType::CommonName, "A host's CA");
        ca.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(ca.self_signed(&ca_key).unwrap().der().clone())
            .unwrap();
        let issuer = rcgen::Issuer::new(ca, ca_key);
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec![HOST.to_string()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
        .unwrap();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let got = Arc::new(std::sync::Mutex::new(Vec::new()));
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (noted, counted) = (Arc::clone(&got), Arc::clone(&connections));
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (acceptor, got) = (acceptor.clone(), Arc::clone(&noted));
                tokio::spawn(async move {
                    let tls = acceptor.accept(tcp).await.unwrap();
                    let service = hyper::service::service_fn(move |request| {
                        answer(request, Arc::clone(&got))
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), service)
                        .await;
                });
            }
        });
        Host {
            at,
            roots,
            got,
            connections,
        }
    }

    /// An opener whose tunnels reach `host`, trusting its CA.
    fn opener_to(host: &Host, dir: &Path) -> Arc<Opener> {
        let mut opener = Opener::load_or_create(dir).unwrap();
        let mut client = rustls::ClientConfig::builder_with_provider(Arc::clone(&opener.provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(host.roots.clone())
            .with_no_client_auth();
        client.alpn_protocols = vec![b"http/1.1".to_vec()];
        opener.upstream = tokio_rustls::TlsConnector::from(Arc::new(client));
        opener.upstream_at = Some(host.at);
        Arc::new(opener)
    }

    /// A protected agent with a secret of value [`VALUE`] bound to
    /// [`HOST`], its runtime started: the store, the agent, and the
    /// placeholder it holds.
    async fn protected_agent() -> (crate::secrets::SecretStore, lanting_core::AgentId, String) {
        placed_agent(&[]).await
    }

    /// As [`protected_agent`], the secret going in `places` as its owner
    /// named them.
    async fn placed_agent(
        places: &[&str],
    ) -> (crate::secrets::SecretStore, lanting_core::AgentId, String) {
        use lanting_db::repo::{agent_secrets, agents, users};
        let db = lanting_db::connect_in_memory().await.unwrap();
        let owner = users::create(&db, users::NewUser { display_name: "o" })
            .await
            .unwrap();
        let agent = agents::create(
            &db,
            agents::NewAgent {
                owner_id: owner.id,
                team_id: None,
                name: "a",
                config: serde_json::json!({"protect_secrets": true}),
            },
        )
        .await
        .unwrap();
        let store = crate::secrets::SecretStore::new(
            db.clone(),
            Some(crate::keyring::KeyRing::from_passphrase("test-key")),
        )
        .with_egress_ca(Some("CA PEM".into()));
        store.set(agent.id, "github", VALUE).await.unwrap();
        assert!(
            agent_secrets::set_hosts(&db, agent.id, "github", &[HOST.into()])
                .await
                .unwrap()
        );
        let places: Vec<String> = places.iter().map(|p| (*p).to_string()).collect();
        assert!(
            agent_secrets::set_places(&db, agent.id, "github", &places)
                .await
                .unwrap()
        );
        let held = store
            .for_runtime(&agent, &lanting_core::Policy::default())
            .await;
        let placeholder = held.values["github"].clone();
        assert_ne!(placeholder, VALUE);
        (store, agent.id, placeholder)
    }

    /// A tunnel to [`HOST`] the agent opens through `opener`, as its tools
    /// do once the proxy answers its `CONNECT`: TLS trusting the opener's
    /// CA, then HTTP/1.1.
    async fn tunnel(
        opener: &Arc<Opener>,
        store: &crate::secrets::SecretStore,
        agent: lanting_core::AgentId,
    ) -> SendRequest<BoxedBody> {
        use rustls::pki_types::pem::PemObject as _;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (proxied, _) = listener.accept().await.unwrap();
        tokio::spawn(Arc::clone(opener).open(proxied, HOST.into(), agent, store.clone()));
        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(CertificateDer::from_pem_slice(opener.ca_pem().as_bytes()).unwrap())
            .unwrap();
        let mut client = rustls::ClientConfig::builder_with_provider(Arc::clone(&opener.provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        client.alpn_protocols = vec![b"http/1.1".to_vec()];
        let tls = tokio_rustls::TlsConnector::from(Arc::new(client))
            .connect(ServerName::try_from(HOST).unwrap(), tcp)
            .await
            .expect("the agent trusts the opener's certificate for the host");
        let (sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .unwrap();
        tokio::spawn(connection);
        sender
    }

    fn request(
        method: hyper::Method,
        target: &str,
        headers: &[(&'static str, String)],
        body: BoxedBody,
    ) -> Request<BoxedBody> {
        let mut request = Request::builder()
            .method(method)
            .uri(target)
            .body(body)
            .unwrap();
        for (name, value) in headers {
            request
                .headers_mut()
                .append(*name, HeaderValue::from_str(value).unwrap());
        }
        request
    }

    fn get(target: &str, headers: &[(&'static str, String)]) -> Request<BoxedBody> {
        use http_body_util::BodyExt as _;
        request(
            hyper::Method::GET,
            target,
            headers,
            Full::new(Bytes::new()).boxed_unsync(),
        )
    }

    /// Send `request` on `sender`: the status, headers and body answered.
    async fn send(
        sender: &mut SendRequest<BoxedBody>,
        request: Request<BoxedBody>,
    ) -> (StatusCode, HeaderMap, String) {
        use http_body_util::BodyExt as _;
        sender.ready().await.unwrap();
        let response = sender.send_request(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn a_tunnel_keeps_its_connection_and_puts_the_value_in_each_request() {
        let host = host().await;
        let dir = tempfile::tempdir().unwrap();
        let opener = opener_to(&host, dir.path());
        let (store, agent, placeholder) = protected_agent().await;
        let mut sender = tunnel(&opener, &store, agent).await;

        let (status, headers, body) = send(
            &mut sender,
            get(
                "/user",
                &[
                    ("host", HOST.into()),
                    ("authorization", format!("Bearer {placeholder}")),
                    ("accept-encoding", "gzip".into()),
                ],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // The value the host sends back, in a header or cut across chunks,
        // goes back to its placeholder.
        assert_eq!(headers["x-echo"], format!("Bearer {placeholder}").as_str());
        assert_eq!(body, format!("auth={placeholder};body="));

        let (status, headers, body) = send(
            &mut sender,
            get(
                &format!("/search?api_key={placeholder}&q=1"),
                &[
                    ("host", format!("{HOST}:443")),
                    ("authorization", format!("token {placeholder}")),
                    ("x-api-key", placeholder.clone()),
                ],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(headers["x-echo"], format!("token {placeholder}").as_str());
        assert_eq!(body, format!("auth={placeholder};body="));

        let got = host.got.lock().unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].target, "/user");
        assert_eq!(
            got[0].headers["authorization"],
            format!("Bearer {VALUE}").as_str()
        );
        assert_eq!(got[0].headers["host"], HOST);
        assert_eq!(got[0].headers["accept-encoding"], "identity");
        assert_eq!(got[1].target, format!("/search?api_key={VALUE}&q=1"));
        assert_eq!(
            got[1].headers["authorization"],
            format!("token {VALUE}").as_str()
        );
        assert_eq!(got[1].headers["x-api-key"], VALUE);
        assert_eq!(got[1].headers["host"], HOST);
        // Both on one connection to the host.
        assert_eq!(
            host.connections.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn a_secret_goes_in_the_path_its_owner_named_and_nowhere_else() {
        let host = host().await;
        let dir = tempfile::tempdir().unwrap();
        let opener = opener_to(&host, dir.path());
        let (store, agent, placeholder) = placed_agent(&["path /bot{}/"]).await;
        let mut sender = tunnel(&opener, &store, agent).await;

        let (status, _, body) = send(
            &mut sender,
            get(
                &format!("/bot{placeholder}/getMe?offset=1"),
                &[("host", HOST.into())],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // Where a credential goes by default, it no longer does.
        let (status, _, body) = send(
            &mut sender,
            get(
                "/getMe",
                &[
                    ("host", HOST.into()),
                    ("authorization", format!("Bearer {placeholder}")),
                ],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("goes only in path /bot{}/"), "{body}");
        // Nor further down the path, where a file could be named after it.
        let (status, _, _) = send(
            &mut sender,
            get(
                &format!("/files/bot{placeholder}/"),
                &[("host", HOST.into())],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let got = host.got.lock().unwrap();
        assert_eq!(got.len(), 1, "refused requests reach no host");
        assert_eq!(got[0].target, format!("/bot{VALUE}/getMe?offset=1"));
    }

    #[tokio::test]
    async fn a_request_naming_another_host_or_two_is_refused() {
        let host = host().await;
        let dir = tempfile::tempdir().unwrap();
        let opener = opener_to(&host, dir.path());
        let (store, agent, placeholder) = protected_agent().await;
        let mut sender = tunnel(&opener, &store, agent).await;
        let authorization = ("authorization", format!("Bearer {placeholder}"));

        for (target, hosts) in [
            ("/user", vec!["evil.example.com"]),
            ("/user", vec![HOST, "evil.example.com"]),
            ("/user", vec![HOST, HOST]),
            ("/user", vec![]),
            ("https://evil.example.com/user", vec![HOST]),
        ] {
            let mut headers: Vec<(&'static str, String)> =
                hosts.iter().map(|h| ("host", (*h).to_string())).collect();
            headers.push(authorization.clone());
            let (status, _, body) = send(&mut sender, get(target, &headers)).await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{target} {hosts:?}: {body}"
            );
            assert!(body.contains(HOST), "{body}");
        }
        assert!(host.got.lock().unwrap().is_empty());
        assert_eq!(
            host.connections.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a refused request is not sent on"
        );

        // The tunnel still serves its own host.
        let (status, _, body) = send(
            &mut sender,
            get("/user", &[("host", HOST.into()), authorization.clone()]),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(host.got.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_upgrade_is_refused_while_a_value_is_looked_for() {
        let host = host().await;
        let dir = tempfile::tempdir().unwrap();
        let opener = opener_to(&host, dir.path());
        let (store, agent, placeholder) = protected_agent().await;
        let mut sender = tunnel(&opener, &store, agent).await;

        let (status, _, body) = send(
            &mut sender,
            get(
                "/socket",
                &[
                    ("host", HOST.into()),
                    ("authorization", format!("Bearer {placeholder}")),
                    ("connection", "upgrade".into()),
                    ("upgrade", "websocket".into()),
                    ("sec-websocket-version", "13".into()),
                    ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==".into()),
                ],
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("upgrade"), "{body}");
        assert!(host.got.lock().unwrap().is_empty());
        assert_eq!(
            host.connections.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }

    #[tokio::test]
    async fn a_chunked_body_goes_as_it_is_and_a_value_cut_across_chunks_is_hidden() {
        let host = host().await;
        let dir = tempfile::tempdir().unwrap();
        let opener = opener_to(&host, dir.path());
        let (store, agent, placeholder) = protected_agent().await;
        let mut sender = tunnel(&opener, &store, agent).await;

        let (status, _, body) = send(
            &mut sender,
            request(
                hyper::Method::POST,
                "/echo",
                &[
                    ("host", HOST.into()),
                    ("authorization", format!("Bearer {placeholder}")),
                ],
                chunked(vec!["text ".into(), placeholder.clone(), " end".into()]),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            body,
            format!("auth={placeholder};body=text {placeholder} end")
        );

        // A body is never touched: what is posted there could be read back.
        let got = host.got.lock().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].headers["transfer-encoding"], "chunked");
        assert_eq!(
            got[0].headers["authorization"],
            format!("Bearer {VALUE}").as_str()
        );
        assert_eq!(got[0].body, format!("text {placeholder} end"));
    }
}
