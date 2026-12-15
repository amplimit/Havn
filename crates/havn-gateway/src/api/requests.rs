//! `/requests`: what people asked the caller, and what they asked, through
//! their agents (issue #463).

use std::str::FromStr as _;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use havn_core::UserId;
use havn_db::repo::person_requests::{self as requests, Allowed, Request};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::api::ApiError;
use crate::audit;
use crate::auth::AuthedUser;

/// Longest answer someone may send, in characters.
const MAX_ANSWER_CHARS: usize = 60_000;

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
}

impl RequestView {
    fn of(request: Request, user: &str) -> Self {
        let mine = request.from_user_id == user;
        let state = match (request.state.as_str(), mine) {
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
            answer: request.answer.filter(|_| !mine || state == "sent"),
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
    Ok(Json(RequestsView {
        requests: requests::of_user(&state.db, user.id)
            .await?
            .into_iter()
            .map(|request| RequestView::of(request, &me))
            .collect(),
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
            let seen = RequestView::of(request(state), "ada");
            assert_eq!((seen.state, seen.answer), (told, None));
            assert_eq!(seen.person, "Bob");
            let his = RequestView::of(request(state), "bob");
            assert_eq!((his.state, his.person.as_str()), (state, "Ada"));
            assert_eq!(his.answer.as_deref(), Some("42"));
        }
        let sent = RequestView::of(request("sent"), "ada");
        assert_eq!(sent.answer.as_deref(), Some("42"));
    }
}
