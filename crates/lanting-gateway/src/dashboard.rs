//! The dashboard (issue #259): `apps/dashboard` exported by `next build`
//! and embedded in the binary, served on `dashboard_listen` with the
//! management API under `/api` and the web chat under `/ws`, on one origin.
//!
//! A gateway built before the export exists serves a page saying so; in
//! development the dashboard runs from source instead (`npm run dev`).
//!
//! Without `trust_header` only a loopback name, or an origin in
//! `allowed_origins`, may be the request's `Host`, here and for the
//! management API on `listen`: a page of another site whose name resolves
//! to 127.0.0.1 (DNS rebinding) is refused rather than served the
//! bootstrap user's API.
//!
//! A proxy may serve the dashboard under a path of its host (issue #502):
//! it strips the path and names it in `X-Forwarded-Prefix`, which
//! [`forwarded_prefix`] takes from a trusted peer only. Every address the
//! answer holds then starts with it; without it, nothing changes.

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Extension, Json};
use rust_embed::Embed;
use tower_http::trace::TraceLayer;

use crate::AppState;

/// The path a proxy serves the dashboard under.
pub static PREFIX: HeaderName = HeaderName::from_static("x-forwarded-prefix");

/// The `basePath` the dashboard is exported with (apps/dashboard/next.config.mjs),
/// which each file served has in place of the request's prefix.
const MARK: &[u8] = b"/__lanting_base_path__";

const MAX_PREFIX: usize = 128;

/// By the hash of a file's content, where in it the mark stands: the same
/// for every prefix, so a caller naming prefixes of its own gains nothing
/// kept.
static MARKS: LazyLock<Mutex<HashMap<[u8; 32], Arc<[usize]>>>> = LazyLock::new(Mutex::default);

#[derive(Embed)]
#[folder = "../../apps/dashboard/out/"]
#[allow_missing = true]
struct Files;

/// Marks requests that reached the dashboard's listener, whose own origin
/// the web chat accepts besides `allowed_origins`.
#[derive(Debug, Clone, Copy)]
pub struct SameOrigin;

const NOT_BUILT: &str = "This gateway was built without the dashboard. Build it first \
                         (`npm ci && npm run build` in apps/dashboard), then the gateway; or run \
                         the dashboard from source with `npm run dev`.";

pub fn router(api: Router<AppState>, state: AppState) -> Router {
    serving::<Files>(api, state)
}

/// The dashboard's listener with the pages of `E`.
fn serving<E: Embed + 'static>(api: Router<AppState>, state: AppState) -> Router {
    Router::new()
        .nest("/api", api.fallback(|| async { StatusCode::NOT_FOUND }))
        .route("/ws/chat/{agent_id}", get(crate::api::webchat_ws::handler))
        .fallback(serve::<E>)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::login::guard,
        ))
        .layer(middleware::from_fn_with_state(state.clone(), named_host))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            forwarded_prefix,
        ))
        .layer(Extension(SameOrigin))
        .with_state(state)
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(request_span as fn(&Request) -> tracing::Span),
        )
}

/// A request as the log names it: its method and path, never its query,
/// which can hold an OAuth code (`/api/mcp/oauth/callback?code=...`).
pub fn request_span(request: &Request) -> tracing::Span {
    tracing::debug_span!(
        "request",
        method = %request.method(),
        path = %request.uri().path(),
        version = ?request.version(),
    )
}

/// Whether `origin` is the page's own: `http://` or `https://` and the
/// request's `Host`.
pub fn same_origin(origin: &str, headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    ["http://", "https://"]
        .iter()
        .any(|scheme| origin.strip_prefix(scheme) == Some(host))
}

/// The path a proxy serves this request's dashboard under, such as
/// `/schen`; empty at the root of its host. Read after [`forwarded_prefix`],
/// which leaves only a trusted and well-formed one.
pub fn base_path(headers: &HeaderMap) -> &str {
    headers
        .get(&PREFIX)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// Whether `prefix` may be a path the dashboard is served under: it is
/// written into pages, scripts, `Location` and `Set-Cookie` as it is. One
/// segment only, as the browser sends a cookie of `Path=/a` to `/a/b` too:
/// no instance is under another's.
fn valid_prefix(prefix: &str) -> bool {
    prefix.len() <= MAX_PREFIX
        && prefix.strip_prefix('/').is_some_and(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._~-".contains(&b))
        })
}

/// Takes `X-Forwarded-Prefix` from the proxies that may name the caller
/// with `trust_header`, else from this host, and drops it from anyone else.
/// A path on this host the answer sends the browser to gets the prefix.
pub async fn forwarded_prefix(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| addr.ip());
    let trusted = peer.is_some_and(|ip| match state.trusted_proxies.as_deref() {
        Some(proxies) => proxies.iter().any(|net| net.contains(ip)),
        None => ip.to_canonical().is_loopback(),
    });
    let headers = request.headers_mut();
    if !trusted {
        headers.remove(&PREFIX);
        return next.run(request).await;
    }
    let mut values = headers.get_all(&PREFIX).iter();
    let prefix = match (values.next(), values.next()) {
        (None, _) => None,
        // A proxy that strips the path may name it with a trailing `/`, or
        // as `/` at the root.
        (Some(value), None) => {
            let value = value.to_str().map(|v| v.strip_suffix('/').unwrap_or(v));
            match value {
                Ok("") => None,
                Ok(prefix) if valid_prefix(prefix) => Some(prefix.to_string()),
                _ => return by_prefix(bad_prefix(), true),
            }
        }
        (Some(_), Some(_)) => return by_prefix(bad_prefix(), true),
    };
    let Some(prefix) = prefix else {
        headers.remove(&PREFIX);
        return by_prefix(next.run(request).await, false);
    };
    // What is read from here on is the prefix without its trailing `/`.
    if let Ok(value) = HeaderValue::from_str(&prefix) {
        headers.insert(&PREFIX, value);
    }
    let mut response = next.run(request).await;
    let location = response.headers().get(header::LOCATION);
    if let Some(to) = location.map(HeaderValue::as_bytes)
        && to.starts_with(b"/")
        && !to.starts_with(b"//")
        && let Ok(to) = HeaderValue::from_bytes(&[prefix.as_bytes(), to].concat())
    {
        response.headers_mut().insert(header::LOCATION, to);
    }
    by_prefix(response, true)
}

fn bad_prefix() -> Response {
    (
        StatusCode::BAD_REQUEST,
        "X-Forwarded-Prefix is one segment of a path, such as /lanting: letters, digits \
         and . _ ~ -",
    )
        .into_response()
}

/// `response` to a trusted peer, which `X-Forwarded-Prefix` could have
/// changed: caches are told so with `Vary`. One a prefix did change is for
/// this browser alone, as a shared cache in front of the proxy may keep it
/// by its address only (Cloudflare ignores `Vary`), and would then give a
/// prefix one caller chose to everyone.
fn by_prefix(mut response: Response, prefixed: bool) -> Response {
    let headers = response.headers_mut();
    headers.append(header::VARY, HeaderValue::from_static("x-forwarded-prefix"));
    if prefixed {
        let cache = headers
            .get(header::CACHE_CONTROL)
            .map_or(HeaderValue::from_static("private"), private);
        headers.insert(header::CACHE_CONTROL, cache);
    }
    response
}

/// `Cache-Control` as `value` has it, for this browser alone: `public`
/// becomes `private`, and `no-store` stays as it is.
fn private(value: &HeaderValue) -> HeaderValue {
    let Ok(text) = value.to_str() else {
        return HeaderValue::from_static("no-store");
    };
    let directives = text.split(',').map(str::trim).filter(|d| !d.is_empty());
    let name = |d: &str| {
        d.split('=')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
    };
    if directives.clone().any(|d| name(d) == "no-store") {
        return value.clone();
    }
    let kept = directives.filter(|d| !matches!(name(d).as_str(), "public" | "private"));
    let cache = std::iter::once("private")
        .chain(kept)
        .collect::<Vec<_>>()
        .join(", ");
    HeaderValue::from_str(&cache).unwrap_or(HeaderValue::from_static("no-store"))
}

pub async fn named_host(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if state.trusted_proxies.is_some() {
        return next.run(request).await;
    }
    let host = host(request.headers());
    let listed = state
        .allowed_origins
        .load()
        .iter()
        .any(|origin| same_origin(origin, request.headers()));
    if loopback_host(host) || listed {
        return next.run(request).await;
    }
    tracing::warn!(host, "refusing a request for another host name");
    (
        StatusCode::MISDIRECTED_REQUEST,
        Json(serde_json::json!({
            "error": "address the gateway as localhost or 127.0.0.1 (an SSH tunnel), \
                      or add this origin to allowed_origins"
        })),
    )
        .into_response()
}

fn host(headers: &HeaderMap) -> &str {
    headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// Whether the page is opened under this host's own name. A proxy that does
/// not pass the `Host` on gives that too; then the browser's `Origin` or
/// `Referer` tells, when it sends one.
pub fn named_locally(headers: &HeaderMap) -> bool {
    let from = [header::ORIGIN, header::REFERER]
        .into_iter()
        .filter_map(|name| headers.get(name)?.to_str().ok())
        .all(local_origin);
    from && loopback_host(host(headers))
}

/// Whether `url` is on this host, as its name says.
pub fn local_origin(url: &str) -> bool {
    url.split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .is_none_or(loopback_host)
}

fn loopback_host(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split_once(']').map_or(rest, |(name, _)| name),
        None => host.rsplit_once(':').map_or(host, |(name, _)| name),
    };
    name.eq_ignore_ascii_case("localhost")
        || name
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

async fn serve<E: Embed>(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let prefix = base_path(&headers);
    let path = uri.path().trim_start_matches('/');
    if path
        .split('/')
        .any(|part| part == ".." || part.contains('\\'))
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let names = if path.is_empty() {
        vec!["index.html".to_string()]
    } else {
        vec![
            path.to_string(),
            format!("{path}.html"),
            format!("{path}/index.html"),
        ]
    };
    for name in names {
        if let Some(file) = E::get(&name) {
            return file_response(&name, file, prefix, StatusCode::OK);
        }
    }
    if let Some(to) = moved(uri.path(), uri.query()) {
        return Redirect::permanent(&to).into_response();
    }
    match E::get("404.html") {
        Some(file) => file_response("404.html", file, prefix, StatusCode::NOT_FOUND),
        None if E::iter().next().is_none() => (StatusCode::NOT_FOUND, NOT_BUILT).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Where [`MARK`] stands in `data`, each after the one before.
fn marks(data: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = data
        .get(from..)
        .and_then(|rest| rest.windows(MARK.len()).position(|window| window == MARK))
    {
        found.push(from + at);
        from += at + MARK.len();
    }
    found
}

/// `data` with the mark at each of `at` replaced by `prefix`.
fn replaced(data: &[u8], at: &[usize], prefix: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + at.len() * prefix.len());
    let mut from = 0;
    for &at in at {
        out.extend_from_slice(&data[from..at]);
        out.extend_from_slice(prefix.as_bytes());
        from = at + MARK.len();
    }
    out.extend_from_slice(&data[from..]);
    out
}

/// The file as served under `prefix`.
fn content(file: rust_embed::EmbeddedFile, prefix: &str) -> Bytes {
    let at = MARKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(file.metadata.sha256_hash())
        .or_insert_with(|| marks(&file.data).into())
        .clone();
    match file.data {
        data if !at.is_empty() => Bytes::from(replaced(&data, &at, prefix)),
        Cow::Borrowed(data) => Bytes::from_static(data),
        Cow::Owned(data) => Bytes::from(data),
    }
}

fn file_response(
    name: &str,
    file: rust_embed::EmbeddedFile,
    prefix: &str,
    status: StatusCode,
) -> Response {
    // Names under _next/static carry a hash of their content.
    let cache = if name.starts_with("_next/static/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let kind = HeaderValue::from_str(file.metadata.mimetype());
    let mut response = Response::new(Body::from(content(file, prefix)));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    if let Ok(kind) = kind {
        headers.insert(header::CONTENT_TYPE, kind);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    response
}

/// Where a page of the dashboard before issue #259 is now:
/// `/agents/<id>[/<tab>]` and `/teams/<id>[/<tab>]` became
/// `/agent[/<tab>]?id=<id>` and `/team[/<tab>]?id=<id>`.
fn moved(path: &str, query: Option<&str>) -> Option<String> {
    let (base, rest) = if let Some(rest) = path.strip_prefix("/agents/") {
        ("/agent", rest)
    } else {
        ("/team", path.strip_prefix("/teams/")?)
    };
    let (id, tab) = rest.split_once('/').unwrap_or((rest, ""));
    let word = |s: &str| s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if id.is_empty() || id == "new" || !word(id) || !word(tab) {
        return None;
    }
    let mut to = String::from(base);
    if !tab.is_empty() {
        to.push('/');
        to.push_str(tab);
    }
    to.push_str("?id=");
    to.push_str(id);
    if let Some(query) = query.filter(|q| !q.is_empty()) {
        to.push('&');
        to.push_str(query);
    }
    Some(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_pages_move_to_their_address() {
        let id = "01a1d3a5-0000-4000-8000-000000000000";
        assert_eq!(
            moved(&format!("/agents/{id}"), None).as_deref(),
            Some(format!("/agent?id={id}").as_str())
        );
        assert_eq!(
            moved(&format!("/agents/{id}/workspace"), Some("path=a%2Fb")).as_deref(),
            Some(format!("/agent/workspace?id={id}&path=a%2Fb").as_str())
        );
        assert_eq!(
            moved(&format!("/teams/{id}/audit"), None).as_deref(),
            Some(format!("/team/audit?id={id}").as_str())
        );
        assert_eq!(moved("/agents/new", Some("team=x")), None);
        assert_eq!(moved("/agents/", None), None);
        assert_eq!(moved("/teams/__next._full.txt", None), None);
        assert_eq!(moved(&format!("/agents/{id}/a/b"), None), None);
        assert_eq!(moved("/models", None), None);
    }

    #[test]
    fn a_prefix_is_a_plain_path() {
        for prefix in [
            "/schen",
            "/01a1d3a5-0000-4000-8000-000000000000",
            "/a.b_c~d",
            "/..a",
        ] {
            assert!(valid_prefix(prefix), "{prefix}");
        }
        let long = format!("/{}", "a".repeat(MAX_PREFIX));
        for prefix in [
            "", "/", "schen", "/schen/", "//schen", "/a/b", "/a//b", "/.", "/..", "/./a", "/a/..",
            "/a b", "/a;b", "/a\"b", "/a<b", "/a%2Fb", "/a?b", "/a#b", "/a\\b", "/é", &long,
        ] {
            assert!(!valid_prefix(prefix), "{prefix}");
        }
    }

    #[test]
    fn the_mark_is_replaced_wherever_it_is() {
        let file = b"<script src=\"/__lanting_base_path__/_next/a.js\"></script>\"/__lanting_base_path__\"";
        let at = marks(file);
        assert_eq!(at, [13, 58]);
        assert_eq!(
            replaced(file, &at, "/schen"),
            b"<script src=\"/schen/_next/a.js\"></script>\"/schen\""
        );
        assert_eq!(
            replaced(file, &at, ""),
            b"<script src=\"/_next/a.js\"></script>\"\""
        );
        assert_eq!(
            marks(b"/__lanting_base_path__/__lanting_base_path__").len(),
            2
        );
        assert!(marks(b"/_next/a.js").is_empty());
        assert!(marks(b"").is_empty());
    }

    /// A dashboard of one page and one script, each with the mark.
    #[derive(Embed)]
    #[folder = "assets/dashboard/"]
    struct Pages;

    #[tokio::test]
    async fn pages_are_served_with_the_prefix_in_place_of_the_mark() {
        use tower::ServiceExt as _;

        let (state, _) = crate::auth::tests::state_with(false).await;
        let app = serving::<Pages>(Router::new(), state);
        let call = |path: &'static str, peer: [u8; 4], prefix: Option<&'static str>| {
            let app = app.clone();
            async move {
                let mut request = Request::builder()
                    .uri(path)
                    .header(header::HOST, "127.0.0.1:3000");
                if let Some(prefix) = prefix {
                    request = request.header(&PREFIX, prefix);
                }
                let mut request = request.body(Body::empty()).expect("request");
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from((peer, 4000))));
                let response = app.oneshot(request).await.expect("response");
                let status = response.status();
                let cache = response.headers().get(header::CACHE_CONTROL).cloned();
                let body = axum::body::to_bytes(response.into_body(), 1 << 16)
                    .await
                    .expect("body");
                // The files end in a line break, \r\n in some checkouts.
                let body = String::from_utf8_lossy(&body).trim_end().to_string();
                (status, cache, body)
            }
        };
        let (local, other) = ([127, 0, 0, 1], [10, 1, 2, 3]);
        let page = "<!DOCTYPE html><html data-base=\"/schen\">\
                    <script src=\"/schen/_next/static/a.js\"></script></html>";
        let (status, cache, body) = call("/", local, Some("/schen")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, page);
        assert_eq!(
            cache.as_ref().map(HeaderValue::as_bytes),
            Some(&b"private, no-cache"[..])
        );
        let (_, cache, body) = call("/_next/static/a.js", local, Some("/schen")).await;
        assert_eq!(body, "self.base=\"/schen\";");
        assert_eq!(
            cache.as_ref().map(HeaderValue::as_bytes),
            Some(&b"private, max-age=31536000, immutable"[..])
        );
        // The places of the mark kept for the file serve another prefix too.
        let (_, _, body) = call("/", local, Some("/other")).await;
        assert_eq!(body, page.replace("/schen", "/other"));
        // A trailing `/` from the proxy names the same path.
        let (_, _, body) = call("/", local, Some("/schen/")).await;
        assert_eq!(body, page);
        let root = "<!DOCTYPE html><html data-base=\"\">\
                    <script src=\"/_next/static/a.js\"></script></html>";
        for (peer, prefix) in [
            (local, None),
            (local, Some("")),
            (local, Some("/")),
            (other, Some("/schen")),
        ] {
            let (status, cache, body) = call("/", peer, prefix).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body, root, "{peer:?} {prefix:?}");
            assert_eq!(
                cache.as_ref().map(HeaderValue::as_bytes),
                Some(&b"no-cache"[..])
            );
        }
        let (_, cache, body) = call("/_next/static/a.js", local, None).await;
        assert_eq!(body, "self.base=\"\";");
        assert_eq!(
            cache.as_ref().map(HeaderValue::as_bytes),
            Some(&b"public, max-age=31536000, immutable"[..])
        );
    }

    #[test]
    fn only_loopback_names_are_local() {
        for host in [
            "localhost",
            "localhost:3000",
            "127.0.0.1:3000",
            "127.1.2.3",
            "[::1]:3000",
            "[::1]",
        ] {
            assert!(loopback_host(host), "{host}");
        }
        for host in [
            "",
            "example.com",
            "127.0.0.1.evil.com:3000",
            "10.0.0.1:3000",
            "[::2]:3000",
        ] {
            assert!(!loopback_host(host), "{host}");
        }
    }

    #[tokio::test]
    async fn the_prefix_is_taken_from_the_trusted_peers_alone() {
        use tower::ServiceExt as _;

        let api = Router::new()
            .route(
                "/base",
                get(|headers: HeaderMap| async move { base_path(&headers).to_string() }),
            )
            .route("/away", get(|| async { Redirect::to("/agent?id=1") }));
        let call = |app: Router, path: &'static str, peer: [u8; 4]| async move {
            let mut request = Request::builder()
                .uri(path)
                .header(header::HOST, "127.0.0.1:3000")
                .header(&PREFIX, "/schen")
                .body(Body::empty())
                .expect("request");
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from((peer, 4000))));
            let response = app.oneshot(request).await.expect("response");
            let location = response.headers().get(header::LOCATION).cloned();
            let body = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .expect("body");
            (String::from_utf8_lossy(&body).to_string(), location)
        };
        let (single, _) = crate::auth::tests::state_with(false).await;
        let (mut multi, _) = crate::auth::tests::state_with(true).await;
        let (local, proxy) = ([127, 0, 0, 1], [10, 1, 2, 3]);
        for (state, trusted, other) in [(single, local, proxy), (multi.clone(), local, proxy)] {
            let app = router(api.clone(), state);
            assert_eq!(call(app.clone(), "/api/base", trusted).await.0, "/schen");
            assert_eq!(call(app.clone(), "/api/base", other).await.0, "");
            let (_, to) = call(app.clone(), "/api/away", trusted).await;
            assert_eq!(
                to.as_ref().map(HeaderValue::as_bytes),
                Some(&b"/schen/agent?id=1"[..])
            );
            let (_, to) = call(app, "/api/away", other).await;
            assert_eq!(
                to.as_ref().map(HeaderValue::as_bytes),
                Some(&b"/agent?id=1"[..])
            );
        }
        multi.trusted_proxies = Some(std::sync::Arc::new(
            crate::auth::trusted_proxies(&["10.0.0.0/8".to_string()]).expect("cidr"),
        ));
        let app = router(api, multi);
        assert_eq!(call(app.clone(), "/api/base", proxy).await.0, "/schen");
        assert_eq!(
            call(app, "/api/base", local).await.0,
            "",
            "not a listed proxy"
        );
    }

    #[test]
    fn a_private_answer_keeps_what_is_stricter() {
        for (from, to) in [
            (
                "public, max-age=31536000, immutable",
                "private, max-age=31536000, immutable",
            ),
            ("no-cache", "private, no-cache"),
            ("Public,max-age=60", "private, max-age=60"),
            ("private=\"set-cookie\", max-age=60", "private, max-age=60"),
            ("private", "private"),
            ("no-store", "no-store"),
            ("private, No-Store", "private, No-Store"),
        ] {
            assert_eq!(private(&HeaderValue::from_static(from)), to, "{from}");
        }
    }

    #[tokio::test]
    async fn a_prefixed_answer_is_for_one_browser() {
        use tower::ServiceExt as _;

        let cached = |cache: &'static str| {
            get(move || async move { ([(header::CACHE_CONTROL, cache)], "x") })
        };
        let api = Router::new()
            .route("/immutable", cached("public, max-age=31536000, immutable"))
            .route("/no-cache", cached("no-cache"))
            .route("/no-store", cached("no-store"))
            .route("/none", get(|| async { "x" }))
            .route(
                "/encoded",
                get(|| async { ([(header::VARY, "accept-encoding")], "x") }),
            );
        let (state, _) = crate::auth::tests::state_with(false).await;
        let app = router(api, state);
        let call = |path: &'static str, peer: [u8; 4], prefix: Option<&'static str>| {
            let app = app.clone();
            async move {
                let mut request = Request::builder()
                    .uri(path)
                    .header(header::HOST, "127.0.0.1:3000");
                if let Some(prefix) = prefix {
                    request = request.header(&PREFIX, prefix);
                }
                let mut request = request.body(Body::empty()).expect("request");
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from((peer, 4000))));
                let response = app.oneshot(request).await.expect("response");
                let text = |name: header::HeaderName| {
                    response
                        .headers()
                        .get_all(name)
                        .iter()
                        .map(|v| v.to_str().expect("text").to_string())
                        .collect::<Vec<_>>()
                };
                (
                    response.status(),
                    text(header::CACHE_CONTROL),
                    text(header::VARY),
                )
            }
        };
        let (local, other) = ([127, 0, 0, 1], [10, 1, 2, 3]);
        let vary = vec!["x-forwarded-prefix".to_string()];
        for (path, prefixed, root) in [
            (
                "/api/immutable",
                "private, max-age=31536000, immutable",
                Some("public, max-age=31536000, immutable"),
            ),
            ("/api/no-cache", "private, no-cache", Some("no-cache")),
            ("/api/no-store", "no-store", Some("no-store")),
            ("/api/none", "private", None),
        ] {
            let root = root.map(str::to_string).into_iter().collect::<Vec<_>>();
            let (status, cache, varies) = call(path, local, Some("/schen")).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(cache, [prefixed], "{path}");
            assert_eq!(varies, vary, "{path}");
            for prefix in [None, Some("")] {
                let (_, cache, varies) = call(path, local, prefix).await;
                assert_eq!(cache, root, "{path} {prefix:?}");
                assert_eq!(varies, vary, "{path} {prefix:?}");
            }
            let (_, cache, varies) = call(path, other, Some("/schen")).await;
            assert_eq!(cache, root, "{path}: the header is not the peer's to give");
            assert!(varies.is_empty(), "{path}");
        }
        let (_, _, varies) = call("/api/encoded", local, Some("/schen")).await;
        assert_eq!(varies, ["accept-encoding", "x-forwarded-prefix"]);
        let (status, cache, varies) = call("/api/none", local, Some("/a b")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(cache, ["private"]);
        assert_eq!(varies, vary);
    }

    #[tokio::test]
    async fn other_host_names_are_refused_without_trust_header() {
        use tower::ServiceExt as _;

        let call = |app: Router, host: &'static str| async move {
            let request = Request::builder()
                .uri("/api/healthz")
                .header(header::HOST, host)
                .body(Body::empty())
                .expect("request");
            app.oneshot(request).await.expect("response").status()
        };
        let api = Router::new().route("/healthz", get(|| async { "ok" }));
        let (single, _) = crate::auth::tests::state_with(false).await;
        single.allowed_origins.store(std::sync::Arc::new(vec![
            "https://lanting.example.com".into(),
        ]));
        let app = router(api.clone(), single);
        assert_eq!(call(app.clone(), "127.0.0.1:3000").await, StatusCode::OK);
        assert_eq!(call(app.clone(), "localhost:3000").await, StatusCode::OK);
        assert_eq!(
            call(app.clone(), "lanting.example.com").await,
            StatusCode::OK
        );
        assert_eq!(
            call(app.clone(), "rebound.example.com:3000").await,
            StatusCode::MISDIRECTED_REQUEST
        );
        let (multi, _) = crate::auth::tests::state_with(true).await;
        let app = router(api, multi);
        assert_eq!(call(app, "sso.example.com").await, StatusCode::OK);
    }

    #[test]
    fn same_origin_is_scheme_and_host() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::HOST,
            HeaderValue::from_static("lanting.example.com"),
        );
        assert!(same_origin("https://lanting.example.com", &headers));
        assert!(same_origin("http://lanting.example.com", &headers));
        assert!(!same_origin("https://evil.example.com", &headers));
        assert!(!same_origin("https://lanting.example.com:8443", &headers));
        assert!(!same_origin(
            "https://lanting.example.com",
            &HeaderMap::new()
        ));
    }
}
