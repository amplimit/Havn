//! `/tasks`: what the caller handed people of their teams, what they were
//! handed, and their own list (issue #465), while the operator has tasks on.

use std::str::FromStr as _;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use lanting_core::UserId;
use lanting_db::repo::person_requests;
use lanting_db::repo::tasks::{self, Answer, Change, Event, NewTask, Task};
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::api::ApiError;
use crate::audit;
use crate::auth::AuthedUser;

pub const MAX_TEXT_CHARS: usize = 4000;
use crate::tasks::MAX_WHY_CHARS;
/// People one task is sent to at once, at most.
const MAX_PEOPLE: usize = 50;
const FEWEST_MINUTES: i64 = 5;
const MOST_MINUTES: i64 = 7 * 24 * 60;
const REMINDERS: std::ops::RangeInclusive<i64> = 1..=20;
const DEFAULT_REMINDERS: i64 = 8;
const MOST_DAYS_AHEAD: i64 = 3650;

fn on(state: &AppState) -> Result<(), ApiError> {
    if state.tasks_enabled.load(Ordering::Relaxed) {
        Ok(())
    } else {
        Err(ApiError::Forbidden(
            "tasks are turned off on this gateway; its operator turns them on in its settings"
                .into(),
        ))
    }
}

#[derive(Debug, Serialize)]
pub struct EventView {
    pub at: String,
    /// Who; `None` for the gateway.
    pub by: Option<String>,
    pub kind: String,
    pub reached: Option<bool>,
    pub text: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct TaskView {
    pub id: String,
    pub batch_id: String,
    /// Sent by the caller (their own list too).
    pub mine: bool,
    /// For the caller (their own list too).
    pub for_me: bool,
    pub from: String,
    pub to: String,
    pub text: String,
    pub drafted_by: String,
    /// `task`, or `notice` (issue #468).
    pub kind: String,
    pub due_at: Option<String>,
    pub remind_minutes: Option<i64>,
    pub remind_most: i64,
    pub reminded: i64,
    pub state: String,
    pub sent_at: Option<String>,
    pub closed_at: Option<String>,
    pub events: Vec<EventView>,
    /// A draft the caller's agent wrote that wants confirming again on
    /// sending: written over a day ago, or due already.
    pub stale: bool,
    /// The answer with words the caller's agent drafted for it, waiting.
    pub answer_draft: Option<AnswerDraftView>,
}

#[derive(Debug, Serialize)]
pub struct AnswerDraftView {
    pub id: String,
    pub answer: String,
    pub text: String,
}

impl TaskView {
    fn of(
        task: Task,
        me: &str,
        events: Vec<EventView>,
        answer_draft: Option<AnswerDraftView>,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            stale: task.state == "draft" && tasks::stale(&task, now),
            answer_draft,
            mine: task.from_user_id == me,
            for_me: task.to_user_id == me,
            id: task.id,
            batch_id: task.batch_id,
            from: task.from_name,
            to: task.to_name,
            text: task.text,
            drafted_by: task.drafted_by,
            kind: task.kind,
            due_at: task.due_at,
            remind_minutes: task.remind_minutes,
            remind_most: task.remind_most,
            reminded: task.reminded,
            state: task.state,
            sent_at: task.sent_at,
            closed_at: task.closed_at,
            events,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub teams: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct TasksView {
    pub enabled: bool,
    pub tasks: Vec<TaskView>,
    /// Whom the caller can hand a task: the people of their teams.
    pub people: Vec<Person>,
}

/// `GET /tasks`.
pub async fn list(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<TasksView>, ApiError> {
    if on(&state).is_err() {
        return Ok(Json(TasksView {
            enabled: false,
            tasks: Vec::new(),
            people: Vec::new(),
        }));
    }
    let me = user.id.to_string();
    let found = tasks::of_user(&state.db, user.id).await?;
    let ids: Vec<String> = found.iter().map(|t| t.id.clone()).collect();
    let mut events = tasks::events(&state.db, &ids).await?;
    let mut drafted = tasks::answer_drafts(&state.db, user.id).await?;
    let now = Utc::now();
    let mut views = Vec::with_capacity(found.len());
    for task in found {
        let (its, rest): (Vec<Event>, Vec<Event>) =
            events.into_iter().partition(|e| e.task_id == task.id);
        events = rest;
        let its = its
            .into_iter()
            .map(|e| EventView {
                at: e.at,
                by: e.by_name,
                kind: e.kind,
                reached: e.reached,
                text: e.text,
            })
            .collect();
        let answer_draft = drafted
            .iter()
            .position(|d| d.task_id == task.id && task.is_open())
            .map(|at| drafted.swap_remove(at))
            .map(|d| AnswerDraftView {
                id: d.id,
                answer: d.answer,
                text: d.text,
            });
        views.push(TaskView::of(task, &me, its, answer_draft, now));
    }
    let people = person_requests::reachable(&state.db, user.id)
        .await?
        .into_iter()
        .map(|(c, _)| Person {
            id: c.id.to_string(),
            name: c.display_name,
            teams: c.teams,
        })
        .collect();
    Ok(Json(TasksView {
        enabled: true,
        tasks: views,
        people,
    }))
}

/// `GET /tasks/waiting`: how many tasks wait for the caller's answer, and
/// whether there are tasks at all.
pub async fn waiting(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<serde_json::Value>, ApiError> {
    let enabled = on(&state).is_ok();
    let waiting = if enabled {
        tasks::waiting_for(&state.db, user.id).await?
    } else {
        0
    };
    Ok(Json(
        serde_json::json!({ "enabled": enabled, "waiting": waiting }),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTaskBody {
    /// The ids of whom it is for; the caller's own for their own list.
    pub to: Vec<String>,
    pub text: String,
    #[serde(default)]
    pub due_at: Option<DateTime<Utc>>,
    /// Minutes between reminders; none, none.
    #[serde(default)]
    pub remind_minutes: Option<i64>,
    #[serde(default)]
    pub remind_most: Option<i64>,
    /// `task` (the default), or `notice`: one-way, for others, without a
    /// due time or reminders.
    #[serde(default)]
    pub kind: Option<String>,
}

/// `POST /tasks`: what the caller wrote, sent: one task for each person.
pub async fn send(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(req): Json<NewTaskBody>,
) -> Result<(StatusCode, Json<serde_json::Value>), ApiError> {
    on(&state)?;
    let notice = match req.kind.as_deref().unwrap_or("task") {
        "task" => false,
        "notice" => true,
        _ => return Err(ApiError::BadRequest("kind: task or notice".into())),
    };
    if notice && (req.due_at.is_some() || req.remind_minutes.is_some()) {
        return Err(ApiError::BadRequest(
            "a notice has no due time and no reminders".into(),
        ));
    }
    let text = req.text.trim();
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return Err(ApiError::BadRequest(format!(
            "what to do, in 1 to {MAX_TEXT_CHARS} characters"
        )));
    }
    if req.to.is_empty() || req.to.len() > MAX_PEOPLE {
        return Err(ApiError::BadRequest(format!(
            "1 to {MAX_PEOPLE} people it is for"
        )));
    }
    if req
        .remind_minutes
        .is_some_and(|m| !(FEWEST_MINUTES..=MOST_MINUTES).contains(&m))
    {
        return Err(ApiError::BadRequest(format!(
            "reminders at least every {FEWEST_MINUTES} minutes, and at most a week apart"
        )));
    }
    let now = Utc::now();
    if req
        .due_at
        .is_some_and(|due| due <= now || due > now + chrono::Duration::days(MOST_DAYS_AHEAD))
    {
        return Err(ApiError::BadRequest(
            "a due time ahead, within ten years".into(),
        ));
    }
    let most = req.remind_most.unwrap_or(DEFAULT_REMINDERS);
    if !REMINDERS.contains(&most) {
        return Err(ApiError::BadRequest(format!(
            "{} to {} reminders",
            REMINDERS.start(),
            REMINDERS.end()
        )));
    }
    let mut to = Vec::new();
    for id in &req.to {
        // Someone the caller cannot reach is as someone who is not there.
        let person = UserId::from_str(id).map_err(|_| ApiError::NotFound)?;
        if !crate::tasks::reach(&state.db, user.id, person).await? {
            return Err(ApiError::NotFound);
        }
        if !to.contains(&person) {
            to.push(person);
        }
    }
    if notice && to.contains(&user.id) {
        return Err(ApiError::BadRequest(
            "a notice is for others, not for oneself".into(),
        ));
    }
    let ids = tasks::send(
        &state.db,
        NewTask {
            from_user: user.id,
            to_users: &to,
            agent: None,
            text,
            due_at: req.due_at,
            remind_minutes: req.remind_minutes,
            remind_most: most,
            notice,
        },
        now,
    )
    .await?;
    audit::record_user_action(
        &state.db,
        user.id,
        &crate::tasks::action(notice, "sent"),
        serde_json::json!({ "tasks": ids, "people": to.len() }),
    )
    .await;
    Ok((StatusCode::CREATED, Json(serde_json::json!({ "ids": ids }))))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerBody {
    /// `acknowledged`, `done` or `stuck`.
    pub answer: String,
    /// Why it is stuck, or a word with it.
    #[serde(default)]
    pub text: Option<String>,
}

/// `POST /tasks/{id}/answer`: the person it is for answers it.
pub async fn answer(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
    Json(req): Json<AnswerBody>,
) -> Result<StatusCode, ApiError> {
    on(&state)?;
    let answer = match req.answer.as_str() {
        "acknowledged" => Answer::Acknowledged,
        "done" => Answer::Done,
        "stuck" => Answer::Stuck,
        _ => return Err(ApiError::BadRequest("acknowledged, done or stuck".into())),
    };
    let text = req.text.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if text.is_some_and(|t| t.chars().count() > MAX_WHY_CHARS) {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_WHY_CHARS} characters"
        )));
    }
    let notice = tasks::find(&state.db, &id)
        .await?
        .is_some_and(|task| task.is_notice());
    if notice && answer != Answer::Done {
        return Err(ApiError::BadRequest(
            "a notice is answered done alone, which says it was read".into(),
        ));
    }
    if answer == Answer::Stuck && text.is_none() {
        return Err(ApiError::BadRequest("say why it is stuck".into()));
    }
    if tasks::answer(&state.db, &id, user.id, answer, text, false, Utc::now()).await? {
        audit::record_user_action(
            &state.db,
            user.id,
            &crate::tasks::action(notice, "answered"),
            serde_json::json!({ "task": id, "answer": answer.as_str() }),
        )
        .await;
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::Conflict(
            "this task is not yours to answer now: it was answered or withdrawn".into(),
        ))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendDraftBody {
    /// Send it though it wants confirming again.
    #[serde(default)]
    pub again: bool,
}

/// `POST /tasks/drafts/{batch}/send`: the caller sends what their agent
/// drafted: `{"sent": ids}`, or `{"stale": "due" | "old"}` when it wants
/// confirming again with `again`.
pub async fn send_draft(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(batch): Path<String>,
    Json(req): Json<SendDraftBody>,
) -> Result<Json<serde_json::Value>, ApiError> {
    on(&state)?;
    let drafted = crate::tasks::send_drafts(&state.db, user.id, &batch, req.again, Utc::now())
        .await
        .map_err(|e| ApiError::Internal(format!("{e:#}")))?;
    match drafted {
        // The audit log has it from sending.
        crate::tasks::Drafted::Sent(ids, _) => Ok(Json(serde_json::json!({ "sent": ids }))),
        crate::tasks::Drafted::Stale(due_passed) => Ok(Json(
            serde_json::json!({ "stale": if due_passed { "due" } else { "old" } }),
        )),
        crate::tasks::Drafted::Gone => Err(ApiError::Conflict(
            "that draft was sent or dropped already, or a later one took its place".into(),
        )),
        crate::tasks::Drafted::Unreachable(name) => Err(ApiError::Conflict(format!(
            "nothing was sent: {name} can no longer be handed tasks by you"
        ))),
    }
}

/// `POST /tasks/drafts/{batch}/drop`: the caller does not send it.
pub async fn drop_draft(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(batch): Path<String>,
) -> Result<StatusCode, ApiError> {
    on(&state)?;
    if tasks::drop_drafts(&state.db, &batch, user.id).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::Conflict("that draft is gone already".into()))
    }
}

async fn decided(
    state: &AppState,
    user: &AuthedUser,
    id: &str,
    send: bool,
) -> Result<StatusCode, ApiError> {
    on(state)?;
    if crate::tasks::decide(&state.db, user.id, id, send).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::Conflict(
            "that answer is gone, or the task was answered meanwhile".into(),
        ))
    }
}

/// `POST /tasks/answer-drafts/{id}/send`: the caller sends the answer their
/// agent drafted, words and all.
pub async fn send_answer_draft(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    decided(&state, &user, &id, true).await
}

/// `POST /tasks/answer-drafts/{id}/drop`: the caller does not send it.
pub async fn drop_answer_draft(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    decided(&state, &user, &id, false).await
}

async fn changed(
    state: &AppState,
    user: &AuthedUser,
    id: &str,
    change: Change,
    action: &str,
) -> Result<StatusCode, ApiError> {
    on(state)?;
    if tasks::change(&state.db, id, user.id, change, Utc::now()).await? {
        audit::record_user_action(
            &state.db,
            user.id,
            action,
            serde_json::json!({ "task": id }),
        )
        .await;
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::Conflict(
            "that does not apply to this task now".into(),
        ))
    }
}

/// `POST /tasks/{id}/withdraw`: who sent it no longer wants it.
pub async fn withdraw(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    changed(&state, &user, &id, Change::Withdraw, "task.withdrawn").await
}

/// `POST /tasks/{id}/reopen`: what was stuck or done is open again.
pub async fn reopen(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    changed(&state, &user, &id, Change::Reopen, "task.reopened").await
}

/// `POST /tasks/{id}/remind`: its reminders from the start, now.
pub async fn remind(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    changed(
        &state,
        &user,
        &id,
        Change::RemindAgain,
        "task.reminded_again",
    )
    .await
}

#[derive(Debug, Serialize)]
pub struct SwitchView {
    pub enabled: bool,
    /// The caller may change it: the operator, not with `trust_header`.
    pub editable: bool,
}

/// `GET /settings/tasks`.
pub async fn switch_get(State(state): State<AppState>, user: AuthedUser) -> Json<SwitchView> {
    Json(SwitchView {
        enabled: state.tasks_enabled.load(Ordering::Relaxed),
        editable: user.operator,
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchPut {
    pub enabled: bool,
}

/// `PUT /settings/tasks`: turn tasks on or off for the gateway, written to
/// config.toml. Off, they are kept, and nobody is reminded.
pub async fn switch_put(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(req): Json<SwitchPut>,
) -> Result<Json<SwitchView>, ApiError> {
    user.must_operate("turning tasks on or off")?;
    {
        let _writing = state.models_write.lock().await;
        let path = state.config_path.clone();
        tokio::task::spawn_blocking(move || {
            crate::config::write_switch(&path, "tasks", "enabled", req.enabled)
        })
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("{e:#}")))?;
        state.tasks_enabled.store(req.enabled, Ordering::Relaxed);
    }
    audit::record_user_action(
        &state.db,
        user.id,
        "tasks.switched",
        serde_json::json!({ "enabled": req.enabled }),
    )
    .await;
    Ok(switch_get(State(state), user).await)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use lanting_db::repo::{roles, team_memberships, teams, users};

    async fn person(state: &AppState, name: &str) -> AuthedUser {
        let id = UserId::new();
        users::create_with_id(&state.db, id, name, Some(name))
            .await
            .expect("user");
        AuthedUser {
            id,
            display_name: name.into(),
            operator: false,
        }
    }

    async fn team(state: &AppState, people: &[&AuthedUser]) {
        let team = teams::create(&state.db, teams::NewTeam { name: "sales" })
            .await
            .expect("team");
        let role = roles::create(
            &state.db,
            roles::NewRole {
                team_id: Some(team.id),
                name: "member",
                policy: &lanting_core::Policy::default(),
            },
        )
        .await
        .expect("role");
        for p in people {
            team_memberships::add(&state.db, p.id, team.id, role.id)
                .await
                .expect("member");
        }
    }

    fn body(to: &[&AuthedUser]) -> Json<NewTaskBody> {
        Json(NewTaskBody {
            to: to.iter().map(|p| p.id.to_string()).collect(),
            text: "the weekly report".into(),
            due_at: None,
            remind_minutes: Some(15),
            remind_most: None,
            kind: None,
        })
    }

    async fn ids(
        state: &AppState,
        user: &AuthedUser,
        to: &[&AuthedUser],
    ) -> Result<Vec<String>, ApiError> {
        let (_, Json(sent)) = send(State(state.clone()), user.clone(), body(to)).await?;
        Ok(sent["ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap().to_string())
            .collect())
    }

    #[tokio::test]
    async fn a_task_goes_to_the_people_of_ones_teams_and_is_theirs_to_answer() {
        let (state, _) = crate::auth::tests::state_with(false).await;
        let (ada, bob, cem, dan) = (
            person(&state, "ada").await,
            person(&state, "bob").await,
            person(&state, "cem").await,
            person(&state, "dan").await,
        );
        team(&state, &[&ada, &bob, &cem]).await;
        // Dan is in no team of hers: as someone who is not there.
        assert!(matches!(
            ids(&state, &ada, &[&bob, &dan]).await,
            Err(ApiError::NotFound)
        ));
        let sent = ids(&state, &ada, &[&bob, &cem]).await.expect("sent");
        assert_eq!(sent.len(), 2);
        let mut past = body(&[&bob]);
        past.due_at = Some(Utc::now() - chrono::Duration::hours(1));
        assert!(matches!(
            send(State(state.clone()), ada.clone(), past).await,
            Err(ApiError::BadRequest(_))
        ));
        let own = ids(&state, &dan, &[&dan]).await.expect("his own list");
        assert_eq!(own.len(), 1);
        let Json(bobs) = list(State(state.clone()), bob.clone()).await.expect("list");
        assert_eq!(bobs.tasks.len(), 1);
        assert!(bobs.tasks[0].for_me && !bobs.tasks[0].mine);
        assert_eq!(bobs.tasks[0].from, "ada");
        let Json(dans) = list(State(state.clone()), dan.clone()).await.expect("list");
        assert_eq!(dans.tasks.len(), 1, "his own alone");
        assert!(dans.people.is_empty());

        let answer_it = |who: &AuthedUser, id: &str, what: &str, text: Option<&str>| {
            answer(
                State(state.clone()),
                who.clone(),
                Path(id.to_string()),
                Json(AnswerBody {
                    answer: what.into(),
                    text: text.map(str::to_string),
                }),
            )
        };
        assert!(matches!(
            answer_it(&cem, &sent[0], "done", None).await,
            Err(ApiError::Conflict(_))
        ));
        assert!(matches!(
            answer_it(&bob, &sent[0], "stuck", None).await,
            Err(ApiError::BadRequest(_))
        ));
        answer_it(&bob, &sent[0], "acknowledged", None)
            .await
            .expect("on it");
        answer_it(&bob, &sent[0], "stuck", Some("no data"))
            .await
            .expect("stuck");
        // Only she reopens or withdraws it.
        assert!(
            reopen(State(state.clone()), bob.clone(), Path(sent[0].clone()))
                .await
                .is_err()
        );
        reopen(State(state.clone()), ada.clone(), Path(sent[0].clone()))
            .await
            .expect("reopened");
        withdraw(State(state.clone()), ada.clone(), Path(sent[1].clone()))
            .await
            .expect("withdrawn");
        let Json(hers) = list(State(state.clone()), ada.clone()).await.expect("list");
        let states: Vec<&str> = hers.tasks.iter().map(|t| t.state.as_str()).collect();
        assert_eq!(states.iter().filter(|s| **s == "open").count(), 1);
        assert!(states.contains(&"withdrawn"));
    }

    #[tokio::test]
    async fn a_draft_is_sent_from_the_page_and_a_stale_one_is_confirmed_again() {
        let (state, _) = crate::auth::tests::state_with(false).await;
        let (ada, bob) = (person(&state, "ada").await, person(&state, "bob").await);
        team(&state, &[&ada, &bob]).await;
        let batch = tasks::draft(
            &state.db,
            NewTask {
                from_user: ada.id,
                to_users: &[bob.id],
                agent: None,
                text: "the weekly report",
                due_at: None,
                remind_minutes: Some(15),
                remind_most: 8,
                notice: false,
            },
            None,
            Utc::now() - chrono::Duration::days(2),
        )
        .await
        .expect("drafted");
        let Json(hers) = list(State(state.clone()), ada.clone()).await.expect("list");
        assert!(hers.tasks[0].state == "draft" && hers.tasks[0].stale);
        let Json(bobs) = list(State(state.clone()), bob.clone()).await.expect("list");
        assert!(bobs.tasks.is_empty(), "he sees no draft");
        let sending = |who: &AuthedUser, again: bool| {
            send_draft(
                State(state.clone()),
                who.clone(),
                Path(batch.clone()),
                Json(SendDraftBody { again }),
            )
        };
        let Json(asked) = sending(&ada, false).await.expect("asked");
        assert_eq!(asked["stale"], "old");
        assert!(matches!(
            sending(&bob, true).await,
            Err(ApiError::Conflict(_))
        ));
        let Json(sent) = sending(&ada, true).await.expect("sent");
        let id = sent["sent"][0].as_str().expect("an id").to_string();
        assert!(matches!(
            sending(&ada, true).await,
            Err(ApiError::Conflict(_))
        ));

        // His agent drafts an answer with words; he sends it from the page.
        let drafted =
            tasks::draft_answer(&state.db, &id, bob.id, Answer::Done, "sent it", Utc::now())
                .await
                .expect("drafted");
        let Json(his) = list(State(state.clone()), bob.clone()).await.expect("list");
        assert_eq!(
            his.tasks[0].answer_draft.as_ref().map(|d| d.text.as_str()),
            Some("sent it")
        );
        assert!(matches!(
            send_answer_draft(State(state.clone()), ada.clone(), Path(drafted.clone())).await,
            Err(ApiError::Conflict(_))
        ));
        send_answer_draft(State(state.clone()), bob.clone(), Path(drafted.clone()))
            .await
            .expect("sent");
        assert!(matches!(
            drop_answer_draft(State(state.clone()), bob.clone(), Path(drafted)).await,
            Err(ApiError::Conflict(_))
        ));
        let Json(his) = list(State(state.clone()), bob.clone()).await.expect("list");
        assert_eq!(his.tasks[0].state, "done");
        assert!(his.tasks[0].answer_draft.is_none());
        assert_eq!(
            his.tasks[0].events.last().and_then(|e| e.text.as_deref()),
            Some("sent it")
        );
    }

    #[tokio::test]
    async fn a_notice_goes_to_others_without_reminders_and_is_kept_with_its_trail() {
        let (state, _) = crate::auth::tests::state_with(false).await;
        let (ada, bob) = (person(&state, "ada").await, person(&state, "bob").await);
        team(&state, &[&ada, &bob]).await;
        let notice = |to: &[&AuthedUser], reminded: bool| {
            let mut it = body(to);
            it.0.text = "the meeting moves to ten".into();
            it.0.kind = Some("notice".into());
            if !reminded {
                it.0.remind_minutes = None;
            }
            send(State(state.clone()), ada.clone(), it)
        };
        assert!(matches!(
            notice(&[&bob], true).await,
            Err(ApiError::BadRequest(_))
        ));
        assert!(matches!(
            notice(&[&ada], false).await,
            Err(ApiError::BadRequest(_))
        ));
        let mut to_herself = body(&[]);
        to_herself.0.to = vec![ada.id.to_string().to_uppercase()];
        to_herself.0.kind = Some("notice".into());
        to_herself.0.remind_minutes = None;
        assert!(
            matches!(
                send(State(state.clone()), ada.clone(), to_herself).await,
                Err(ApiError::BadRequest(_))
            ),
            "however her id is written"
        );
        let (_, Json(sent)) = notice(&[&bob], false).await.expect("sent");
        let id = sent["ids"][0].as_str().expect("an id").to_string();
        let Json(his) = list(State(state.clone()), bob.clone()).await.expect("list");
        assert_eq!(
            (his.tasks[0].kind.as_str(), his.tasks[0].state.as_str()),
            ("notice", "open")
        );
        let answer_it = |what: &str| {
            answer(
                State(state.clone()),
                bob.clone(),
                Path(id.clone()),
                Json(AnswerBody {
                    answer: what.into(),
                    text: None,
                }),
            )
        };
        assert!(matches!(
            answer_it("acknowledged").await,
            Err(ApiError::BadRequest(_))
        ));
        answer_it("done").await.expect("got it");
        assert!(
            withdraw(State(state.clone()), ada.clone(), Path(id.clone()))
                .await
                .is_err(),
            "sent, it stays"
        );
        let actions: Vec<String> = sqlx::query_scalar(
            "SELECT action FROM audit_log WHERE action LIKE 'notice.%' ORDER BY rowid",
        )
        .fetch_all(&state.db)
        .await
        .expect("audit");
        assert_eq!(actions, ["notice.sent", "notice.received"]);
    }

    #[tokio::test]
    async fn off_there_are_no_tasks_and_they_are_kept() {
        let (state, _) = crate::auth::tests::state_with(false).await;
        let ada = person(&state, "ada").await;
        ids(&state, &ada, &[&ada]).await.expect("noted");
        state.tasks_enabled.store(false, Ordering::Relaxed);
        assert!(matches!(
            ids(&state, &ada, &[&ada]).await,
            Err(ApiError::Forbidden(_))
        ));
        let Json(off) = list(State(state.clone()), ada.clone()).await.expect("list");
        assert!(!off.enabled && off.tasks.is_empty());
        assert!(
            switch_put(
                State(state.clone()),
                ada.clone(),
                Json(SwitchPut { enabled: true })
            )
            .await
            .is_err(),
            "the operator's"
        );
        state.tasks_enabled.store(true, Ordering::Relaxed);
        let Json(on) = list(State(state.clone()), ada).await.expect("list");
        assert_eq!(on.tasks.len(), 1, "kept");
    }
}
