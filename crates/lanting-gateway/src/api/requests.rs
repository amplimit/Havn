//! `/requests`: what people asked the caller, and what they asked, through
//! their agents (issue #463).

use std::str::FromStr as _;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use lanting_core::UserId;
use lanting_db::repo::person_requests::{self as requests, Allowed, Request};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::api::ApiError;
use crate::audit;
use crate::auth::AuthedUser;

/// Longest answer someone may send, in characters.
const MAX_ANSWER_CHARS: usize = 60_000;
/// Longest question someone sends as their agent asked it on, changed.
const MAX_QUESTION_CHARS: usize = 16_000;

#[derive(Debug, Serialize)]
pub struct RequestView {
    pub id: String,
    /// The caller asked; else they were asked.
    pub mine: bool,
    /// The other person.
    pub person: String,
    pub question: String,
    /// What was sent; while it waits for the caller to say so, what their
    /// agent prepared.
    pub answer: Option<String>,
    /// `working`, `waiting`, `sent`, `refused`, `withdrawn` or `failed`. Who
    /// asked is told `open` of the first two and `unanswered` of a refusal and
    /// a failure alike.
    pub state: &'static str,
    pub asked_at: String,
    pub closed_at: Option<String>,
    /// The files with the answer, as `answer` is shown (issue #459).
    pub files: Vec<FileView>,
    /// Asked on the way: for whom it is in the end.
    pub for_person: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct FileView {
    pub id: String,
    pub name: String,
    pub bytes: i64,
    /// No longer kept: it does not go, and does not download.
    pub gone: bool,
}

impl RequestView {
    fn of(request: Request, user: &str, files: Vec<(requests::RequestFile, bool)>) -> Self {
        let mine = request.from_user_id == user;
        let state = match (request.state.as_str(), mine) {
            // What their agent asked on, for them to send (issue #459).
            ("working", true) if request.held => "held",
            ("working" | "waiting", true) => "open",
            ("refused" | "failed", true) => "unanswered",
            ("working", false) => "working",
            ("waiting", false) => "waiting",
            ("refused", false) => "refused",
            ("sent", _) => "sent",
            ("withdrawn", _) => "withdrawn",
            _ => "failed",
        };
        Self {
            id: request.id,
            mine,
            person: if mine {
                request.to_name
            } else {
                request.from_name
            },
            question: request.question,
            for_person: request.for_name.filter(|_| request.depth > 0),
            answer: request.answer.filter(|_| !mine || state == "sent"),
            files: if !mine || state == "sent" {
                files
                    .into_iter()
                    .map(|(f, gone)| FileView {
                        id: f.id,
                        name: f.name,
                        bytes: f.bytes,
                        gone,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            state,
            asked_at: request.asked_at,
            closed_at: request.closed_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct AllowedView {
    pub id: String,
    pub person: String,
    pub allowed_at: String,
}

impl From<Allowed> for AllowedView {
    fn from(allowed: Allowed) -> Self {
        Self {
            id: allowed.id,
            person: allowed.display_name,
            allowed_at: allowed.allowed_at,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RequestsView {
    pub requests: Vec<RequestView>,
    /// Whose questions the caller's agent answers without asking them.
    pub allowed: Vec<AllowedView>,
}

/// `GET /requests`: those that wait for the caller first, then the latest.
pub async fn list(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<RequestsView>, ApiError> {
    let me = user.id.to_string();
    let mut views = Vec::new();
    for request in requests::of_user(&state.db, user.id).await? {
        let mut files = Vec::new();
        for file in requests::files(&state.db, &request.id).await? {
            let gone = !kept(&state, &file).await;
            files.push((file, gone));
        }
        views.push(RequestView::of(request, &me, files));
    }
    Ok(Json(RequestsView {
        requests: views,
        allowed: requests::allowed_by(&state.db, user.id)
            .await?
            .into_iter()
            .map(AllowedView::from)
            .collect(),
    }))
}

/// `GET /requests/waiting`: how many wait for the caller.
pub async fn waiting(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let waiting = requests::waiting_for(&state.db, user.id).await?;
    Ok(Json(serde_json::json!({ "waiting": waiting })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    /// What goes to who asked, as the caller left it; absent: nothing does.
    #[serde(default)]
    pub answer: Option<String>,
    /// From now on their agent's answers to this person go at once.
    #[serde(default)]
    pub always: bool,
}

/// `POST /requests/{id}/decision`.
pub async fn decide(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<Decision>,
) -> Result<StatusCode, ApiError> {
    let answer = req.answer.as_deref().map(str::trim);
    if answer.is_some_and(str::is_empty) {
        return Err(ApiError::BadRequest("an empty answer".into()));
    }
    if answer.is_some_and(|text| text.chars().count() > MAX_ANSWER_CHARS) {
        return Err(ApiError::BadRequest(format!(
            "an answer of at most {MAX_ANSWER_CHARS} characters"
        )));
    }
    use crate::people::Decided;
    match state
        .people
        .decide(&id, user.id, answer, req.always)
        .await?
    {
        Decided::Done => Ok(StatusCode::NO_CONTENT),
        Decided::NotWaiting => Err(ApiError::Conflict(
            "this no longer waits for you: it was decided or withdrawn".into(),
        )),
        Decided::Unreachable => Err(ApiError::Conflict(
            "nothing was sent: you and they no longer reach each other (no team together, one of \
             you left, or only the people on a list reach them)"
                .into(),
        )),
    }
}

/// `GET /requests/{id}/files/{file}`: a file with an answer, as a download:
/// to who was asked, and once it is sent, to who asked.
pub async fn file(
    State(state): State<AppState>,
    user: AuthedUser,
    Path((id, file)): Path<(String, String)>,
) -> Result<axum::response::Response, ApiError> {
    let request = requests::find(&state.db, &id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let me = user.id.to_string();
    let theirs =
        request.to_user_id == me || (request.from_user_id == me && request.state == "sent");
    if !theirs {
        return Err(ApiError::NotFound);
    }
    let found = requests::files(&state.db, &id)
        .await?
        .into_iter()
        .find(|f| f.id == file)
        .ok_or(ApiError::NotFound)?;
    let agent = uuid::Uuid::parse_str(&found.agent_id)
        .map(lanting_core::AgentId::from_uuid)
        .map_err(|_| ApiError::NotFound)?;
    let outbox = crate::outbox::dir(&state.workspace_root, agent);
    let (sent, bytes) =
        tokio::task::spawn_blocking(move || crate::outbox::read(&outbox, &found.outbox_id))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?
            .ok_or_else(|| ApiError::Conflict("the file is no longer kept".into()))?;
    Ok(crate::api::files::attachment_response(&sent, bytes))
}

/// Whether `file` is still in its agent's outbox.
async fn kept(state: &AppState, file: &requests::RequestFile) -> bool {
    let Ok(agent) = uuid::Uuid::parse_str(&file.agent_id).map(lanting_core::AgentId::from_uuid)
    else {
        return false;
    };
    let outbox = crate::outbox::dir(&state.workspace_root, agent);
    let id = file.outbox_id.clone();
    tokio::task::spawn_blocking(move || crate::outbox::meta(&outbox, &id).is_some())
        .await
        .unwrap_or(false)
}

/// `DELETE /requests/{id}/files/{file}`: while the answer waits for the
/// caller, who was asked, it goes without this file.
pub async fn drop_file(
    State(state): State<AppState>,
    user: AuthedUser,
    Path((id, file)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    let asked = requests::find(&state.db, &id)
        .await?
        .is_some_and(|r| r.to_user_id == user.id.to_string());
    if !asked {
        return Err(ApiError::NotFound);
    }
    let dropped = requests::detach(&state.db, &id, &file, user.id)
        .await?
        .ok_or_else(|| {
            ApiError::Conflict("that file is not in an answer waiting for you".into())
        })?;
    if let Ok(agent) =
        uuid::Uuid::parse_str(&dropped.agent_id).map(lanting_core::AgentId::from_uuid)
    {
        let outbox = crate::outbox::dir(&state.workspace_root, agent);
        let gone = dropped.outbox_id.clone();
        let _ = tokio::task::spawn_blocking(move || crate::outbox::remove(&outbox, &gone)).await;
    }
    audit::record_user_action(
        &state.db,
        user.id,
        "person.file_dropped",
        serde_json::json!({ "request_id": id, "name": dropped.name }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub send: bool,
    /// What it asks, as the caller changed it.
    #[serde(default)]
    pub question: Option<String>,
}

/// `POST /requests/{id}/release`: the caller sends what their agent asked
/// on, as it is or changed, or does not (issue #459).
pub async fn release(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<Release>,
) -> Result<StatusCode, ApiError> {
    let question = req.question.as_deref().map(str::trim);
    if question.is_some_and(str::is_empty) {
        return Err(ApiError::BadRequest("an empty question".into()));
    }
    if question.is_some_and(|q| q.chars().count() > MAX_QUESTION_CHARS) {
        return Err(ApiError::BadRequest(format!(
            "a question of at most {MAX_QUESTION_CHARS} characters"
        )));
    }
    if state
        .people
        .release(&id, user.id, req.send, question)
        .await?
    {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::Conflict(
            "this does not wait for you to send it any more".into(),
        ))
    }
}

/// `DELETE /requests/{id}`: the caller no longer wants what they asked for.
pub async fn withdraw(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if state.people.withdraw(&id, user.id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::Conflict("it was answered already".into()))
    }
}

/// `DELETE /requests/allowed/{user}`: ask the caller again before an answer
/// goes to this person.
pub async fn disallow(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(asker): Path<String>,
) -> Result<StatusCode, ApiError> {
    let asker = UserId::from_str(&asker).map_err(|_| ApiError::NotFound)?;
    if !requests::disallow(&state.db, user.id, asker).await? {
        return Err(ApiError::NotFound);
    }
    audit::record_user_action(
        &state.db,
        user.id,
        "person.asks_again",
        serde_json::json!({ "person": asker.to_string() }),
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(state: &str) -> Request {
        Request {
            id: "r".into(),
            from_user_id: "ada".into(),
            from_agent_id: Some("a".into()),
            from_channel: None,
            from_chat: None,
            to_user_id: "bob".into(),
            to_agent_id: Some("b".into()),
            question: "how many?".into(),
            answer: Some("42".into()),
            state: state.into(),
            asked_at: "now".into(),
            closed_at: None,
            from_name: "Ada".into(),
            to_name: "Bob".into(),
            parent_id: None,
            root_id: None,
            depth: 0,
            for_name: None,
            held: false,
            handed: false,
        }
    }

    #[test]
    fn who_asked_sees_what_was_sent_and_not_what_was_kept_back() {
        for (state, told) in [
            ("working", "open"),
            ("waiting", "open"),
            ("refused", "unanswered"),
            ("failed", "unanswered"),
            ("withdrawn", "withdrawn"),
        ] {
            let seen = RequestView::of(request(state), "ada", Vec::new());
            assert_eq!((seen.state, seen.answer), (told, None));
            assert_eq!(seen.person, "Bob");
            let his = RequestView::of(request(state), "bob", Vec::new());
            assert_eq!((his.state, his.person.as_str()), (state, "Ada"));
            assert_eq!(his.answer.as_deref(), Some("42"));
        }
        let sent = RequestView::of(request("sent"), "ada", Vec::new());
        assert_eq!(sent.answer.as_deref(), Some("42"));
    }

    #[tokio::test]
    async fn a_file_with_an_answer_is_the_asked_ones_and_after_sending_the_askers() {
        use lanting_db::repo::{agents, users};
        let (state, _) = crate::auth::tests::state_with(false).await;
        let made = async |name: &str| {
            let id = UserId::new();
            users::create_with_id(&state.db, id, name, Some(name))
                .await
                .expect("user");
            let agent = agents::create(
                &state.db,
                agents::NewAgent {
                    owner_id: id,
                    team_id: None,
                    name: "main",
                    config: serde_json::json!({}),
                },
            )
            .await
            .expect("agent")
            .id;
            (
                AuthedUser {
                    id,
                    display_name: name.into(),
                    operator: false,
                },
                agent,
            )
        };
        let ((ada, hers), (bob, his), (cyd, _)) =
            (made("ada").await, made("bob").await, made("cyd").await);
        let id = requests::open(
            &state.db,
            requests::NewRequest {
                from_user: ada.id,
                from_agent: hers,
                from_channel: None,
                from_chat: None,
                to_user: bob.id,
                to_agent: his,
                question: "the sheet",
                chain: None,
            },
            5,
        )
        .await
        .expect("db")
        .expect("opened");
        let file = requests::attach(&state.db, &id, his, "not-in-the-outbox", "s.csv", 9, 5)
            .await
            .expect("db")
            .expect("attached");
        let get = |who: &AuthedUser| {
            super::file(
                State(state.clone()),
                who.clone(),
                Path((id.clone(), file.clone())),
            )
        };
        assert!(
            matches!(get(&cyd).await, Err(ApiError::NotFound)),
            "not theirs"
        );
        assert!(
            matches!(get(&ada).await, Err(ApiError::NotFound)),
            "not before it is sent"
        );
        // His: here, though no longer kept.
        assert!(matches!(get(&bob).await, Err(ApiError::Conflict(_))));
        requests::set_waiting(&state.db, &id, "here")
            .await
            .expect("db");
        let drop_it = |who: &AuthedUser| {
            drop_file(
                State(state.clone()),
                who.clone(),
                Path((id.clone(), file.clone())),
            )
        };
        assert!(drop_it(&ada).await.is_err(), "his to drop");
        let Json(listed) = list(State(state.clone()), bob.clone()).await.expect("list");
        assert!(listed.requests[0].files[0].gone);
        drop_it(&bob).await.expect("dropped");
        assert!(
            requests::files(&state.db, &id)
                .await
                .expect("db")
                .is_empty()
        );
        requests::close(&state.db, &id, requests::End::Sent, Some("here"))
            .await
            .expect("db");
        let Json(hers_now) = list(State(state.clone()), ada.clone()).await.expect("list");
        assert_eq!(hers_now.requests[0].state, "sent");
    }
}
