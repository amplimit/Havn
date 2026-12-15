//! Tasks one hands to people of one's team (issue #465): who can be handed
//! one, and the reminders, timed by the gateway with no model, sent in the
//! chat apps a person linked to their main agent, with buttons to answer.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use havn_core::{Button, Language, UserId};
use havn_db::repo::person_requests;
use havn_db::repo::tasks::{self, Answer, Due, Task};
use sqlx::SqlitePool;
use tracing::{info, warn};

use crate::agent_socket::AgentSocketCtx;

/// How often the reminders due are looked for.
const LOOK_EVERY: Duration = Duration::from_secs(20);
/// How often the tasks closed long ago are let go of.
const FORGET_EVERY: Duration = Duration::from_secs(60 * 60);
/// Reminders sent in one look, at most; the rest wait for the next.
const MOST_AT_ONCE: i64 = 200;
/// Characters of what someone says with an answer, at most.
pub const MAX_WHY_CHARS: usize = 1000;
/// Characters of a task shown in a reminder.
const SHOWN_CHARS: usize = 1500;

/// Whether `asked` can be handed a task by `asker`: they are one person, or
/// in a team together, and neither left.
pub async fn reach(db: &SqlitePool, asker: UserId, asked: UserId) -> havn_db::Result<bool> {
    if asker == asked {
        let left: Option<bool> =
            sqlx::query_scalar("SELECT disabled_at IS NOT NULL FROM users WHERE id = ?1")
                .bind(asker.to_string())
                .fetch_optional(db)
                .await?;
        return Ok(left == Some(false));
    }
    let knows = async |one: UserId, other: UserId| -> havn_db::Result<bool> {
        Ok(person_requests::teammates(db, one)
            .await?
            .iter()
            .any(|(c, _)| c.id == other))
    };
    Ok(knows(asker, asked).await? && knows(asked, asker).await?)
}

/// Look for the reminders due, while `enabled`, until the gateway stops. When
/// it is turned on again, what fell due while off goes once each, in its own
/// time from then.
pub async fn remind(ctx: AgentSocketCtx, enabled: Arc<AtomicBool>) {
    let mut was_on = enabled.load(Ordering::Relaxed);
    let mut forgot: Option<std::time::Instant> = None;
    loop {
        tokio::time::sleep(LOOK_EVERY).await;
        let on = enabled.load(Ordering::Relaxed);
        if !on {
            was_on = false;
            continue;
        }
        let now = Utc::now();
        if !was_on {
            match tasks::reschedule(&ctx.db, now).await {
                Ok(n) => info!(n, "tasks turned on again: their reminders go on from now"),
                Err(e) => warn!(error = %e, "could not move the reminders on"),
            }
            was_on = true;
            continue;
        }
        if forgot.is_none_or(|at| at.elapsed() >= FORGET_EVERY) {
            forgot = Some(std::time::Instant::now());
            if let Err(e) = tasks::forget_closed(&ctx.db, now).await {
                warn!(error = %e, "could not let go of old tasks");
            }
        }
        let due = match tasks::due(&ctx.db, now, MOST_AT_ONCE).await {
            Ok(due) => due,
            Err(e) => {
                warn!(error = %e, "could not read the reminders due");
                continue;
            }
        };
        for task in due {
            remind_one(&ctx, &task, now).await;
        }
    }
}

pub(crate) async fn remind_one(ctx: &AgentSocketCtx, task: &Task, now: DateTime<Utc>) {
    let (Ok(from), Ok(to)) = (user_of(&task.from_user_id), user_of(&task.to_user_id)) else {
        return;
    };
    // Someone who left, or who is in no team with the other any more, is not
    // reminded; who sent it sees why. When it cannot be told, the next look
    // tries again.
    match reach(&ctx.db, from, to).await {
        Ok(true) => {}
        Ok(false) => {
            if let Err(e) = tasks::stop_reminding(&ctx.db, &task.id, now).await {
                warn!(task_id = %task.id, error = %e, "could not stop a task's reminders");
            }
            return;
        }
        Err(e) => {
            warn!(task_id = %task.id, error = %e, "could not tell whether a task's people still reach each other");
            return;
        }
    }
    let due = match tasks::take_due(&ctx.db, task, now).await {
        Ok(Some(due)) => due,
        // Taken, or answered, meanwhile.
        Ok(None) => return,
        Err(e) => {
            warn!(task_id = %task.id, error = %e, "could not take a reminder");
            return;
        }
    };
    let reached = tell_person(
        ctx,
        to,
        |language| reminder(task, due, language),
        &buttons_for(task),
    )
    .await;
    let kind = if due == Due::AtDue { "due" } else { "reminded" };
    if let Err(e) = tasks::note(&ctx.db, &task.id, kind, Some(reached), now).await {
        warn!(task_id = %task.id, error = %e, "could not keep a reminder");
    }
    // Who sent it is told when it ends without an answer, and when it is not
    // done by its time; not of their own list.
    match due {
        Due::Every { last: true, n } => {
            let ever = tasks::ever_reached(&ctx.db, &task.id)
                .await
                .unwrap_or(reached);
            if let Err(e) = tasks::note(&ctx.db, &task.id, "gave_up", Some(ever), now).await {
                warn!(task_id = %task.id, error = %e, "could not keep that reminding ended");
            }
            if from != to {
                tell_person(ctx, from, |language| gave_up(task, n, ever, language), &[]).await;
            }
        }
        Due::AtDue if from != to => {
            tell_person(ctx, from, |language| past_due(task, language), &[]).await;
        }
        Due::AtDue | Due::Every { .. } | Due::Again => {}
    }
}

fn user_of(id: &str) -> Result<UserId, uuid::Error> {
    uuid::Uuid::parse_str(id).map(UserId::from_uuid)
}

/// Tell `user`, in the chat apps they linked to their main agent, what
/// `text` says in its language; whether one of them took it.
async fn tell_person(
    ctx: &AgentSocketCtx,
    user: UserId,
    text: impl Fn(Language) -> String,
    buttons: &[(Answer, &str)],
) -> bool {
    let Ok(Some(agent)) = person_requests::main_agent(&ctx.db, user).await else {
        return false;
    };
    let language = Language::of_config(&agent.config);
    let buttons: Vec<Vec<Button>> = if buttons.is_empty() {
        Vec::new()
    } else {
        vec![
            buttons
                .iter()
                .map(|(answer, id)| Button {
                    label: label(*answer, language).into(),
                    data: format!("/task {} {id}", answer.as_str()),
                })
                .collect(),
        ]
    };
    crate::agent_socket::tell_owner_in_apps(ctx, &agent, &text(language), buttons).await
}

fn label(answer: Answer, language: Language) -> &'static str {
    match answer {
        Answer::Acknowledged => language.pick("On it", "收到，在做"),
        Answer::Done => language.pick("Done", "完成"),
        Answer::Stuck => language.pick("Stuck", "卡住"),
    }
}

/// The answers a reminder of `task` offers.
fn buttons_for(task: &Task) -> Vec<(Answer, &str)> {
    let mut out = Vec::new();
    if task.state == "open" {
        out.push((Answer::Acknowledged, task.id.as_str()));
    }
    out.push((Answer::Done, task.id.as_str()));
    out.push((Answer::Stuck, task.id.as_str()));
    out
}

fn shown(text: &str) -> String {
    let mut out: String = text.chars().take(SHOWN_CHARS).collect();
    if out.len() < text.len() {
        out.push('…');
    }
    out
}

fn reminder(task: &Task, due: Due, language: Language) -> String {
    let who = if task.from_user_id == task.to_user_id {
        language.pick("You noted", "你记下的").to_string()
    } else {
        language.pick(
            format!("{} asks you", task.from_name),
            format!("{} 交给你的事", task.from_name),
        )
    };
    let count = match due {
        Due::Every { n, .. } => language.pick(
            format!(" (reminder {n} of {})", task.remind_most),
            format!("（第 {n} 次提醒，共 {} 次）", task.remind_most),
        ),
        Due::AtDue => language
            .pick(" (it is due now)", "（已到截止时间）")
            .to_string(),
        Due::Again => language
            .pick(" (reminded again)", "（再次提醒）")
            .to_string(),
    };
    let until = task
        .due_at
        .as_deref()
        .map(|due| {
            language.pick(
                format!("\n\nDue: {due} UTC"),
                format!("\n\n截止：{due} UTC"),
            )
        })
        .unwrap_or_default();
    let how = language.pick(
        "Answer with the buttons, or on the tasks page of the dashboard. Stuck needs why: send \
         /task stuck <id> and the reason.",
        "用下面的按钮回复，或者在控制台的「任务」页面回复。卡住要写原因：发 /task stuck <id> 加原因。",
    );
    format!(
        "{who}{count}:\n\n{}{until}\n\n{how}\n(id: {})",
        shown(&task.text),
        task.id
    )
}

fn gave_up(task: &Task, n: i64, reached: bool, language: Language) -> String {
    let what = shown(&task.text);
    let who = &task.to_name;
    if reached {
        language.pick(
            format!("{who} has not answered after {n} reminders of what you sent:\n\n{what}"),
            format!("你交给 {who} 的事，提醒了 {n} 次没有回应：\n\n{what}"),
        )
    } else {
        language.pick(
            format!(
                "The {n} reminders of what you sent {who} were not delivered to a chat app of \
                 theirs; they see it on the dashboard.\n\n{what}"
            ),
            format!(
                "你交给 {who} 的事，{n} 次提醒都未送达对方的聊天软件；对方能在控制台看到。\n\n{what}"
            ),
        )
    }
}

fn past_due(task: &Task, language: Language) -> String {
    let what = shown(&task.text);
    let who = &task.to_name;
    if task.state == "acknowledged" {
        language.pick(
            format!("{who} said they are on it, and it is not done by its due time:\n\n{what}"),
            format!("{who} 说了在做，但到截止时间还没完成：\n\n{what}"),
        )
    } else {
        language.pick(
            format!("{who} has not answered by the due time:\n\n{what}"),
            format!("到截止时间，{who} 还没有回复：\n\n{what}"),
        )
    }
}

/// What `/task <answer> <id> [why]` does, sent by the owner of the agent
/// whose chat it came in: the answer of the person a task is for.
pub async fn answer_from_chat(
    db: &SqlitePool,
    enabled: bool,
    owner: Option<UserId>,
    args: &str,
    language: Language,
) -> String {
    if !enabled {
        return language
            .pick("(Tasks are turned off here.)", "（这里没有开启任务。）")
            .into();
    }
    let mut parts = args.trim().splitn(3, char::is_whitespace);
    let (word, id, why) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().map(str::trim).filter(|why| !why.is_empty()),
    );
    let answer = match word {
        "acknowledged" | "ack" => Answer::Acknowledged,
        "done" => Answer::Done,
        "stuck" => Answer::Stuck,
        _ => {
            return language
                .pick(
                    "(Answer a task with the buttons of its reminder.)",
                    "（请用提醒消息里的按钮回复任务。）",
                )
                .into();
        }
    };
    let Some(owner) = owner else {
        return language
            .pick(
                "(Only the person it is for answers it, from their own chat.)",
                "（只有任务的接收人能在自己的对话里回复。）",
            )
            .into();
    };
    if why.is_some_and(|why| why.chars().count() > MAX_WHY_CHARS) {
        return language.pick(
            format!("(Say it in at most {MAX_WHY_CHARS} characters.)"),
            format!("（请写在 {MAX_WHY_CHARS} 个字以内。）"),
        );
    }
    if answer == Answer::Stuck && why.is_none() {
        return language.pick(
            format!("(Say why it is stuck: send /task stuck {id} and the reason.)"),
            format!("（请写明卡在哪里：发 /task stuck {id} 加原因。）"),
        );
    }
    match tasks::answer(db, id, owner, answer, why, false, Utc::now()).await {
        Ok(true) => language.pick(
            format!(
                "(Noted: {}.)",
                label(answer, Language::English).to_lowercase()
            ),
            format!("（已记下：{}。）", label(answer, Language::Chinese)),
        ),
        Ok(false) => language
            .pick(
                "(That task is not yours to answer, or it was answered or withdrawn.)",
                "（这个任务不是给你的，或者已经回复过、被撤回了。）",
            )
            .into(),
        Err(e) => {
            warn!(error = %e, "could not keep a task's answer");
            language
                .pick(
                    "(It could not be kept; try again.)",
                    "（没能记下，请再试一次。）",
                )
                .into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(state: &str) -> Task {
        Task {
            id: "t1".into(),
            batch_id: "b".into(),
            from_user_id: "a".into(),
            to_user_id: "b".into(),
            drafted_by: "person".into(),
            agent_id: None,
            text: "the weekly report".into(),
            due_at: Some("2026-12-15T17:00:00.000Z".into()),
            remind_minutes: Some(15),
            remind_most: 8,
            reminded: 3,
            due_told: false,
            next_remind_at: None,
            state: state.into(),
            created_at: String::new(),
            sent_at: None,
            closed_at: None,
            from_name: "Ada".into(),
            to_name: "Bob".into(),
        }
    }

    #[test]
    fn what_reminders_and_their_end_say() {
        let open = task("open");
        let text = reminder(&open, Due::Every { n: 3, last: false }, Language::Chinese);
        assert!(
            text.starts_with("Ada 交给你的事（第 3 次提醒，共 8 次）"),
            "{text}"
        );
        assert!(text.contains("截止：2026-12-15T17:00:00.000Z UTC"));
        assert!(text.contains("/task stuck <id>") && text.ends_with("(id: t1)"));
        let answers: Vec<Answer> = buttons_for(&open).into_iter().map(|(a, _)| a).collect();
        assert_eq!(answers, [Answer::Acknowledged, Answer::Done, Answer::Stuck]);
        assert_eq!(buttons_for(&task("acknowledged")).len(), 2, "on it already");
        assert!(gave_up(&open, 8, true, Language::Chinese).contains("提醒了 8 次没有回应"));
        let unseen = gave_up(&open, 8, false, Language::Chinese);
        assert!(
            unseen.contains("未送达") && !unseen.contains("没有回应"),
            "{unseen}"
        );
        assert!(past_due(&task("acknowledged"), Language::English).contains("said they are on it"));
    }
}
