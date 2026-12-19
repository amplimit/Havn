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
use lanting_db::repo::logins;
use tokio::sync::Semaphore;

use crate::AppState;
use crate::api::ApiError;
use crate::auth::AuthedUser;

const COOKIE: &str = "lanting_session";
/// Over https a cookie's name starts so: only this very host can set it, and
/// another under the same domain cannot have someone act in its session.
const HOST: &str = "__Host-";
/// Under a path a proxy serves the dashboard at (issue #502), where
/// `__Host-` cannot be, as it wants `Path=/`: there the cookie is sent to
/// this path alone, not to the other instances on the host. Unlike
/// `__Host-`, a page anywhere on the domain can set one of the same name,
/// so two of them are taken for none (see `named`).
const SECURE: &str = "__Secure-";
/// What a browser someone signed in on is known by.
const BROWSER_COOKIE: &str = "lanting_browser";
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

/// Who sends a password: what wrong ones are counted by.
#[derive(Debug, Clone)]
pub enum Sender {
    /// Whoever says they are called this.
    Named(String),
    /// A browser on which the account was signed in before, by its token, or
    /// is now, by its session: what others try does not keep it waiting.
    Known(String),
}

impl Sender {
    fn key(&self) -> String {
        match self {
            Self::Named(name) => name.to_ascii_lowercase(),
            Self::Known(token) => token.clone(),
        }
    }
}

/// Where senders of one kind are counted and compared, out of the way of the
/// other kind's.
#[derive(Debug)]
struct Room {
    /// Each hash takes 19 MiB and some 50 ms.
    hashing: Arc<Semaphore>,
    /// Those that hash and those that wait to.
    queue: Arc<Semaphore>,
    tries: Tries,
}

impl Default for Room {
    fn default() -> Self {
        Self {
            hashing: Arc::new(Semaphore::new(2)),
            queue: Arc::new(Semaphore::new(32)),
            tries: Tries::default(),
        }
    }
}

/// Hashes passwords, few at a time, and slows down guessing.
#[derive(Debug, Clone, Default)]
pub struct Passwords {
    strangers: Arc<Room>,
    known: Arc<Room>,
}

/// What is compared when nobody has the name, or no password yet, so that it
/// takes as long.
static NOBODYS: LazyLock<String> = LazyLock::new(|| hash_of("nobody").unwrap_or_default());

impl Passwords {
    async fn work<T: Send + 'static>(
        room: &Room,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let full = || ApiError::Unavailable("many are signing in; try again in a moment".into());
        let queued = Arc::clone(&room.queue)
            .try_acquire_owned()
            .map_err(|_| full())?;
        let hashing = Arc::clone(&room.hashing);
        let permit = tokio::time::timeout(Duration::from_secs(10), hashing.acquire_owned())
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(full)?;
        tokio::task::spawn_blocking(move || {
            let _held = (permit, queued);
            work()
        })
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))
    }

    /// The hash to keep of `password`, which [`refused`] did not refuse.
    pub async fn hash(&self, password: String) -> Result<String, ApiError> {
        // By whoever holds a link, or is signed in.
        Self::work(&self.known, move || hash_of(&password))
            .await?
            .map_err(ApiError::Internal)
    }

    /// Whether `password` is the one of `hash`. After some wrong ones of a
    /// `sender` each takes a wait.
    ///
    /// # Errors
    ///
    /// [`ApiError::TooManyRequests`] during the wait: nothing was compared.
    pub async fn check(
        &self,
        sender: &Sender,
        password: String,
        hash: Option<String>,
    ) -> Result<bool, ApiError> {
        if password.len() > MAX_PASSWORD {
            return Err(ApiError::BadRequest(format!(
                "a password has at most {MAX_PASSWORD} bytes"
            )));
        }
        let key = sender.key();
        let room = match sender {
            Sender::Named(_) => &self.strangers,
            Sender::Known(_) => &self.known,
        };
        // Counted as wrong before it is compared: many sent at once would all
        // find that none was yet.
        room.tries.begin(&key, Instant::now()).map_err(|wait| {
            ApiError::TooManyRequests(format!(
                "too many wrong passwords; try again in {} s",
                wait.as_secs().max(1)
            ))
        })?;
        let compared = Self::work(room, move || {
            let known = hash.is_some();
            let hash = hash.unwrap_or_else(|| NOBODYS.clone());
            matches(&password, &hash) && known
        })
        .await;
        match &compared {
            Ok(false) => {}
            Ok(true) => room.tries.clear(&key),
            Err(_) => room.tries.take_back(&key),
        }
        compared
    }
}

/// Wrong passwords before each takes a wait.
const FREE_TRIES: u32 = 5;
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// Wrong ones are forgotten after this.
const FORGET: Duration = Duration::from_secs(15 * 60);
const BUCKETS: usize = 1 << 16;

#[derive(Debug, Clone, Copy)]
struct Wrong {
    count: u32,
    last: Instant,
}

/// The wrong passwords of late. Senders are told apart by a hash of a seed of
/// its own into a fixed number of places: names nobody has take no memory,
/// and behave as those someone has.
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
    fn at<T>(&self, key: &str, change: impl FnOnce(&mut Option<Wrong>) -> T) -> T {
        let place = usize::try_from(self.seed.hash_one(key) % BUCKETS as u64).unwrap_or(0);
        let mut wrong = self.wrong.lock().unwrap_or_else(PoisonError::into_inner);
        change(wrong.get_mut(place).unwrap_or(&mut None))
    }

    /// Count one more of `key` as wrong.
    ///
    /// # Errors
    ///
    /// How long until it may be tried again, when not now; it is not counted.
    fn begin(&self, key: &str, now: Instant) -> Result<(), Duration> {
        self.at(key, |place| {
            let before = place
                .filter(|w| now.saturating_duration_since(w.last) < FORGET)
                .map_or(0, |w| w.count);
            if let Some(Wrong { last, .. }) = *place
                && before >= FREE_TRIES
            {
                let wait = Duration::from_secs(1 << (before - FREE_TRIES).min(5)).min(LONGEST_WAIT);
                let left = wait.saturating_sub(now.saturating_duration_since(last));
                if !left.is_zero() {
                    return Err(left);
                }
            }
            *place = Some(Wrong {
                count: before.saturating_add(1),
                last: now,
            });
            Ok(())
        })
    }

    /// It was right.
    fn clear(&self, key: &str) {
        self.at(key, |place| *place = None);
    }

    /// It was not compared after all.
    fn take_back(&self, key: &str) {
        self.at(key, |place| {
            if let Some(wrong) = place {
                wrong.count = wrong.count.saturating_sub(1);
            }
        });
    }
}

/// The session's token in the request's cookies: over https (`secure`) only
/// from the one that nobody but this host sets.
fn token(headers: &HeaderMap, secure: bool) -> Option<&str> {
    named(headers, https_prefix(headers), COOKIE)
        .or_else(|| named(headers, "", COOKIE).filter(|_| !secure))
}

/// What the browser that sent `headers` is known by, when it is.
pub fn browser_token(headers: &HeaderMap) -> Option<&str> {
    named(headers, https_prefix(headers), BROWSER_COOKIE)
        .or_else(|| named(headers, "", BROWSER_COOKIE))
}

/// How the names of cookies set over https start, at this request's path.
fn https_prefix(headers: &HeaderMap) -> &'static str {
    if crate::dashboard::base_path(headers).is_empty() {
        HOST
    } else {
        SECURE
    }
}

/// The value of the cookie `prefix` + `name`. A `__Secure-` one could also
/// have been set by another page of the domain for a longer path, which the
/// browser sends first: then there are two, and neither is taken, so nobody
/// is made to act in a session someone else signed in to. Whoever sees that
/// is signed out until the other cookie is cleared.
fn named<'a>(headers: &'a HeaderMap, prefix: &str, name: &str) -> Option<&'a str> {
    let mut found = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| {
            let pair = pair.trim().strip_prefix(prefix)?;
            pair.strip_prefix(name)?.strip_prefix('=')
        });
    let first = found.next()?;
    if prefix == SECURE && found.next().is_some() {
        return None;
    }
    Some(first)
}

/// The cookie that keeps `token`, or with `None` forgets it. Only sent over
/// https when the page was reached over it, which its `Origin` tells.
pub fn cookie(token: Option<&str>, headers: &HeaderMap) -> HeaderValue {
    set(COOKIE, token, headers)
}

/// The cookie by which the browser is known from now on.
pub fn browser_cookie(token: &str, headers: &HeaderMap) -> HeaderValue {
    set(BROWSER_COOKIE, Some(token), headers)
}

fn over_https(headers: &HeaderMap) -> bool {
    headers
        .get(header::ORIGIN)
        .is_some_and(|o| o.as_bytes().starts_with(b"https://"))
}

fn set(name: &str, token: Option<&str>, headers: &HeaderMap) -> HeaderValue {
    let (prefix, secure) = if over_https(headers) {
        (https_prefix(headers), "; Secure")
    } else {
        ("", "")
    };
    let path = match crate::dashboard::base_path(headers) {
        "" => "/",
        base => base,
    };
    let (token, age) = token.map_or(("", 0), |token| (token, COOKIE_SECS));
    HeaderValue::from_str(&format!(
        "{prefix}{name}={token}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={age}{secure}"
    ))
    .unwrap_or(HeaderValue::from_static(""))
}

/// What anyone may reach: the sign-in page and that of a link, what they
/// load, signing in, and whether the gateway is up. The dashboard's files
/// are in every copy of Lanting.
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

/// Whether `allowed_origins` has this address with https: then no cookie that
/// came without it is taken.
fn listed_with_https(headers: &HeaderMap, state: &AppState) -> bool {
    let origins = state.allowed_origins.load();
    origins
        .iter()
        .map(|origin| origin.trim_end_matches('/'))
        .any(|o| o.starts_with("https://") && crate::dashboard::same_origin(o, headers))
}

/// Whether the page is open over http at an address that is listed with
/// https, where signing in would not last.
pub fn wants_https(headers: &HeaderMap, state: &AppState) -> bool {
    listed_with_https(headers, state) && !over_https(headers)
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
    foreign(request.headers(), state)
}

/// Whether the page that sent this is at an address that is neither the
/// request's own nor in `allowed_origins`.
pub fn foreign(headers: &HeaderMap, state: &AppState) -> bool {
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
    let secure = listed_with_https(request.headers(), &state);
    let caller = match token(request.headers(), secure) {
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
        // Not what a page in the browser loads to show another (`/agent.txt`):
        // told that it cannot, it opens the other by its address.
        let page = !path.starts_with("/api") && !path.starts_with("/ws") && !path.ends_with(".txt");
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
            [("x-lanting-login", "1")],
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
    let every = if cfg!(test) {
        Duration::from_millis(20)
    } else {
        Duration::from_secs(5)
    };
    loop {
        tokio::time::sleep(every).await;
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
        let ada = Sender::Named("ada".into()).key();
        let mut now = Instant::now();
        for _ in 0..FREE_TRIES {
            assert_eq!(tries.begin(&ada, now), Ok(()));
        }
        let cased = Sender::Named("Ada".into()).key();
        assert_eq!(tries.begin(&cased, now), Err(Duration::from_secs(1)));
        for _ in 0..20 {
            now += LONGEST_WAIT;
            assert_eq!(tries.begin(&ada, now), Ok(()), "not for good");
        }
        assert_eq!(tries.begin(&ada, now), Err(LONGEST_WAIT));
        assert_eq!(tries.begin(&ada, now + FORGET), Ok(()));
        assert_eq!(tries.begin(&ada, now + FORGET), Ok(()), "from the start");
        tries.clear(&ada);
        for _ in 0..FREE_TRIES {
            assert_eq!(tries.begin(&ada, now), Ok(()));
        }
        tries.take_back(&ada);
        assert_eq!(tries.begin(&ada, now), Ok(()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn many_sent_at_once_are_not_all_compared() {
        let passwords = Passwords::default();
        let hash = hash_of("correct horse battery").unwrap();
        let send = |sender: Sender, password: &str| {
            let (passwords, password) = (passwords.clone(), password.to_string());
            let hash = Some(hash.clone());
            tokio::spawn(async move { passwords.check(&sender, password, hash).await })
        };
        let ada = || Sender::Named("ada".into());
        let all: Vec<_> = (0..200).map(|_| send(ada(), "a wrong one")).collect();
        let mut compared = 0;
        for one in all {
            match one.await.unwrap() {
                Ok(right) => {
                    assert!(!right);
                    compared += 1;
                }
                Err(e) => assert!(matches!(e, ApiError::TooManyRequests(_)), "{e:?}"),
            }
        }
        // A slow host sees the first waits end before the last is sent.
        assert!(compared <= FREE_TRIES + 3, "{compared}");
        // Counted apart: not slowed down, nor does hers clear the others'.
        let known = || Sender::Known("ada".into());
        let right = send(known(), "correct horse battery").await.unwrap();
        assert!(right.unwrap(), "she is let in all the same");
        let strangers = &passwords.strangers.tries;
        let counted = strangers.at("ada", |wrong| wrong.map_or(0, |w| w.count));
        assert!(counted >= FREE_TRIES, "{counted}");
        // Costs no hash, so it is no try either.
        let long = "x".repeat(MAX_PASSWORD + 1);
        for _ in 0..FREE_TRIES * 2 {
            let long = send(known(), &long).await.unwrap();
            assert!(matches!(long, Err(ApiError::BadRequest(_))));
        }
        let right = send(known(), "correct horse battery").await.unwrap();
        assert!(right.unwrap());
    }

    #[tokio::test]
    async fn a_chat_ends_with_what_let_it_in() {
        let db = lanting_db::connect_in_memory().await.unwrap();
        let user = lanting_db::repo::users::ensure_default(&db)
            .await
            .unwrap()
            .id;
        // Left to run, not cut off: a query dropped half way takes the
        // database in memory with it.
        let over = |session: Option<String>| {
            let open = tokio::spawn(until_signed_out(db.clone(), session));
            async move {
                for _ in 0..40 {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    if open.is_finished() {
                        return true;
                    }
                }
                false
            }
        };
        assert!(!over(None).await, "open while none is asked for");
        logins::turn_on(&db, user, "ada", Some("h")).await.unwrap();
        assert!(over(None).await, "nobody signed in on it");
        let token = logins::sign_in(&db, user, "h", "b").await.unwrap();
        let (session, _) = logins::signed_in(&db, &token).await.unwrap().unwrap();
        assert!(!over(Some(session.clone())).await);
        logins::sign_out(&db, user, &session).await.unwrap();
        assert!(over(Some(session)).await, "signed out");
        let token = logins::sign_in(&db, user, "h", "b").await.unwrap();
        let (session, _) = logins::signed_in(&db, &token).await.unwrap().unwrap();
        logins::turn_off(&db).await.unwrap();
        assert!(over(Some(session)).await, "its login is off");
    }

    #[test]
    fn the_cookie_is_the_dashboard_s_alone() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("a=b; lanting_sessions=x; lanting_session=t0k; c=d"),
        );
        assert_eq!(token(&headers, false), Some("t0k"));
        assert_eq!(token(&headers, true), None, "another host may have set it");
        let plain = cookie(Some("t0k"), &headers);
        let plain = plain.to_str().unwrap();
        assert!(plain.contains("HttpOnly; SameSite=Lax") && !plain.contains("Secure"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://lanting.example.com"),
        );
        let secure = cookie(Some("t0k"), &headers);
        let secure = secure.to_str().unwrap();
        assert!(secure.starts_with("__Host-lanting_session=t0k; Path=/; "));
        assert!(secure.ends_with("; Secure") && !secure.contains("Domain"));
        let gone = cookie(None, &headers);
        assert!(gone.to_str().unwrap().contains("=; Path=/; "));
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("lanting_session=planted; __Host-lanting_session=t0k"),
        );
        assert_eq!(token(&headers, true), Some("t0k"));
        assert_eq!(token(&headers, false), Some("t0k"));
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
