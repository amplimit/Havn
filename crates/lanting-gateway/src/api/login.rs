//! The dashboard's login (issue #453): signing in and out, the links people
//! choose a password by, turning it on and off, and who has an account.

use std::str::FromStr as _;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use axum::{Extension, Json};
use lanting_core::UserId;
use lanting_db::DbError;
use lanting_db::repo::{logins, users};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::AppState;
use crate::api::ApiError;
use crate::audit;
use crate::auth::AuthedUser;
use crate::login::{Caller, MIN_PASSWORD, Sender, browser_cookie, browser_token, cookie, refused};

/// What a browser calls itself, as it is listed.
fn browser(headers: &HeaderMap) -> String {
    headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect()
}

/// The session of the browser that calls, when it has one.
fn session(caller: Option<&Extension<Caller>>) -> Option<&str> {
    match caller {
        Some(Extension(Caller::SignedIn(_, session))) => Some(session),
        _ => None,
    }
}

/// Refuses where signing in would not last: before anything is changed for it.
fn over_https(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    if crate::login::wants_https(headers, state) {
        return Err(ApiError::BadRequest(
            "this address is listed with https: open the page over https".into(),
        ));
    }
    Ok(())
}

/// Sign `user` in on the browser that sent `headers`, by the password of hash
/// `present`.
async fn let_in(
    state: &AppState,
    user: UserId,
    present: &str,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let token = logins::sign_in(&state.db, user, present, &browser(headers))
        .await
        .map_err(|e| match e {
            DbError::NotFound => ApiError::Unauthorized,
            e => e.into(),
        })?;
    let mut response = StatusCode::NO_CONTENT.into_response();
    let cookies = response.headers_mut();
    cookies.append(header::SET_COOKIE, cookie(Some(&token), headers));
    let before = browser_token(headers);
    if let Some(token) = logins::remember_browser(&state.db, user, present, before).await? {
        cookies.append(header::SET_COOKIE, browser_cookie(&token, headers));
    }
    Ok(response)
}

/// Whether `user` signed in before on the browser that sent `headers`.
async fn known(state: &AppState, user: UserId, headers: &HeaderMap) -> Result<bool, ApiError> {
    match browser_token(headers) {
        Some(token) => Ok(logins::knows_browser(&state.db, user, token).await?),
        None => Ok(false),
    }
}

async fn must_be_on(state: &AppState) -> Result<(), ApiError> {
    if logins::is_on(&state.db).await? {
        Ok(())
    } else {
        Err(ApiError::Conflict(
            "this gateway's dashboard asks for no login".into(),
        ))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    pub name: String,
    pub password: String,
}

/// `POST /login`. A name nobody has, a wrong password and an account that
/// is disabled or has no password yet are told apart in the log alone.
pub async fn sign_in(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<SignIn>,
) -> Result<Response, ApiError> {
    must_be_on(&state).await?;
    over_https(&state, &headers)?;
    let name = req.name.trim();
    let (user, hash) = match logins::by_name(&state.db, name).await? {
        Some((user, hash)) => (Some(user), hash),
        None => (None, None),
    };
    let sender = match (&user, browser_token(&headers)) {
        (Some(user), Some(token)) if known(&state, user.id, &headers).await? => {
            Sender::Known(token.to_string())
        }
        _ => Sender::Named(name.to_string()),
    };
    let right = state
        .passwords
        .check(&sender, req.password, hash.clone())
        .await?;
    let (Some(user), Some(hash)) = (user, hash) else {
        tracing::warn!("a sign-in with a name nobody has, or no password yet");
        return Err(ApiError::Unauthorized);
    };
    if !right || user.disabled {
        // Not waited for: it would tell a name someone has by its time.
        let details = json!({ "browser": browser(&headers), "disabled": user.disabled });
        tokio::spawn(async move {
            audit::record_user_action(&state.db, user.id, "login.failed", details).await;
        });
        return Err(ApiError::Unauthorized);
    }
    let response = let_in(&state, user.id, &hash, &headers).await?;
    audit::record_user_action(
        &state.db,
        user.id,
        "login.signed_in",
        json!({ "browser": browser(&headers) }),
    )
    .await;
    Ok(response)
}

/// `POST /login/out`.
pub async fn sign_out(
    State(state): State<AppState>,
    user: AuthedUser,
    caller: Option<Extension<Caller>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(session) = session(caller.as_ref())
        && logins::sign_out(&state.db, user.id, session).await?
    {
        audit::record_user_action(&state.db, user.id, "login.signed_out", json!({})).await;
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, cookie(None, &headers));
    Ok(response)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkRequest {
    pub token: String,
}

/// Whose a link is.
#[derive(Debug, Serialize)]
pub struct LinkView {
    pub name: String,
    pub display_name: String,
    pub min_password: usize,
}

fn void() -> ApiError {
    ApiError::Conflict("this link is used, replaced or over a day old: ask for another".into())
}

/// `POST /login/link`: whose link it is, before it is used.
pub async fn link(
    State(state): State<AppState>,
    Json(req): Json<LinkRequest>,
) -> Result<Json<LinkView>, ApiError> {
    must_be_on(&state).await?;
    let user = logins::link_user(&state.db, &req.token)
        .await?
        .ok_or_else(void)?;
    Ok(Json(LinkView {
        name: user.external_id.unwrap_or_default(),
        display_name: user.display_name,
        min_password: MIN_PASSWORD,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkPassword {
    pub token: String,
    pub password: String,
}

/// `POST /login/link/password`: use the link up, and sign in.
pub async fn link_password(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<LinkPassword>,
) -> Result<Response, ApiError> {
    must_be_on(&state).await?;
    over_https(&state, &headers)?;
    // Before anything is hashed: whoever has no link costs nothing.
    let user = logins::link_user(&state.db, &req.token)
        .await?
        .ok_or_else(void)?;
    if let Some(why) = refused(&req.password, user.external_id.as_deref().unwrap_or("")) {
        return Err(ApiError::BadRequest(why));
    }
    let first = logins::password_hash(&state.db, user.id).await?.is_none();
    let hash = state.passwords.hash(req.password).await?;
    let user = logins::use_link(&state.db, &req.token, &hash)
        .await?
        .ok_or_else(void)?;
    audit::record_user_action(
        &state.db,
        user.id,
        "login.password_set",
        json!({ "by": "link", "browser": browser(&headers) }),
    )
    .await;
    // Made with `lanting user invite`, or before accounts came with an agent: at
    // its first password, not when one forgotten is chosen again.
    if first {
        give_first_agent(&state, user.id, &user.display_name).await;
    }
    let_in(&state, user.id, &hash, &headers).await
}

/// Whether the dashboard asks for a login.
#[derive(Debug, Serialize)]
pub struct LoginSettings {
    pub on: bool,
    /// The caller may turn it on and off.
    pub editable: bool,
    /// A proxy signs people in, so Lanting does not.
    pub trust_header: bool,
    /// The name the caller signs in with, when they have one.
    pub name: Option<String>,
    pub min_password: usize,
}

/// `GET /settings/login`.
pub async fn settings(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<LoginSettings>, ApiError> {
    let name = users::find_by_id(&state.db, user.id)
        .await?
        .and_then(|u| u.external_id);
    Ok(Json(LoginSettings {
        on: logins::is_on(&state.db).await?,
        editable: user.operator,
        trust_header: state.trusted_proxies.is_some(),
        name,
        min_password: MIN_PASSWORD,
    }))
}

fn taken(e: DbError) -> ApiError {
    match e {
        DbError::Conflict("users.external_id") => {
            ApiError::Conflict("someone else has this name".into())
        }
        DbError::Conflict("the name they have") => ApiError::Conflict(
            "this account has a name; `lanting user set-external-id` on the host changes it".into(),
        ),
        e => e.into(),
    }
}

/// `POST /settings/login/on`: from then on the dashboard asks for a login;
/// the caller has one, and is signed in.
pub async fn turn_on(
    State(state): State<AppState>,
    user: AuthedUser,
    headers: HeaderMap,
    Json(req): Json<SignIn>,
) -> Result<Response, ApiError> {
    user.must_operate("the login")?;
    over_https(&state, &headers)?;
    if logins::is_on(&state.db).await? {
        return Err(ApiError::Conflict("the login is on already".into()));
    }
    let name = req.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("a name to sign in with".into()));
    }
    if let Some(why) = refused(&req.password, name) {
        return Err(ApiError::BadRequest(why));
    }
    // Else nothing could be changed from here any more, this setting neither.
    if crate::login::foreign(&headers, &state) {
        return Err(ApiError::BadRequest(
            "this page's address is not in allowed_origins of config.toml: add it first".into(),
        ));
    }
    let hash = state.passwords.hash(req.password).await?;
    logins::turn_on(&state.db, user.id, name, Some(&hash))
        .await
        .map_err(taken)?;
    audit::record_user_action(
        &state.db,
        user.id,
        "login.turned_on",
        json!({ "name": name }),
    )
    .await;
    let_in(&state, user.id, &hash, &headers).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresentPassword {
    pub password: String,
}

/// Refuses unless `password` is `user`'s, and gives its hash: what asks for
/// it could be changed by whoever finds their browser open.
async fn must_know(
    state: &AppState,
    user: &AuthedUser,
    caller: Option<&Extension<Caller>>,
    password: String,
) -> Result<String, ApiError> {
    let sender = session(caller).map_or_else(|| user.id.to_string(), str::to_string);
    let hash = logins::password_hash(&state.db, user.id).await?;
    let right = state
        .passwords
        .check(&Sender::Known(sender), password, hash.clone())
        .await?;
    hash.filter(|_| right)
        .ok_or_else(|| ApiError::Forbidden("that is not your present password".into()))
}

/// `POST /settings/login/off`: the dashboard asks for none, and everyone is
/// signed out. The accounts stay.
pub async fn turn_off(
    State(state): State<AppState>,
    user: AuthedUser,
    caller: Option<Extension<Caller>>,
    Json(req): Json<PresentPassword>,
) -> Result<StatusCode, ApiError> {
    user.must_operate("the login")?;
    must_be_on(&state).await?;
    must_know(&state, &user, caller.as_ref(), req.password).await?;
    logins::turn_off(&state.db).await?;
    audit::record_user_action(&state.db, user.id, "login.turned_off", json!({})).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordPut {
    pub present: String,
    pub password: String,
}

/// `PUT /me/password`: change it, and sign out every other browser.
pub async fn change_password(
    State(state): State<AppState>,
    user: AuthedUser,
    caller: Option<Extension<Caller>>,
    headers: HeaderMap,
    Json(req): Json<PasswordPut>,
) -> Result<StatusCode, ApiError> {
    must_be_on(&state).await?;
    let name = users::find_by_id(&state.db, user.id)
        .await?
        .and_then(|u| u.external_id)
        .unwrap_or_default();
    if let Some(why) = refused(&req.password, &name) {
        return Err(ApiError::BadRequest(why));
    }
    let present = must_know(&state, &user, caller.as_ref(), req.present).await?;
    let hash = state.passwords.hash(req.password).await?;
    let keep = session(caller.as_ref());
    let here = logins::Here {
        session: keep,
        browser: browser_token(&headers),
    };
    logins::set_password(&state.db, user.id, &present, &hash, here)
        .await
        .map_err(|e| match e {
            DbError::NotFound => ApiError::Conflict("your password was changed meanwhile".into()),
            e => e.into(),
        })?;
    audit::record_user_action(
        &state.db,
        user.id,
        "login.password_set",
        json!({ "by": "present password" }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
pub struct SessionView {
    pub id: String,
    pub browser: String,
    /// Unix seconds.
    pub created_at: i64,
    pub last_used_at: i64,
    /// The browser that asks.
    pub this: bool,
}

/// `GET /me/sessions`: the browsers the caller is signed in on.
pub async fn sessions(
    State(state): State<AppState>,
    user: AuthedUser,
    caller: Option<Extension<Caller>>,
) -> Result<Json<Vec<SessionView>>, ApiError> {
    let here = session(caller.as_ref());
    let all = logins::sessions(&state.db, user.id).await?;
    Ok(Json(
        all.into_iter()
            .map(|s| SessionView {
                this: here == Some(s.id.as_str()),
                id: s.id,
                browser: s.browser,
                created_at: s.created_at,
                last_used_at: s.last_used_at,
            })
            .collect(),
    ))
}

/// `DELETE /me/sessions/:id`: sign one of them out.
pub async fn end_session(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if !logins::sign_out(&state.db, user.id, &id).await? {
        return Err(ApiError::NotFound);
    }
    audit::record_user_action(
        &state.db,
        user.id,
        "login.signed_out",
        json!({ "session": id }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /me/sessions`: sign out every browser but the one that asks.
pub async fn end_other_sessions(
    State(state): State<AppState>,
    user: AuthedUser,
    caller: Option<Extension<Caller>>,
) -> Result<StatusCode, ApiError> {
    let ended = logins::sign_out_others(&state.db, user.id, session(caller.as_ref())).await?;
    audit::record_user_action(
        &state.db,
        user.id,
        "login.signed_out",
        json!({ "others": ended }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

const PEOPLE: &str = "who has an account";

#[derive(Debug, Serialize)]
pub struct PersonView {
    pub id: String,
    /// What they sign in with; none for a user made without one.
    pub name: Option<String>,
    pub display_name: String,
    pub operator: bool,
    pub disabled: bool,
    pub has_password: bool,
    /// Unix seconds.
    pub link_until: Option<i64>,
    pub agents: Vec<PersonAgent>,
    pub last_seen_at: Option<i64>,
    /// The caller.
    pub this: bool,
    /// Only the people on their list ask them, hand them tasks or send them
    /// notices (issue #465).
    pub reached_by_list: bool,
    /// The ids of those on it.
    pub reach_list: Vec<String>,
}

/// An agent of someone's, as the operator sees it: that it is there, not what
/// is in it.
#[derive(Debug, Serialize)]
pub struct PersonAgent {
    pub name: String,
    /// Others reach them through it.
    pub main: bool,
    pub running: bool,
}

/// `GET /people`: the gateway's accounts, and the agents each has.
pub async fn people(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<Vec<PersonView>>, ApiError> {
    user.must_operate(PEOPLE)?;
    let me = user.id.to_string();
    let mut out = Vec::new();
    for p in logins::people(&state.db).await? {
        let mut agents = Vec::new();
        if p.agents > 0 {
            let id = person(&p.id)?;
            let main = lanting_db::repo::person_requests::main_agent(&state.db, id)
                .await?
                .map(|agent| agent.id);
            for agent in lanting_db::repo::agents::list_for_owner(&state.db, id).await? {
                agents.push(PersonAgent {
                    main: Some(agent.id) == main,
                    running: state.registry.is_connected(agent.id).await,
                    name: agent.name,
                });
            }
        }
        let list = lanting_db::repo::person_requests::reach_list(&state.db, person(&p.id)?).await?;
        out.push(PersonView {
            reached_by_list: list.by_list,
            reach_list: list.allowed.iter().map(ToString::to_string).collect(),
            this: p.id == me,
            id: p.id,
            name: p.name,
            display_name: p.display_name,
            operator: p.operator,
            disabled: p.disabled,
            has_password: p.has_password,
            link_until: p.link_until,
            agents,
            last_seen_at: p.last_seen_at,
        });
    }
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPerson {
    pub name: String,
    #[serde(default)]
    pub display_name: String,
}

/// A link for someone, shown once.
#[derive(Debug, Serialize)]
pub struct NewLink {
    /// Whose it is.
    pub id: String,
    /// What follows `/join#` of the dashboard's address.
    pub token: String,
    /// That address, when the dashboard has a public one: who makes the link
    /// may have opened it under this host's own name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

async fn new_link(
    state: &AppState,
    by: &AuthedUser,
    user: UserId,
    headers: &HeaderMap,
) -> Result<NewLink, ApiError> {
    let token = logins::new_link(&state.db, user)
        .await
        .map_err(|e| match e {
            DbError::NotFound => ApiError::Conflict(
                "a link is for someone who has a name to sign in with and is not disabled".into(),
            ),
            e => e.into(),
        })?;
    audit::record_user_action(
        &state.db,
        by.id,
        "login.link_made",
        json!({ "user_id": user.to_string() }),
    )
    .await;
    let public = |origin: &str| !crate::dashboard::local_origin(origin);
    let origins = state.allowed_origins.load();
    let here = headers
        .get(header::ORIGIN)
        .and_then(|origin| origin.to_str().ok());
    Ok(NewLink {
        id: user.to_string(),
        token,
        origin: here
            .into_iter()
            .chain(origins.iter().map(|origin| origin.trim_end_matches('/')))
            .find(|origin| public(origin))
            .map(str::to_string),
    })
}

/// `POST /people`: an account for someone, and the link they choose their
/// password by.
pub async fn add_person(
    State(state): State<AppState>,
    user: AuthedUser,
    headers: HeaderMap,
    Json(req): Json<NewPerson>,
) -> Result<(StatusCode, Json<NewLink>), ApiError> {
    user.must_operate(PEOPLE)?;
    must_be_on(&state).await?;
    let name = req.name.trim();
    if name.is_empty() {
        return Err(ApiError::BadRequest("a name to sign in with".into()));
    }
    // Two that differ in case alone would each need the exact one.
    if logins::by_name(&state.db, name).await?.is_some() {
        return Err(ApiError::Conflict("someone has this name".into()));
    }
    let display_name = match req.display_name.trim() {
        "" => name,
        display_name => display_name,
    };
    let id = UserId::new();
    users::create_with_id(&state.db, id, display_name, Some(name))
        .await
        .map_err(taken)?;
    audit::record_user_action(
        &state.db,
        user.id,
        "user.added",
        json!({ "user_id": id.to_string(), "name": name }),
    )
    .await;
    give_first_agent(&state, id, display_name).await;
    let link = new_link(&state, &user, id, &headers).await?;
    Ok((StatusCode::CREATED, Json(link)))
}

/// The agent an account comes with (issue #463). One without it can make its
/// own, so a failure is not the account's.
async fn give_first_agent(state: &AppState, user: UserId, display_name: &str) {
    if let Err(e) = crate::api::agents::first_agent(state, user, display_name).await {
        tracing::warn!(user_id = %user, error = %e, "an account was left without an agent");
    }
}

fn person(id: &str) -> Result<UserId, ApiError> {
    UserId::from_str(id).map_err(|_| ApiError::NotFound)
}

/// `POST /people/:id/link`: another link, for whoever lost theirs or forgot
/// their password. The password they have works until it is used.
pub async fn person_link(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<NewLink>, ApiError> {
    user.must_operate(PEOPLE)?;
    must_be_on(&state).await?;
    let id = person(&id)?;
    users::find_by_id(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(new_link(&state, &user, id, &headers).await?))
}

/// A line between two people, as the operator sees it (issue #459).
#[derive(Debug, Serialize)]
pub struct LineView {
    pub id: String,
    pub from: String,
    pub from_name: String,
    pub to: String,
    pub to_name: String,
    pub both_ways: bool,
    pub reason: String,
    pub made_by: Option<String>,
    pub made_at: String,
    pub ends_at: Option<String>,
    pub holds: bool,
    /// One of the two joined or left a team since: keep it or take it away.
    pub review: bool,
}

impl From<lanting_db::repo::person_requests::Line> for LineView {
    fn from(l: lanting_db::repo::person_requests::Line) -> Self {
        Self {
            id: l.id,
            from: l.from_user_id,
            from_name: l.from_name,
            to: l.to_user_id,
            to_name: l.to_name,
            both_ways: l.both_ways,
            reason: l.reason,
            made_by: l.made_by,
            made_at: l.made_at,
            ends_at: l.ends_at,
            holds: l.holds,
            review: l.review,
        }
    }
}

/// `GET /people/lines`: the lines between people, beside the teams.
pub async fn lines(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<Vec<LineView>>, ApiError> {
    user.must_operate(PEOPLE)?;
    Ok(Json(
        lanting_db::repo::person_requests::lines(&state.db)
            .await?
            .into_iter()
            .map(LineView::from)
            .collect(),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewLineBody {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub both_ways: bool,
    pub reason: String,
    /// Days it holds; 30 when left out, none for 0.
    #[serde(default)]
    pub days: Option<i64>,
}

/// Days a line holds unless said otherwise.
const LINE_DAYS: i64 = 30;
const MOST_LINE_DAYS: i64 = 3650;
const MOST_REASON_CHARS: usize = 500;

/// `POST /people/lines`: draw a line from someone to someone, or both ways,
/// with a reason, for some days.
pub async fn add_line(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(req): Json<NewLineBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    user.must_operate(PEOPLE)?;
    let parse = |id: &str| {
        UserId::from_str(id).map_err(|_| ApiError::BadRequest(format!("{id:?} is not a user id")))
    };
    let (from, to) = (parse(&req.from)?, parse(&req.to)?);
    let reason = req.reason.trim();
    if reason.is_empty() || reason.chars().count() > MOST_REASON_CHARS {
        return Err(ApiError::BadRequest(format!(
            "a reason, of at most {MOST_REASON_CHARS} characters"
        )));
    }
    let days = req.days.unwrap_or(LINE_DAYS);
    if !(0..=MOST_LINE_DAYS).contains(&days) {
        return Err(ApiError::BadRequest(format!(
            "0 (no end) to {MOST_LINE_DAYS} days"
        )));
    }
    let now = chrono::Utc::now();
    let ends_at =
        (days > 0).then(|| lanting_db::repo::tasks::stamp(now + chrono::Duration::days(days)));
    let at = lanting_db::repo::tasks::stamp(now);
    let id = lanting_db::repo::person_requests::add_line(
        &state.db,
        lanting_db::repo::person_requests::NewLine {
            from,
            to,
            both_ways: req.both_ways,
            reason,
            made_by: Some(user.id),
            ends_at: ends_at.as_deref(),
            at: &at,
        },
    )
    .await?
    .ok_or_else(|| ApiError::BadRequest("two people who are there, not one".into()))?;
    audit::record_user_action(
        &state.db,
        user.id,
        "user.line.added",
        json!({
            "line": id,
            "from": from.to_string(),
            "to": to.to_string(),
            "both_ways": req.both_ways,
            "ends_at": ends_at,
        }),
    )
    .await;
    Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
}

/// `DELETE /people/lines/{id}`: what the teams say holds again.
pub async fn remove_line(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    user.must_operate(PEOPLE)?;
    let line = lanting_db::repo::person_requests::remove_line(&state.db, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    audit::record_user_action(
        &state.db,
        user.id,
        "user.line.removed",
        json!({ "line": id, "from": line.from_user_id, "to": line.to_user_id }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /people/lines/{id}/keep`: a line up for review stays as it is.
pub async fn keep_line(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    user.must_operate(PEOPLE)?;
    match lanting_db::repo::person_requests::keep_line(&state.db, &id).await? {
        None => return Err(ApiError::NotFound),
        Some(true) => {
            audit::record_user_action(&state.db, user.id, "user.line.kept", json!({ "line": id }))
                .await;
        }
        // Not up for review: nothing to keep.
        Some(false) => {}
    }
    Ok(StatusCode::NO_CONTENT)
}

/// A team in the tree of teams (issue #459).
#[derive(Debug, Serialize)]
pub struct TreeTeamView {
    pub id: String,
    pub name: String,
    pub open_to_all: bool,
    pub lead: Option<TreePerson>,
    pub people: Vec<TreePerson>,
    /// The teams it is under: those its lead is in.
    pub under: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct TreePerson {
    pub id: String,
    pub name: String,
}

/// `GET /people/tree`: the teams as a tree, each with its lead and people.
pub async fn tree(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<Vec<TreeTeamView>>, ApiError> {
    user.must_operate(PEOPLE)?;
    let person = |(id, name): (String, String)| TreePerson { id, name };
    Ok(Json(
        lanting_db::repo::teams::tree(&state.db)
            .await?
            .into_iter()
            .map(|t| TreeTeamView {
                id: t.id,
                name: t.name,
                open_to_all: t.open_to_all,
                lead: t.lead.map(person),
                people: t.people.into_iter().map(person).collect(),
                under: t.under,
            })
            .collect(),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeadPut {
    /// One of the team's people; none for no lead.
    #[serde(default)]
    pub user: Option<String>,
}

/// `PUT /teams/{id}/lead`: who of its people leads a team, which puts the
/// team under the others its lead is in (issue #459).
pub async fn team_lead(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<LeadPut>,
) -> Result<StatusCode, ApiError> {
    user.must_operate("naming a team's lead")?;
    let team = lanting_core::TeamId::from_str(&id).map_err(|_| ApiError::NotFound)?;
    let lead = match req.user.as_deref() {
        Some(one) => Some(
            UserId::from_str(one)
                .map_err(|_| ApiError::BadRequest(format!("{one:?} is not a user id")))?,
        ),
        None => None,
    };
    if !lanting_db::repo::teams::set_lead(&state.db, team, lead).await? {
        if lanting_db::repo::teams::find_by_id(&state.db, team)
            .await?
            .is_none()
        {
            return Err(ApiError::NotFound);
        }
        return Err(ApiError::Conflict(
            "the lead is one of the team's people who has not left".into(),
        ));
    }
    audit::record_user_action(
        &state.db,
        user.id,
        "team.lead_set",
        json!({ "team_id": id, "lead": req.user }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Someone one reaches, or who reaches one, and why.
#[derive(Debug, Serialize)]
pub struct ReachedView {
    pub id: String,
    pub name: String,
    /// The teams that join them: together, or theirs open to all.
    pub teams: Vec<String>,
    /// When a line joins them: why, by whom, until when.
    pub line: Option<String>,
    pub line_by: Option<String>,
    pub line_until: Option<String>,
}

impl From<lanting_db::repo::person_requests::Contact> for ReachedView {
    fn from(c: lanting_db::repo::person_requests::Contact) -> Self {
        let (line, line_by, line_until) = match c.line {
            Some(l) => (Some(l.reason), l.by, l.until),
            None => (None, None, None),
        };
        Self {
            id: c.id.to_string(),
            name: c.display_name,
            teams: c.teams,
            line,
            line_by,
            line_until,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PersonReachView {
    pub reaches: Vec<ReachedView>,
    pub reached_by: Vec<ReachedView>,
}

/// `GET /people/{id}/reach`: whom someone reaches, and who reaches them,
/// each with why (issue #459).
pub async fn person_reach(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<Json<PersonReachView>, ApiError> {
    user.must_operate(PEOPLE)?;
    let id = person(&id)?;
    let reaches = lanting_db::repo::person_requests::reachable(&state.db, id)
        .await?
        .into_iter()
        .map(|(c, _)| ReachedView::from(c))
        .collect();
    let reached_by = lanting_db::repo::person_requests::reached_by(&state.db, id)
        .await?
        .into_iter()
        .map(ReachedView::from)
        .collect();
    Ok(Json(PersonReachView {
        reaches,
        reached_by,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenPut {
    pub open: bool,
}

/// `PUT /teams/{id}/open`: everyone reaches the people of this team, or
/// only its own people do (issue #459).
pub async fn team_open(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<OpenPut>,
) -> Result<StatusCode, ApiError> {
    user.must_operate("opening a team to all")?;
    let team = lanting_core::TeamId::from_str(&id).map_err(|_| ApiError::NotFound)?;
    if !lanting_db::repo::teams::set_open(&state.db, team, req.open).await? {
        return Err(ApiError::NotFound);
    }
    audit::record_user_action(
        &state.db,
        user.id,
        "team.opened",
        json!({ "team_id": id, "open": req.open }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReachPut {
    /// Only those on the list reach them.
    pub by_list: bool,
    /// The ids of those on it; the list as it is when left out.
    #[serde(default)]
    pub allowed: Option<Vec<String>>,
}

/// People on one list, at most.
const MOST_ON_A_LIST: usize = 500;

/// `PUT /people/:id/reach`: whether only the people on their list ask
/// someone, hand them tasks or send them notices, and who is on it. It
/// holds at once, also for what was asked or handed them before and is
/// still open; they reach others as before.
pub async fn set_reach(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<ReachPut>,
) -> Result<StatusCode, ApiError> {
    user.must_operate(PEOPLE)?;
    let id = person(&id)?;
    let allowed = match req.allowed {
        Some(given) => {
            if given.len() > MOST_ON_A_LIST {
                return Err(ApiError::BadRequest(format!(
                    "at most {MOST_ON_A_LIST} people on a list"
                )));
            }
            let mut allowed = Vec::new();
            for one in &given {
                let one = UserId::from_str(one)
                    .map_err(|_| ApiError::BadRequest(format!("{one:?} is not a user id")))?;
                if one != id && !allowed.contains(&one) {
                    allowed.push(one);
                }
            }
            allowed
        }
        None => {
            lanting_db::repo::person_requests::reach_list(&state.db, id)
                .await?
                .allowed
        }
    };
    let list = lanting_db::repo::person_requests::ReachList {
        by_list: req.by_list,
        allowed,
    };
    let at = lanting_db::repo::tasks::stamp(chrono::Utc::now());
    if !lanting_db::repo::person_requests::set_reach_list(&state.db, id, &list, &at).await? {
        return Err(ApiError::NotFound);
    }
    // As it was kept: who is not here is not on it.
    let list = lanting_db::repo::person_requests::reach_list(&state.db, id).await?;
    audit::record_user_action(
        &state.db,
        user.id,
        "user.reach_list.updated",
        json!({
            "user_id": id.to_string(),
            "by_list": list.by_list,
            "allowed": list.allowed.iter().map(ToString::to_string).collect::<Vec<_>>(),
        }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisabledPut {
    pub disabled: bool,
}

/// `PUT /people/:id/disabled`: someone left, or is back. Who left is signed
/// out and their agents are stopped; nothing of theirs is deleted.
pub async fn disable_person(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<DisabledPut>,
) -> Result<StatusCode, ApiError> {
    user.must_operate(PEOPLE)?;
    let id = person(&id)?;
    if req.disabled && id == user.id {
        return Err(ApiError::BadRequest("that is your own account".into()));
    }
    logins::set_disabled(&state.db, id, req.disabled, false)
        .await
        .map_err(|e| match e {
            DbError::Conflict(_) => ApiError::Conflict(
                "the gateway's first account, which its host acts as, is not disabled".into(),
            ),
            e => e.into(),
        })?;
    let action = if req.disabled {
        "user.disabled"
    } else {
        "user.enabled"
    };
    audit::record_user_action(
        &state.db,
        user.id,
        action,
        json!({ "user_id": id.to_string() }),
    )
    .await;
    if req.disabled {
        stop_agents_of_the_disabled(&state).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Stop the agents whose owners left, whether that was said here or with
/// `lanting user disable`.
pub(crate) async fn stop_agents_of_the_disabled(state: &AppState) {
    let agents = match logins::agents_of_the_disabled(&state.db).await {
        Ok(agents) => agents,
        Err(e) => {
            tracing::warn!(error = %e, "could not look for agents whose owners left");
            return;
        }
    };
    for (agent, owner) in agents {
        let (Ok(agent), Ok(owner)) = (agent.parse(), owner.parse()) else {
            continue;
        };
        let why = json!({ "reason": "its owner's account is disabled" });
        if let Err(e) = crate::api::agents::stop_agent(state, agent, owner, why).await {
            tracing::warn!(agent_id = %agent, error = %e, "could not stop an agent whose owner left");
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use axum::Router;
    use axum::body::Body;
    use axum::http::{Method, Request};
    use serde_json::Value;
    use tower::ServiceExt as _;

    const PASSWORD: &str = "a long enough one";

    struct Page {
        app: Router,
        cookie: Option<String>,
    }

    struct Answer {
        status: StatusCode,
        headers: HeaderMap,
        body: Value,
    }

    impl Page {
        async fn send(&self, method: Method, path: &str, body: Value, origin: &str) -> Answer {
            let mut request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::HOST, "127.0.0.1:3000")
                .header(header::ORIGIN, origin)
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(cookie) = &self.cookie {
                request = request.header(header::COOKIE, cookie);
            }
            let body = if body.is_null() {
                Body::empty()
            } else {
                Body::from(body.to_string())
            };
            let response = self
                .app
                .clone()
                .oneshot(request.body(body).unwrap())
                .await
                .unwrap();
            let (parts, body) = response.into_parts();
            let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
            Answer {
                status: parts.status,
                headers: parts.headers,
                body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            }
        }

        async fn call(&self, method: Method, path: &str, body: Value) -> Answer {
            self.send(method, path, body, "http://127.0.0.1:3000").await
        }

        async fn get(&self, path: &str) -> Answer {
            self.call(Method::GET, path, Value::Null).await
        }

        /// The same dashboard, on the browser `answer` signed in.
        fn kept(&self, answer: &Answer) -> Self {
            let cookies: Vec<&str> = answer
                .headers
                .get_all(header::SET_COOKIE)
                .iter()
                .filter_map(|c| c.to_str().ok()?.split(';').next())
                .collect();
            Self {
                app: self.app.clone(),
                cookie: Some(cookies.join("; ")),
            }
        }
    }

    async fn fresh() -> (AppState, Page) {
        let (state, _) = crate::auth::tests::state_with(false).await;
        let app = crate::dashboard::router(crate::management(), state.clone());
        (state, Page { app, cookie: None })
    }

    async fn on(page: &Page) -> Page {
        let answer = page
            .call(
                Method::POST,
                "/api/settings/login/on",
                json!({ "name": "ada", "password": PASSWORD }),
            )
            .await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.body);
        page.kept(&answer)
    }

    /// Bob, added by `ada`, on his own browser.
    async fn bob(anyone: &Page, ada: &Page) -> (String, Page) {
        let added = ada
            .call(Method::POST, "/api/people", json!({ "name": "bob" }))
            .await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
        let token = &added.body["token"];
        let whose = anyone
            .call(Method::POST, "/api/login/link", json!({ "token": token }))
            .await;
        assert_eq!(whose.body["name"], "bob");
        let chosen = json!({ "token": token, "password": "another long one" });
        let answer = anyone
            .call(Method::POST, "/api/login/link/password", chosen.clone())
            .await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        let again = anyone
            .call(Method::POST, "/api/login/link/password", chosen)
            .await;
        assert_eq!(again.status, StatusCode::CONFLICT, "good once");
        (
            added.body["id"].as_str().unwrap().to_string(),
            anyone.kept(&answer),
        )
    }

    /// Every path of the management API, as `main.rs` has them.
    fn paths() -> Vec<String> {
        let source = include_str!("../main.rs");
        let from = source.find("fn management()").unwrap();
        let mut paths = Vec::new();
        for part in source[from..].split(".route(").skip(1) {
            if let Some(path) = part.trim_start().strip_prefix('"') {
                let path = path.split('"').next().unwrap();
                let whole: Vec<&str> = path
                    .split('/')
                    .map(|p| if p.starts_with('{') { "x" } else { p })
                    .collect();
                paths.push(whole.join("/"));
            }
        }
        paths
    }

    #[tokio::test]
    async fn every_route_is_closed_to_whoever_did_not_sign_in() {
        let (_, anyone) = fresh().await;
        assert_eq!(anyone.get("/api/me").await.status, StatusCode::OK, "off");
        let body = json!({ "name": "ada", "password": PASSWORD });
        let unlisted = "https://lanting.example.com";
        let path = "/api/settings/login/on";
        let answer = anyone.send(Method::POST, path, body, unlisted).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "she would be out");
        let ada = on(&anyone).await;
        let open = [
            "/healthz",
            "/auth/info",
            "/login",
            "/login/link",
            "/login/link/password",
        ];
        let paths = paths();
        assert!(paths.len() > 80, "{}", paths.len());
        for path in &paths {
            for method in [
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::PATCH,
                Method::DELETE,
            ] {
                let at = format!("/api{path}");
                let status = anyone.call(method.clone(), &at, json!({})).await.status;
                assert_eq!(
                    status == StatusCode::UNAUTHORIZED,
                    !open.contains(&path.as_str()),
                    "{method} {at}: {status}"
                );
            }
        }
        for path in ["/api/not/there", "/ws/chat/x", "/api/", "/api"] {
            let status = anyone.get(path).await.status;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
        let page = anyone.get("/agent?id=1&x=2").await;
        assert_eq!(page.status, StatusCode::SEE_OTHER);
        assert_eq!(
            page.headers[header::LOCATION],
            "/login?next=%2Fagent%3Fid%3D1%26x%3D2"
        );
        assert_ne!(anyone.get("/login").await.status, StatusCode::SEE_OTHER);
        let part = anyone.get("/agent.txt?id=1&_rsc=x").await;
        assert_eq!(part.status, StatusCode::UNAUTHORIZED);
        assert!(part.headers.contains_key("x-lanting-login"));
        assert_eq!(
            anyone.get("/api/auth/info").await.body,
            json!({ "login": true })
        );
        let me = ada.get("/api/me").await;
        assert_eq!(me.body["signed_in"], true);
        assert_eq!(me.body["operator"], true);
        assert!(ada.get("/api/auth/info").await.body["version"].is_string());
    }

    #[tokio::test]
    async fn the_host_s_own_port_asks_for_none() {
        let (state, anyone) = fresh().await;
        on(&anyone).await;
        let host = Page {
            app: crate::management().with_state(state),
            cookie: None,
        };
        let me = host.get("/me").await;
        assert_eq!(me.status, StatusCode::OK);
        assert_eq!(me.body["operator"], true);
        assert_eq!(me.body["signed_in"], false);
    }

    #[tokio::test]
    async fn signing_in_takes_the_name_and_the_password() {
        let (state, anyone) = fresh().await;
        let early = json!({ "name": "ada", "password": PASSWORD });
        let status = anyone.call(Method::POST, "/api/login", early).await.status;
        assert_eq!(status, StatusCode::CONFLICT, "off");
        let first = on(&anyone).await;
        for (name, password) in [("ada", "a wrong long one"), ("eve", PASSWORD), ("", "")] {
            let tried = json!({ "name": name, "password": password });
            let answer = anyone.call(Method::POST, "/api/login", tried).await;
            assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
            assert_eq!(answer.body, json!({ "error": "unauthorized" }));
        }
        let right = json!({ "name": " Ada", "password": PASSWORD });
        let elsewhere = anyone
            .send(
                Method::POST,
                "/api/login",
                right.clone(),
                "https://evil.example.com",
            )
            .await;
        assert_eq!(elsewhere.status, StatusCode::FORBIDDEN);
        let answer = anyone.call(Method::POST, "/api/login", right).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        let second = anyone.kept(&answer);
        let sessions = second.get("/api/me/sessions").await.body;
        assert_eq!(sessions.as_array().unwrap().len(), 2);

        let wrong = json!({ "present": "not this one", "password": "yet another one" });
        let status = second
            .call(Method::PUT, "/api/me/password", wrong)
            .await
            .status;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let change = json!({ "present": PASSWORD, "password": "yet another one" });
        let status = second
            .call(Method::PUT, "/api/me/password", change)
            .await
            .status;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            first.get("/api/me").await.status,
            StatusCode::UNAUTHORIZED,
            "signed out"
        );
        assert_eq!(second.get("/api/me").await.status, StatusCode::OK);

        let out = second
            .call(Method::POST, "/api/login/out", Value::Null)
            .await;
        assert_eq!(out.status, StatusCode::NO_CONTENT);
        assert_eq!(second.get("/api/me").await.status, StatusCode::UNAUTHORIZED);
        // A failed one is noted without waiting for it.
        let mut actions: Vec<String> = Vec::new();
        for _ in 0..100 {
            actions = sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id")
                .fetch_all(&state.db)
                .await
                .unwrap();
            if actions.iter().any(|a| a == "login.failed") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        for action in [
            "login.turned_on",
            "login.failed",
            "login.signed_in",
            "login.password_set",
            "login.signed_out",
        ] {
            assert!(actions.iter().any(|a| a == action), "{action}: {actions:?}");
        }
        let kept: String = sqlx::query_scalar("SELECT group_concat(details) FROM audit_log")
            .fetch_one(&state.db)
            .await
            .unwrap();
        assert!(!kept.contains("one"), "no password in it: {kept}");
    }

    #[tokio::test]
    async fn guessing_is_slowed_down_and_not_for_those_signed_in_before() {
        let (_, anyone) = fresh().await;
        let ada = on(&anyone).await;
        // Signed out, on a browser of hers.
        let right = json!({ "name": "ada", "password": PASSWORD });
        let answer = anyone.call(Method::POST, "/api/login", right.clone()).await;
        let hers = anyone.kept(&answer);
        hers.call(Method::POST, "/api/login/out", Value::Null).await;
        let mut slowed = false;
        for _ in 0..12 {
            let tried = json!({ "name": "ada", "password": "a wrong long one" });
            let answer = anyone.call(Method::POST, "/api/login", tried).await;
            slowed |= answer.status == StatusCode::TOO_MANY_REQUESTS;
        }
        assert!(slowed);
        assert_eq!(ada.get("/api/me").await.status, StatusCode::OK);
        let answer = anyone.call(Method::POST, "/api/login", right.clone()).await;
        assert_eq!(answer.status, StatusCode::TOO_MANY_REQUESTS);
        let answer = hers.call(Method::POST, "/api/login", right).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        let change = json!({ "present": PASSWORD, "password": "yet another one" });
        let answer = ada.call(Method::PUT, "/api/me/password", change).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn everyone_but_the_operator_has_their_own_alone() {
        let (state, anyone) = fresh().await;
        let ada = on(&anyone).await;
        let (_, bob) = bob(&anyone, &ada).await;
        let me = bob.get("/api/me").await.body;
        assert_eq!(me["operator"], false);
        // The agent the account came with, and no other.
        let his = bob.get("/api/agents").await.body;
        assert_eq!(his.as_array().map(Vec::len), Some(1), "{his}");
        assert_eq!(
            (&his[0]["name"], &his[0]["main"]),
            (&json!("bob"), &json!(true))
        );
        let people = ada.get("/api/people").await.body;
        assert_eq!(
            people[1]["agents"],
            json!([{ "name": "bob", "main": true, "running": false }])
        );
        let refused = [
            (Method::GET, "/api/people", Value::Null),
            (Method::POST, "/api/people", json!({ "name": "eve" })),
            (Method::POST, "/api/people/x/link", Value::Null),
            (
                Method::PUT,
                "/api/people/x/disabled",
                json!({ "disabled": true }),
            ),
            (
                Method::POST,
                "/api/settings/login/off",
                json!({ "password": "another long one" }),
            ),
            (Method::POST, "/api/teams", json!({ "name": "mine" })),
            (
                Method::PUT,
                "/api/settings/dreaming",
                json!({ "every_hours": 1, "idle_minutes": 1 }),
            ),
            (
                Method::PUT,
                "/api/settings/secrets",
                json!({ "protect": false }),
            ),
            (
                Method::PUT,
                "/api/settings/workspace",
                json!({ "browse": true }),
            ),
            (
                Method::PUT,
                "/api/settings/media/video",
                json!({ "version": "", "set": null }),
            ),
            (
                Method::PUT,
                "/api/skills/rules",
                json!({ "version": "", "rules": {} }),
            ),
            (Method::DELETE, "/api/skills/dirs/x", Value::Null),
        ];
        for (method, path, body) in refused {
            let answer = bob.call(method.clone(), path, body).await;
            assert_eq!(
                answer.status,
                StatusCode::FORBIDDEN,
                "{method} {path}: {}",
                answer.body
            );
        }
        assert_eq!(bob.get("/api/llm/models").await.body["editable"], false);
        assert_eq!(ada.get("/api/llm/models").await.body["editable"], true);

        // Nor a script that runs on the host, which reaches its own port.
        let his = json!({ "name": "his", "config": {
            "policy": { "permissions": { "can_run_wake_checks": true } }
        } });
        let made = bob.call(Method::POST, "/api/agents", his).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        let jobs = format!("/api/agents/{}/cron", made.body["id"].as_str().unwrap());
        let job = |script: Value| {
            json!({
                "name": "j", "prompt": "p", "deliver": "webchat",
                "schedule": { "interval_seconds": 60 }, "wake_check": script,
            })
        };
        let made = bob.call(Method::POST, &jobs, job(json!("true"))).await;
        assert_eq!(made.status, StatusCode::FORBIDDEN, "{}", made.body);
        let made = bob.call(Method::POST, &jobs, job(Value::Null)).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);

        // An override cannot give his agents more than his policy does.
        let owner: UserId = me["id"].as_str().unwrap().parse().unwrap();
        assert!(crate::policy_resolver::clamps(&state.db, owner, false).await);
        assert!(!crate::policy_resolver::clamps(&state.db, state.bootstrap_user_id, false).await);
    }

    #[tokio::test]
    async fn who_left_is_out_at_once_and_back_with_a_new_sign_in() {
        let (_, anyone) = fresh().await;
        let ada = on(&anyone).await;
        let (id, bob) = bob(&anyone, &ada).await;
        assert_eq!(bob.get("/api/me").await.status, StatusCode::OK);
        let path = format!("/api/people/{id}/disabled");
        let status = ada
            .call(Method::PUT, &path, json!({ "disabled": true }))
            .await
            .status;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(bob.get("/api/me").await.status, StatusCode::UNAUTHORIZED);
        let right = json!({ "name": "bob", "password": "another long one" });
        let status = anyone
            .call(Method::POST, "/api/login", right.clone())
            .await
            .status;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        ada.call(Method::PUT, &path, json!({ "disabled": false }))
            .await;
        assert_eq!(bob.get("/api/me").await.status, StatusCode::UNAUTHORIZED);
        let status = anyone.call(Method::POST, "/api/login", right).await.status;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let me = ada.get("/api/me").await.body["id"].clone();
        let own = format!("/api/people/{}/disabled", me.as_str().unwrap());
        let status = ada
            .call(Method::PUT, &own, json!({ "disabled": true }))
            .await
            .status;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    /// A request through a proxy at `peer` that serves the dashboard under
    /// `prefix`, from a page at `https://lanting.example.com`.
    async fn under(
        page: &Page,
        method: Method,
        path: &str,
        prefix: &str,
        peer: [u8; 4],
        body: Value,
    ) -> Answer {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "lanting.example.com")
            .header(header::ORIGIN, "https://lanting.example.com")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-prefix", prefix);
        if let Some(cookie) = &page.cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let mut request = request.body(Body::from(body.to_string())).unwrap();
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                peer, 443,
            ))));
        let response = page.app.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        }
    }

    #[tokio::test]
    async fn under_a_path_the_session_is_the_path_s_own() {
        let (state, anyone) = fresh().await;
        let ada = on(&anyone).await;
        state.allowed_origins.store(std::sync::Arc::new(vec![
            "https://lanting.example.com".into(),
        ]));
        let local = [127, 0, 0, 1];
        let right = json!({ "name": "ada", "password": PASSWORD });
        let answer = under(&anyone, Method::POST, "/api/login", "/schen", local, right).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        let cookie = answer.headers[header::SET_COOKIE].to_str().unwrap();
        assert!(
            cookie.starts_with("__Secure-lanting_session=")
                && cookie.contains("; Path=/schen; HttpOnly; SameSite=Lax; ")
                && cookie.ends_with("; Secure"),
            "{cookie}"
        );
        let schen = anyone.kept(&answer);
        // The same path with a trailing `/`, as some proxies send it.
        let again = under(
            &anyone,
            Method::POST,
            "/api/login",
            "/schen/",
            local,
            json!({ "name": "ada", "password": PASSWORD }),
        )
        .await;
        let cookie = again.headers[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("; Path=/schen; "), "{cookie}");
        let me = under(&schen, Method::GET, "/api/me", "/schen", local, Value::Null).await;
        assert_eq!(me.status, StatusCode::OK);
        // A page elsewhere on the domain can set a cookie of the same name
        // for a longer path, which the browser sends first: neither is taken.
        let mut tossed = anyone.kept(&answer);
        tossed.cookie = tossed
            .cookie
            .map(|c| format!("__Secure-lanting_session=someone-else; {c}"));
        let me = under(
            &tossed,
            Method::GET,
            "/api/me",
            "/schen",
            local,
            Value::Null,
        )
        .await;
        assert_eq!(me.status, StatusCode::UNAUTHORIZED);
        // Neither the root's cookie is taken under the path, nor the path's
        // at the root.
        let root = under(&schen, Method::GET, "/api/me", "", local, Value::Null).await;
        assert_eq!(root.status, StatusCode::UNAUTHORIZED);
        let mut planted = anyone.kept(&answer);
        planted.cookie = planted.cookie.map(|c| c.replace("__Secure-", "__Host-"));
        let root = under(
            &planted,
            Method::GET,
            "/api/me",
            "/schen",
            local,
            Value::Null,
        )
        .await;
        assert_eq!(root.status, StatusCode::UNAUTHORIZED);
        let plain = under(&ada, Method::GET, "/api/me", "/schen", local, Value::Null).await;
        assert_eq!(plain.status, StatusCode::UNAUTHORIZED, "came over http");
        // Where nobody signed in is sent, and where they come back to.
        let page = under(
            &anyone,
            Method::GET,
            "/agent?id=1",
            "/schen",
            local,
            Value::Null,
        )
        .await;
        assert_eq!(page.status, StatusCode::SEE_OTHER);
        assert_eq!(
            page.headers[header::LOCATION],
            "/schen/login?next=%2Fagent%3Fid%3D1"
        );
        // Signing out forgets the cookie of the path.
        let out = under(
            &schen,
            Method::POST,
            "/api/login/out",
            "/schen",
            local,
            json!({}),
        )
        .await;
        assert_eq!(out.status, StatusCode::NO_CONTENT);
        let gone = out.headers[header::SET_COOKIE].to_str().unwrap();
        assert!(
            gone.starts_with("__Secure-lanting_session=; Path=/schen; "),
            "{gone}"
        );
    }

    #[tokio::test]
    async fn only_this_host_names_the_path() {
        let (state, anyone) = fresh().await;
        let _ = on(&anyone).await;
        state.allowed_origins.store(std::sync::Arc::new(vec![
            "https://lanting.example.com".into(),
        ]));
        let get = |prefix: &'static str, peer: [u8; 4]| {
            let page = Page {
                app: anyone.app.clone(),
                cookie: None,
            };
            async move { under(&page, Method::GET, "/agent", prefix, peer, Value::Null).await }
        };
        let page = get("/schen", [10, 0, 0, 1]).await;
        assert_eq!(page.headers[header::LOCATION], "/login?next=%2Fagent");
        let page = get("/schen", [127, 0, 0, 1]).await;
        assert_eq!(page.headers[header::LOCATION], "/schen/login?next=%2Fagent");
        let page = get("", [127, 0, 0, 1]).await;
        assert_eq!(page.headers[header::LOCATION], "/login?next=%2Fagent");
        // A trailing `/`, and `/` for the root, as some proxies send them.
        let page = get("/schen/", [127, 0, 0, 1]).await;
        assert_eq!(page.headers[header::LOCATION], "/schen/login?next=%2Fagent");
        let page = get("/", [127, 0, 0, 1]).await;
        assert_eq!(page.headers[header::LOCATION], "/login?next=%2Fagent");
        for prefix in [
            "schen", "//", "/schen//", "/a/b", "/a//b", "/a/../b", "/a b", "/a;b", "/\"x",
        ] {
            let page = get(prefix, [127, 0, 0, 1]).await;
            assert_eq!(page.status, StatusCode::BAD_REQUEST, "{prefix}");
        }
    }

    #[tokio::test]
    async fn behind_a_proxy_that_keeps_the_host_to_itself_the_listed_origin_signs_in() {
        let (state, anyone) = fresh().await;
        let ada = on(&anyone).await;
        let right = json!({ "name": "ada", "password": PASSWORD });
        let public = "https://lanting.example.com";
        let send = |page: &Page, path: &'static str, body: Value| {
            let page = Page {
                app: page.app.clone(),
                cookie: page.cookie.clone(),
            };
            async move { page.send(Method::POST, path, body, public).await }
        };
        let answer = send(&anyone, "/api/login", right.clone()).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "not listed");
        state
            .allowed_origins
            .store(std::sync::Arc::new(vec![format!("{public}/")]));
        let answer = send(&anyone, "/api/login", right).await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT);
        let cookie = answer.headers[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.starts_with("__Host-") && cookie.ends_with("; Secure"));
        assert_eq!(
            anyone.kept(&answer).get("/api/me").await.status,
            StatusCode::OK
        );
        let added = ada
            .call(Method::POST, "/api/people", json!({ "name": "bob" }))
            .await;
        assert_eq!(added.body["origin"], public, "where he can open it");
    }

    #[tokio::test]
    async fn a_team_takes_someone_by_the_name_they_sign_in_with() {
        let (_, anyone) = fresh().await;
        let ada = on(&anyone).await;
        let (id, _) = bob(&anyone, &ada).await;
        let team = ada
            .call(Method::POST, "/api/teams", json!({ "name": "ops" }))
            .await;
        let team = format!("/api/teams/{}", team.body["id"].as_str().unwrap());
        let roles = ada.get(&format!("{team}/roles")).await.body;
        let member = json!({ "user_id": "Bob", "role_id": roles[0]["id"] });
        let members = format!("{team}/members");
        let added = ada.call(Method::POST, &members, member).await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
        assert_eq!(added.body["user_id"], id);
        let nobody = json!({ "user_id": "eve", "role_id": roles[0]["id"] });
        let added = ada.call(Method::POST, &members, nobody).await;
        assert_eq!(added.status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn turning_it_off_takes_the_password_and_opens_the_dashboard() {
        let (_, anyone) = fresh().await;
        let ada = on(&anyone).await;
        let off = |password: &str| json!({ "password": password });
        let wrong = ada
            .call(
                Method::POST,
                "/api/settings/login/off",
                off("a wrong long one"),
            )
            .await;
        assert_eq!(wrong.status, StatusCode::FORBIDDEN);
        let right = ada
            .call(Method::POST, "/api/settings/login/off", off(PASSWORD))
            .await;
        assert_eq!(right.status, StatusCode::NO_CONTENT);
        let me = anyone.get("/api/me").await;
        assert_eq!(me.status, StatusCode::OK);
        assert_eq!(me.body["signed_in"], false);
    }

    #[tokio::test]
    async fn the_operator_alone_sets_who_reaches_someone_and_the_log_has_the_list() {
        let (state, _) = crate::auth::tests::state_with(false).await;
        let made = async |name: &str, operator: bool| {
            let id = UserId::new();
            users::create_with_id(&state.db, id, name, Some(name))
                .await
                .expect("user");
            AuthedUser {
                id,
                display_name: name.into(),
                operator,
            }
        };
        let (ada, bob, cyd) = (
            made("ada", true).await,
            made("bob", false).await,
            made("cyd", false).await,
        );
        let put = |who: &AuthedUser, allowed: Option<Vec<String>>| {
            set_reach(
                State(state.clone()),
                who.clone(),
                Path(bob.id.to_string()),
                Json(ReachPut {
                    by_list: true,
                    allowed,
                }),
            )
        };
        assert!(matches!(
            put(&cyd, Some(Vec::new())).await,
            Err(ApiError::Forbidden(_))
        ));
        assert!(matches!(
            put(&ada, Some(vec!["not an id".into()])).await,
            Err(ApiError::BadRequest(_))
        ));
        let nobody = UserId::new().to_string();
        put(&ada, Some(vec![cyd.id.to_string(), nobody.clone()]))
            .await
            .expect("set");
        // Left out, the list stays as it is.
        put(&ada, None).await.expect("set");
        let list = lanting_db::repo::person_requests::reach_list(&state.db, bob.id)
            .await
            .expect("list");
        assert_eq!((list.by_list, list.allowed), (true, vec![cyd.id]));
        let logged: Vec<String> = sqlx::query_scalar(
            "SELECT details FROM audit_log WHERE action = 'user.reach_list.updated' ORDER BY rowid",
        )
        .fetch_all(&state.db)
        .await
        .expect("audit");
        assert_eq!(logged.len(), 2);
        assert!(
            logged[0].contains(&cyd.id.to_string()) && !logged[0].contains(&nobody),
            "{}",
            logged[0]
        );
        // Lines are the operator's too.
        assert!(matches!(
            super::lines(State(state.clone()), cyd.clone()).await,
            Err(ApiError::Forbidden(_))
        ));
        let (_, Json(drawn)) = add_line(
            State(state.clone()),
            ada.clone(),
            Json(NewLineBody {
                from: cyd.id.to_string(),
                to: bob.id.to_string(),
                both_ways: false,
                reason: "the audit".into(),
                days: None,
            }),
        )
        .await
        .expect("drawn");
        let Json(all) = super::lines(State(state.clone()), ada.clone())
            .await
            .expect("lines");
        assert_eq!(all.len(), 1);
        assert!(all[0].holds && all[0].ends_at.is_some());
        let Json(seen) = person_reach(State(state.clone()), ada.clone(), Path(bob.id.to_string()))
            .await
            .expect("reach");
        // He is reached by Cyd alone, on his list, by the line.
        assert_eq!(seen.reached_by.len(), 1);
        assert_eq!(seen.reached_by[0].line.as_deref(), Some("the audit"));
        assert_eq!(seen.reached_by[0].line_by.as_deref(), Some("ada"));
        let id = drawn["id"].as_str().expect("id").to_string();
        assert!(matches!(
            keep_line(State(state.clone()), cyd.clone(), Path(id.clone())).await,
            Err(ApiError::Forbidden(_))
        ));
        keep_line(State(state.clone()), ada.clone(), Path(id.clone()))
            .await
            .expect("kept");
        remove_line(State(state.clone()), ada.clone(), Path(id.clone()))
            .await
            .expect("removed");
        assert!(matches!(
            keep_line(State(state.clone()), ada.clone(), Path(id)).await,
            Err(ApiError::NotFound)
        ));
        // The tree and the leads are the operator's.
        assert!(matches!(
            tree(State(state.clone()), cyd.clone()).await,
            Err(ApiError::Forbidden(_))
        ));
        let Json(teams) = tree(State(state.clone()), ada.clone()).await.expect("tree");
        assert!(teams.iter().all(|t| t.lead.is_none()));
        let lead = |who: &AuthedUser, team: String| {
            team_lead(
                State(state.clone()),
                who.clone(),
                Path(team),
                Json(LeadPut {
                    user: Some(bob.id.to_string()),
                }),
            )
        };
        let nowhere = lanting_core::TeamId::new().to_string();
        assert!(matches!(
            lead(&cyd, nowhere.clone()).await,
            Err(ApiError::Forbidden(_))
        ));
        assert!(matches!(lead(&ada, nowhere).await, Err(ApiError::NotFound)));
    }
}
