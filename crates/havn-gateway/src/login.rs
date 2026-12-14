//! The dashboard's own login (issue #453): passwords, the cookie of a browser
//! that signed in, and what on the dashboard's port is open to one that did
//! not.
//!
//! Off by default, and only without `trust_header`, where a proxy says who
//! is calling. [`guard`] stands before everything the dashboard's port
//! serves: what is not on [`open`]'s short list is closed, so a route added
//! later is closed from the start. `listen`, the host's own port, has none.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher as _;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use argon2::{Algorithm, Argon2, Params, Version};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Redirect, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use havn_db::repo::logins;
use tokio::sync::Semaphore;

use crate::AppState;
use crate::api::ApiError;
use crate::auth::AuthedUser;

const COOKIE: &str = "havn_session";
/// The longest browsers keep a cookie. The session in it ends sooner, when
/// it is not used.
const COOKIE_SECS: u64 = 400 * 24 * 60 * 60;

pub const MIN_PASSWORD: usize = 12;
/// Longer takes no more to hash than it should to send.
const MAX_PASSWORD: usize = 1024;

/// Who a request to the dashboard's port is from, while it asks for a login.
#[derive(Debug, Clone)]
pub enum Caller {
    /// A browser signed in, and its session's id.
    SignedIn(AuthedUser, String),
    Nobody,
}

/// The parameters new passwords are hashed with: 19 MiB, two passes.
const MEMORY_KIB: u32 = 19 * 1024;
const PASSES: u32 = 2;

fn argon2() -> Argon2<'static> {
    let params = Params::new(MEMORY_KIB, PASSES, 1, Some(32)).unwrap_or(Params::DEFAULT);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

fn hash_of(password: &str) -> Result<String, String> {
    let mut salt = [0_u8; 16];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    let mut out = [0_u8; 32];
    argon2()
        .hash_password_into(password.as_bytes(), &salt, &mut out)
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "$argon2id$v=19$m={MEMORY_KIB},t={PASSES},p=1${}${}",
        STANDARD_NO_PAD.encode(salt),
        STANDARD_NO_PAD.encode(out)
    ))
}

/// Whether `password` is the one `hash` was made of, with the parameters it
/// was made with.
fn matches(password: &str, hash: &str) -> bool {
    let parts: Vec<&str> = hash.split('$').collect();
    let ["", "argon2id", "v=19", cost, salt, wanted] = parts.as_slice() else {
        return false;
    };
    let mut costs = cost.split(',').map(|part| {
        part.split_once('=')
            .and_then(|(_, value)| value.parse::<u32>().ok())
    });
    let (Some(Some(memory)), Some(Some(passes)), Some(Some(lanes))) =
        (costs.next(), costs.next(), costs.next())
    else {
        return false;
    };
    let (Ok(salt), Ok(wanted)) = (STANDARD_NO_PAD.decode(salt), STANDARD_NO_PAD.decode(wanted))
    else {
        return false;
    };
    let Ok(params) = Params::new(memory, passes, lanes, Some(wanted.len())) else {
        return false;
    };
    let mut got = vec![0_u8; wanted.len()];
    if Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &salt, &mut got)
        .is_err()
    {
        return false;
    }
    // Every byte, whatever the first that differs.
    got.iter()
        .zip(&wanted)
        .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// Why `password` is none to choose.
pub fn refused(password: &str, name: &str) -> Option<String> {
    let length = password.chars().count();
    if length < MIN_PASSWORD {
        Some(format!("a password has at least {MIN_PASSWORD} characters"))
    } else if password.len() > MAX_PASSWORD {
        Some(format!("a password has at most {MAX_PASSWORD} bytes"))
    } else if password.eq_ignore_ascii_case(name) {
        Some("a password is not the name".into())
    } else {
        None
    }
}

/// Hashes passwords, few at a time, and slows down guessing.
#[derive(Debug, Clone)]
pub struct Passwords {
    /// Each hash takes 19 MiB and some 50 ms.
    hashing: Arc<Semaphore>,
    tries: Arc<Tries>,
}

impl Default for Passwords {
    fn default() -> Self {
        Self {
            hashing: Arc::new(Semaphore::new(2)),
            tries: Arc::default(),
        }
    }
}

/// What is compared when nobody has the name, or no password yet, so that it
/// takes as long.
static NOBODYS: LazyLock<String> = LazyLock::new(|| hash_of("nobody").unwrap_or_default());

impl Passwords {
    async fn work<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let hashing = Arc::clone(&self.hashing);
        let permit = tokio::time::timeout(Duration::from_secs(10), hashing.acquire_owned())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| {
                ApiError::Unavailable("many are signing in; try again in a moment".into())
            })?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))
    }

    /// The hash to keep of `password`, which [`refused`] did not refuse.
    pub async fn hash(&self, password: String) -> Result<String, ApiError> {
        self.work(move || hash_of(&password))
            .await?
            .map_err(ApiError::Internal)
    }

    /// Whether `password` is the one of `hash`, for whoever goes by `name`.
    /// After some wrong ones each takes a wait, for everyone who tries that
    /// name.
    ///
    /// # Errors
    ///
    /// [`ApiError::TooManyRequests`] during the wait: nothing was compared.
    pub async fn check(
        &self,
        name: &str,
        password: String,
        hash: Option<String>,
    ) -> Result<bool, ApiError> {
        if let Some(wait) = self.tries.wait(name, Instant::now()) {
            return Err(ApiError::TooManyRequests(format!(
                "too many wrong passwords; try again in {} s",
                wait.as_secs().max(1)
            )));
        }
        let long = password.len() > MAX_PASSWORD;
        let right = self
            .work(move || {
                let known = hash.is_some();
                let hash = hash.unwrap_or_else(|| NOBODYS.clone());
                !long && matches(&password, &hash) && known
            })
            .await?;
        self.tries.note(name, right, Instant::now());
        Ok(right)
    }
}

/// Wrong passwords before each takes a wait.
const FREE_TRIES: u32 = 5;
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Wrong ones are forgotten after this.
const FORGET: Duration = Duration::from_secs(15 * 60);
const BUCKETS: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct Wrong {
    count: u32,
    last: Instant,
}

/// The wrong passwords of late. Names are told apart by a hash of their own
/// seed into a fixed number of places: names nobody has take no memory, and
/// behave as those someone has.
#[derive(Debug)]
struct Tries {
    seed: RandomState,
    wrong: Mutex<Vec<Option<Wrong>>>,
}

impl Default for Tries {
    fn default() -> Self {
        Self {
            seed: RandomState::new(),
            wrong: Mutex::new(vec![None; BUCKETS]),
        }
    }
}

impl Tries {
    fn place(&self, name: &str) -> usize {
        usize::try_from(self.seed.hash_one(name.to_ascii_lowercase()) % BUCKETS as u64).unwrap_or(0)
    }

    /// How long until `name` may be tried again, when not now.
    fn wait(&self, name: &str, now: Instant) -> Option<Duration> {
        let wrong = self.wrong.lock().unwrap_or_else(PoisonError::into_inner);
        let Wrong { count, last } = (*wrong.get(self.place(name))?)?;
        let since = now.saturating_duration_since(last);
        if count < FREE_TRIES || since >= FORGET {
            return None;
        }
        let wait = Duration::from_secs(1 << (count - FREE_TRIES).min(5)).min(LONGEST_WAIT);
        wait.checked_sub(since).filter(|left| !left.is_zero())
    }

    fn note(&self, name: &str, right: bool, now: Instant) {
        let mut wrong = self.wrong.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(place) = wrong.get_mut(self.place(name)) else {
            return;
        };
        *place = (!right).then(|| {
            let before = place
                .filter(|w| now.saturating_duration_since(w.last) < FORGET)
                .map_or(0, |w| w.count);
            Wrong {
                count: before.saturating_add(1),
                last: now,
            }
        });
    }
}

/// The session's token in the request's cookie.
fn token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

/// The cookie that keeps `token`, or with `None` forgets it. Only sent over
/// https when the page was reached over it, which its `Origin` tells.
pub fn cookie(token: Option<&str>, headers: &HeaderMap) -> HeaderValue {
    let https = headers
        .get(header::ORIGIN)
        .is_some_and(|o| o.as_bytes().starts_with(b"https://"));
    let secure = if https { "; Secure" } else { "" };
    let (token, age) = token.map_or(("", 0), |token| (token, COOKIE_SECS));
    HeaderValue::from_str(&format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}"
    ))
    .unwrap_or(HeaderValue::from_static(""))
}

/// What anyone may reach: the sign-in page and that of a link, what they
/// load, signing in, and whether the gateway is up. The dashboard's files
/// are in every copy of Havn.
fn open(path: &str) -> bool {
    matches!(
        path,
        "/login"
            | "/login.html"
            | "/login.txt"
            | "/join"
            | "/join.html"
            | "/join.txt"
            | "/api/healthz"
            | "/api/auth/info"
            | "/api/login"
            | "/api/login/link"
            | "/api/login/link/password"
    ) || path.starts_with("/_next/")
        || path.strip_prefix('/').is_some_and(|file| {
            !file.contains('/')
                && [".ico", ".svg", ".png", ".webmanifest"]
                    .iter()
                    .any(|end| file.ends_with(end))
        })
}

/// Whether another site's page sent this: one that shares the registrable
/// domain is sent the cookie along.
fn from_elsewhere(request: &Request, state: &AppState) -> bool {
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return false;
    }
    let headers = request.headers();
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return headers.contains_key(header::ORIGIN);
    };
    !crate::dashboard::same_origin(origin, headers)
        && !state
            .allowed_origins
            .load()
            .iter()
            .any(|allowed| allowed.trim_end_matches('/') == origin)
}

/// Stands before everything on the dashboard's port.
pub async fn guard(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if state.trusted_proxies.is_some() || path.starts_with("/_next/") {
        return next.run(request).await;
    }
    match logins::is_on(&state.db).await {
        Ok(false) => return next.run(request).await,
        Ok(true) => {}
        Err(e) => return ApiError::from(e).into_response(),
    }
    if from_elsewhere(&request, &state) {
        return ApiError::Forbidden("this was sent by another site's page".into()).into_response();
    }
    let caller = match token(request.headers()) {
        None => Caller::Nobody,
        Some(token) => match logins::signed_in(&state.db, token).await {
            Ok(Some((session, user))) => match logins::is_operator(&state.db, user.id).await {
                Ok(operator) => Caller::SignedIn(AuthedUser::of(user, operator), session),
                Err(e) => return ApiError::from(e).into_response(),
            },
            Ok(None) => Caller::Nobody,
            Err(e) => return ApiError::from(e).into_response(),
        },
    };
    if matches!(caller, Caller::Nobody) && !open(path) {
        let page = !path.starts_with("/api") && !path.starts_with("/ws");
        if page && matches!(*request.method(), Method::GET | Method::HEAD) {
            let to = request
                .uri()
                .path_and_query()
                .map_or("/", axum::http::uri::PathAndQuery::as_str);
            let mut response = Redirect::to(&format!(
                "/login?next={}",
                url::form_urlencoded::byte_serialize(to.as_bytes()).collect::<String>()
            ))
            .into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return response;
        }
        return (
            StatusCode::UNAUTHORIZED,
            // The page then goes to sign in, as it does not for a proxy's 401.
            [("x-havn-login", "1")],
            axum::Json(serde_json::json!({ "error": "sign in first" })),
        )
            .into_response();
    }
    request.extensions_mut().insert(caller);
    next.run(request).await
}

/// Until what let a chat's connection in does not any more: its `session`
/// was signed out, or the login was turned on or off since.
pub async fn until_signed_out(db: sqlx::SqlitePool, session: Option<String>) {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let still = match (logins::is_on(&db).await, &session) {
            (Ok(on), None) => !on,
            (Ok(true), Some(session)) => logins::is_signed_in(&db, session).await.unwrap_or(true),
            (Ok(false), Some(_)) => false,
            (Err(_), _) => true,
        };
        if !still {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_password_is_known_by_its_hash_alone() {
        let hash = hash_of("correct horse battery").unwrap();
        assert!(
            hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{hash}"
        );
        assert!(matches("correct horse battery", &hash));
        assert!(!matches("correct horse batterx", &hash));
        assert_ne!(hash, hash_of("correct horse battery").unwrap(), "salted");
        for broken in [
            "",
            "$argon2id$v=19$m=1$a$b",
            "$argon2i$v=19$m=8,t=1,p=1$YWJjZGVmZ2g$YQ",
        ] {
            assert!(!matches("correct horse battery", broken), "{broken}");
        }
    }

    #[test]
    fn short_ones_and_the_name_are_no_passwords() {
        assert!(refused("elevenchars", "ada").is_some());
        assert!(refused("Ada@Example.com", "ada@example.com").is_some());
        assert!(refused(&"x".repeat(MAX_PASSWORD + 1), "ada").is_some());
        assert_eq!(refused("twelve chars", "ada"), None);
        assert_eq!(refused("一二三四五六七八九十甲乙", "ada"), None);
    }

    #[test]
    fn guessing_gets_slower_up_to_a_bound_and_is_forgotten() {
        let tries = Tries::default();
        let start = Instant::now();
        for _ in 0..FREE_TRIES {
            assert_eq!(tries.wait("ada", start), None);
            tries.note("ada", false, start);
        }
        assert_eq!(tries.wait("Ada", start), Some(Duration::from_secs(1)));
        for _ in 0..20 {
            tries.note("ada", false, start);
        }
        assert_eq!(tries.wait("ada", start), Some(LONGEST_WAIT));
        assert_eq!(
            tries.wait("ada", start + LONGEST_WAIT),
            None,
            "not for good"
        );
        assert_eq!(tries.wait("ada", start + FORGET), None);
        tries.note("ada", true, start);
        assert_eq!(tries.wait("ada", start), None);
    }

    #[test]
    fn the_cookie_is_the_dashboard_s_alone() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("a=b; havn_sessions=x; havn_session=t0k; c=d"),
        );
        assert_eq!(token(&headers), Some("t0k"));
        let plain = cookie(Some("t0k"), &headers);
        let plain = plain.to_str().unwrap();
        assert!(plain.contains("HttpOnly; SameSite=Lax") && !plain.contains("Secure"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://havn.example.com"),
        );
        assert!(
            cookie(Some("t0k"), &headers)
                .to_str()
                .unwrap()
                .ends_with("; Secure")
        );
        assert!(
            cookie(None, &headers)
                .to_str()
                .unwrap()
                .starts_with("havn_session=; ")
        );
    }

    #[test]
    fn little_is_open() {
        for path in [
            "/login",
            "/join",
            "/_next/static/x.js",
            "/icon.svg",
            "/api/login",
            "/api/healthz",
        ] {
            assert!(open(path), "{path}");
        }
        for path in [
            "/",
            "/agent",
            "/login/../agent",
            "/agent/icon.svg",
            "/api/me",
            "/api/login/out",
            "/api/agents/x.png",
            "/ws/chat/x",
            "/loginx",
        ] {
            assert!(!open(path), "{path}");
        }
    }
}
