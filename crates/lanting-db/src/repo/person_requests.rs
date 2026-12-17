//! People who reach each other through their agents (issue #463): who can be
//! asked, the agent they are reached through, what was asked, and whose
//! questions are answered without asking them each time.

use lanting_core::{AgentId, UserId};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::Result;
use crate::repo::agents::{self, Agent};
use crate::repo::parse_db_uuid;

/// Requests kept of each person, asked or answered, at most.
const KEPT: i64 = 200;

/// Someone who can be asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contact {
    pub id: UserId,
    pub display_name: String,
    /// What they sign in with.
    pub name: Option<String>,
    /// The teams they share with who asks, and those open to all they are in.
    pub teams: Vec<String>,
    /// Reached by a line (issue #459): why, by whom, until when.
    pub line: Option<LineWhy>,
}

/// What a line someone is reached by says of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineWhy {
    pub reason: String,
    /// Who drew it, while they are there.
    pub by: Option<String>,
    /// When it ends; `None` for never.
    pub until: Option<String>,
}

/// The people `user` can ask: those in a team with them, who did not leave,
/// have an agent, and are not reached by a list `user` is not on.
pub async fn contacts(pool: &SqlitePool, user: UserId) -> Result<Vec<Contact>> {
    Ok(reachable(pool, user)
        .await?
        .into_iter()
        .filter(|(_, has_agent)| *has_agent)
        .map(|(contact, _)| contact)
        .collect())
}

/// The people in a team with `user` who did not leave, and whether each has
/// an agent; not `user`, nor anyone if `user` left.
pub async fn teammates(pool: &SqlitePool, user: UserId) -> Result<Vec<(Contact, bool)>> {
    let rows: Vec<(String, String, Option<String>, String, bool)> = sqlx::query_as(
        "SELECT u.id, u.display_name, u.external_id, t.name, \
                EXISTS (SELECT 1 FROM agents a WHERE a.owner_id = u.id) \
         FROM team_memberships mine \
         JOIN users me ON me.id = mine.user_id \
         JOIN team_memberships theirs ON theirs.team_id = mine.team_id \
         JOIN users u ON u.id = theirs.user_id \
         JOIN teams t ON t.id = mine.team_id \
         WHERE mine.user_id = ?1 AND u.id <> ?1 AND u.disabled_at IS NULL \
           AND me.disabled_at IS NULL \
         ORDER BY u.display_name, u.id, t.name",
    )
    .bind(user.to_string())
    .fetch_all(pool)
    .await?;
    let mut out: Vec<(Contact, bool)> = Vec::new();
    for (id, display_name, name, team, has_agent) in rows {
        let id = UserId::from_uuid(parse_db_uuid(&id, "users.id")?);
        match out.last_mut().filter(|(last, _)| last.id == id) {
            Some((last, _)) => last.teams.push(team),
            None => out.push((
                Contact {
                    id,
                    display_name,
                    name,
                    teams: vec![team],
                    line: None,
                },
                has_agent,
            )),
        }
    }
    Ok(out)
}

/// Of the people in a team with `user`, those `user` reaches: not those only
/// the people on their list reach, `user` not among them.
pub async fn reachable(pool: &SqlitePool, user: UserId) -> Result<Vec<(Contact, bool)>> {
    let closed: Vec<String> = sqlx::query_scalar(
        "SELECT u.id FROM users u WHERE u.reached_by_list = 1 AND NOT EXISTS \
         (SELECT 1 FROM reach_lists l WHERE l.user_id = u.id AND l.allowed_id = ?1)",
    )
    .bind(user.to_string())
    .fetch_all(pool)
    .await?;
    let mut found = teammates(pool, user).await?;
    // Beyond the teams (issue #459): the people of teams open to all, and
    // lines from `user`.
    type Row = (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        bool,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT u.id, u.display_name, u.external_id, t.name, NULL, NULL, NULL, \
                    EXISTS (SELECT 1 FROM agents a WHERE a.owner_id = u.id) \
             FROM teams t JOIN team_memberships m ON m.team_id = t.id \
             JOIN users u ON u.id = m.user_id JOIN users me ON me.id = ?1 \
             WHERE t.open_to_all = 1 AND u.id <> ?1 AND u.disabled_at IS NULL \
               AND me.disabled_at IS NULL \
             UNION ALL \
             SELECT u.id, u.display_name, u.external_id, NULL, l.reason, b.display_name, \
                    l.ends_at, EXISTS (SELECT 1 FROM agents a WHERE a.owner_id = u.id) \
             FROM reach_lines l LEFT JOIN users b ON b.id = l.made_by \
             JOIN users u ON u.id = CASE WHEN l.from_user_id = ?1 \
                                         THEN l.to_user_id ELSE l.from_user_id END \
             JOIN users me ON me.id = ?1 \
             WHERE (l.from_user_id = ?1 OR (l.both_ways = 1 AND l.to_user_id = ?1)) \
               AND (l.ends_at IS NULL OR l.ends_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
               AND u.disabled_at IS NULL AND me.disabled_at IS NULL",
    )
    .bind(user.to_string())
    .fetch_all(pool)
    .await?;
    for (id, display_name, name, team, reason, by, until, has_agent) in rows {
        let id = UserId::from_uuid(parse_db_uuid(&id, "users.id")?);
        let at = match found.iter().position(|(c, _)| c.id == id) {
            Some(at) => at,
            None => {
                found.push((
                    Contact {
                        id,
                        display_name,
                        name,
                        teams: Vec::new(),
                        line: None,
                    },
                    has_agent,
                ));
                found.len() - 1
            }
        };
        let contact = &mut found[at].0;
        if let Some(team) = team.filter(|t| !contact.teams.contains(t)) {
            contact.teams.push(team);
        }
        if let Some(reason) = reason {
            contact.line = Some(LineWhy { reason, by, until });
        }
    }
    found.sort_by(|(a, _), (b, _)| {
        (a.display_name.as_str(), a.id.to_string())
            .cmp(&(b.display_name.as_str(), b.id.to_string()))
    });
    Ok(found
        .into_iter()
        .filter(|(c, _)| !closed.contains(&c.id.to_string()))
        .collect())
}

/// Whether `one` and `other` are related at all, either way: a team
/// together, either in a team open to all, or a line between them; and
/// neither left. What one asked comes back to them as long as they are.
/// Not a reason to reach someone by itself: whom one reaches is
/// [`reachable`]'s.
pub async fn related(pool: &SqlitePool, one: UserId, other: UserId) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT (SELECT COUNT(*) FROM users WHERE id IN (?1, ?2) AND disabled_at IS NULL) = 2 \
         AND (EXISTS (SELECT 1 FROM team_memberships x JOIN team_memberships y \
                      ON x.team_id = y.team_id WHERE x.user_id = ?1 AND y.user_id = ?2) \
           OR EXISTS (SELECT 1 FROM team_memberships m JOIN teams t ON t.id = m.team_id \
                      WHERE t.open_to_all = 1 AND m.user_id IN (?1, ?2)) \
           OR EXISTS (SELECT 1 FROM reach_lines l \
                      WHERE ((l.from_user_id = ?1 AND l.to_user_id = ?2) \
                          OR (l.from_user_id = ?2 AND l.to_user_id = ?1)) \
                        AND (l.ends_at IS NULL \
                             OR l.ends_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))))",
    )
    .bind(one.to_string())
    .bind(other.to_string())
    .fetch_one(pool)
    .await?)
}

/// A line between two people, beside the teams (issue #459).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Line {
    pub id: String,
    pub from_user_id: String,
    pub from_name: String,
    pub to_user_id: String,
    pub to_name: String,
    pub both_ways: bool,
    pub reason: String,
    pub made_by: Option<String>,
    pub made_at: String,
    pub ends_at: Option<String>,
    /// Not ended.
    pub holds: bool,
    /// One of the two joined or left a team since it was drawn or kept.
    pub review: bool,
}

const LINE: &str = "SELECT l.id, l.from_user_id, f.display_name AS from_name, l.to_user_id, \
     t.display_name AS to_name, l.both_ways, l.reason, b.display_name AS made_by, l.made_at, \
     l.ends_at, (l.ends_at IS NULL OR l.ends_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) AS holds, \
     l.review \
     FROM reach_lines l JOIN users f ON f.id = l.from_user_id JOIN users t ON t.id = l.to_user_id \
     LEFT JOIN users b ON b.id = l.made_by";

/// What a line is made of.
#[derive(Debug, Clone)]
pub struct NewLine<'a> {
    pub from: UserId,
    pub to: UserId,
    pub both_ways: bool,
    pub reason: &'a str,
    pub made_by: Option<UserId>,
    /// When it ends; `None` for never.
    pub ends_at: Option<&'a str>,
    pub at: &'a str,
}

/// Draw a line: its id, or `None` when the two are one, or not both there.
pub async fn add_line(pool: &SqlitePool, new: NewLine<'_>) -> Result<Option<String>> {
    if new.from == new.to {
        return Ok(None);
    }
    let id = Uuid::now_v7().to_string();
    let done = sqlx::query(
        "INSERT INTO reach_lines (id, from_user_id, to_user_id, both_ways, reason, made_by, \
         made_at, ends_at, reminded) \
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, \
                ?8 IS NOT NULL AND ?8 <= strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '+3 days') \
         WHERE (SELECT COUNT(*) FROM users WHERE id IN (?2, ?3) AND disabled_at IS NULL) = 2",
    )
    .bind(&id)
    .bind(new.from.to_string())
    .bind(new.to.to_string())
    .bind(new.both_ways)
    .bind(new.reason)
    .bind(new.made_by.map(|u| u.to_string()))
    .bind(new.at)
    .bind(new.ends_at)
    .execute(pool)
    .await?;
    Ok((done.rows_affected() == 1).then_some(id))
}

/// Take line `id` away: what it was, when there was one.
pub async fn remove_line(pool: &SqlitePool, id: &str) -> Result<Option<Line>> {
    let line: Option<Line> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{LINE} WHERE l.id = ?1")))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    if line.is_some() {
        sqlx::query("DELETE FROM reach_lines WHERE id = ?1")
            .bind(id)
            .execute(pool)
            .await?;
    }
    Ok(line)
}

/// Who pays for what agent `agent` spends preparing request `id` (issue
/// #477): the one who asked first in its chain, and the agent they asked
/// with, while `agent` is the one asked and prepares it (working, sent on by
/// its owner); with the first request's id. `None` otherwise: it is the
/// agent's own.
pub async fn payer(
    pool: &SqlitePool,
    id: &str,
    agent: lanting_core::AgentId,
) -> Result<Option<(String, String, Option<String>)>> {
    Ok(sqlx::query_as(
        "SELECT f.id, f.from_user_id, f.from_agent_id FROM person_requests r \
         JOIN person_requests f ON f.id = COALESCE(r.root_id, r.id) \
         WHERE r.id = ?1 AND r.to_agent_id = ?2 AND r.state = 'working' AND r.held = 0",
    )
    .bind(id)
    .bind(agent.to_string())
    .fetch_optional(pool)
    .await?)
}

/// Keep line `id`, up for review, as it is: whether it was up for review,
/// or none if there is no such line.
pub async fn keep_line(pool: &SqlitePool, id: &str) -> Result<Option<bool>> {
    let done = sqlx::query("UPDATE reach_lines SET review = 0 WHERE id = ?1 AND review = 1")
        .bind(id)
        .execute(pool)
        .await?;
    if done.rows_affected() == 1 {
        return Ok(Some(true));
    }
    let there: Option<i64> = sqlx::query_scalar("SELECT 1 FROM reach_lines WHERE id = ?1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(there.map(|_| false))
}

/// Every line, those that hold first, the latest first.
pub async fn lines(pool: &SqlitePool) -> Result<Vec<Line>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{LINE} ORDER BY holds DESC, l.made_at DESC, l.id DESC"
    )))
    .fetch_all(pool)
    .await?)
}

/// The lines that hold and end by `before`, not reminded of yet.
pub async fn lines_ending(pool: &SqlitePool, before: &str) -> Result<Vec<Line>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{LINE} WHERE l.reminded = 0 AND l.ends_at IS NOT NULL AND l.ends_at <= ?1 \
         AND l.ends_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now')"
    )))
    .bind(before)
    .fetch_all(pool)
    .await?)
}

/// Keep that line `id`'s end was told of: whether it was not before.
pub async fn line_reminded(pool: &SqlitePool, id: &str) -> Result<bool> {
    let done = sqlx::query("UPDATE reach_lines SET reminded = 1 WHERE id = ?1 AND reminded = 0")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Where `id` is among `found`, added when it is not.
fn add(found: &mut Vec<Contact>, id: UserId, display_name: String, name: Option<String>) -> usize {
    match found.iter().position(|c| c.id == id) {
        Some(at) => at,
        None => {
            found.push(Contact {
                id,
                display_name,
                name,
                teams: Vec::new(),
                line: None,
            });
            found.len() - 1
        }
    }
}

/// Who reaches `user`, as each reaches them: the people of a team with
/// them, everyone when a team of theirs is open to all, the lines to them;
/// none who left, and only those on their list when they are reached by
/// one. In a few looks, not one for each person.
pub async fn reached_by(pool: &SqlitePool, user: UserId) -> Result<Vec<Contact>> {
    let me = user.to_string();
    let mut found: Vec<Contact> = teammates(pool, user)
        .await?
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    let open: Vec<String> = sqlx::query_scalar(
        "SELECT t.name FROM teams t JOIN team_memberships m ON m.team_id = t.id \
         JOIN users me ON me.id = m.user_id \
         WHERE m.user_id = ?1 AND t.open_to_all = 1 AND me.disabled_at IS NULL ORDER BY t.name",
    )
    .bind(&me)
    .fetch_all(pool)
    .await?;
    if !open.is_empty() {
        let everyone: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, display_name, external_id FROM users \
             WHERE id <> ?1 AND disabled_at IS NULL",
        )
        .bind(&me)
        .fetch_all(pool)
        .await?;
        let mut at_all = Vec::new();
        for (id, display_name, name) in everyone {
            let id = UserId::from_uuid(parse_db_uuid(&id, "users.id")?);
            at_all.push(add(&mut found, id, display_name, name));
        }
        for at in at_all {
            for team in &open {
                if !found[at].teams.contains(team) {
                    found[at].teams.push(team.clone());
                }
            }
        }
    }
    let lines: Vec<(
        String,
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
    )> = sqlx::query_as(
        "SELECT u.id, u.display_name, u.external_id, l.reason, b.display_name, l.ends_at \
             FROM reach_lines l \
             JOIN users u ON u.id = CASE WHEN l.to_user_id = ?1 \
                                         THEN l.from_user_id ELSE l.to_user_id END \
             LEFT JOIN users b ON b.id = l.made_by JOIN users me ON me.id = ?1 \
             WHERE (l.to_user_id = ?1 OR (l.both_ways = 1 AND l.from_user_id = ?1)) \
               AND (l.ends_at IS NULL OR l.ends_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) \
               AND u.disabled_at IS NULL AND me.disabled_at IS NULL",
    )
    .bind(&me)
    .fetch_all(pool)
    .await?;
    for (id, display_name, name, reason, by, until) in lines {
        let id = UserId::from_uuid(parse_db_uuid(&id, "users.id")?);
        let at = add(&mut found, id, display_name, name);
        found[at].line = Some(LineWhy { reason, by, until });
    }
    let list = reach_list(pool, user).await?;
    if list.by_list {
        found.retain(|c| list.allowed.contains(&c.id));
    }
    found.sort_by(|a, b| {
        (a.display_name.as_str(), a.id.to_string())
            .cmp(&(b.display_name.as_str(), b.id.to_string()))
    });
    Ok(found)
}

/// Who may reach someone: whether only those on their list, and the list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReachList {
    pub by_list: bool,
    pub allowed: Vec<UserId>,
}

pub async fn reach_list(pool: &SqlitePool, user: UserId) -> Result<ReachList> {
    let by_list: Option<bool> =
        sqlx::query_scalar("SELECT reached_by_list = 1 FROM users WHERE id = ?1")
            .bind(user.to_string())
            .fetch_optional(pool)
            .await?;
    let allowed: Vec<String> = sqlx::query_scalar(
        "SELECT allowed_id FROM reach_lists WHERE user_id = ?1 ORDER BY added_at, allowed_id",
    )
    .bind(user.to_string())
    .fetch_all(pool)
    .await?;
    Ok(ReachList {
        by_list: by_list == Some(true),
        allowed: allowed
            .iter()
            .map(|id| parse_db_uuid(id, "reach_lists.allowed_id").map(UserId::from_uuid))
            .collect::<Result<_>>()?,
    })
}

/// Set who may reach `user`; those on the list stay on it while it is off.
/// The open tasks and notices for them whose reminders stopped for the two
/// no longer reaching each other are looked at again from `at`: reminded,
/// or stopped again, as it now stands.
pub async fn set_reach_list(
    pool: &SqlitePool,
    user: UserId,
    list: &ReachList,
    at: &str,
) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let done = sqlx::query("UPDATE users SET reached_by_list = ?2 WHERE id = ?1")
        .bind(user.to_string())
        .bind(list.by_list)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query("DELETE FROM reach_lists WHERE user_id = ?1")
        .bind(user.to_string())
        .execute(&mut *tx)
        .await?;
    for allowed in list.allowed.iter().filter(|a| **a != user) {
        sqlx::query(
            "INSERT OR IGNORE INTO reach_lists (user_id, allowed_id, added_at) \
             SELECT ?1, id, ?3 FROM users WHERE id = ?2",
        )
        .bind(user.to_string())
        .bind(allowed.to_string())
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE tasks SET next_remind_at = ?2 WHERE to_user_id = ?1 \
         AND state IN ('open', 'acknowledged') AND next_remind_at IS NULL \
         AND ((SELECT reached_by_list FROM users WHERE id = ?1) = 0 \
              OR from_user_id IN (SELECT allowed_id FROM reach_lists WHERE user_id = ?1)) \
         AND (SELECT e.kind FROM task_events e WHERE e.task_id = tasks.id \
              ORDER BY e.at DESC, e.id DESC LIMIT 1) = 'stopped'",
    )
    .bind(user.to_string())
    .bind(at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// The agent `user` is reached through: the one they named, else their
/// oldest, one of their own before a team's.
pub async fn main_agent(pool: &SqlitePool, user: UserId) -> Result<Option<Agent>> {
    let id: Option<String> = sqlx::query_scalar(
        "SELECT a.id FROM agents a JOIN users u ON u.id = a.owner_id WHERE a.owner_id = ?1 \
         ORDER BY a.id = u.main_agent_id DESC, a.team_id IS NOT NULL, a.created_at, a.id LIMIT 1",
    )
    .bind(user.to_string())
    .fetch_optional(pool)
    .await?;
    match id {
        Some(id) => {
            agents::find_by_id(pool, AgentId::from_uuid(parse_db_uuid(&id, "agents.id")?)).await
        }
        None => Ok(None),
    }
}

/// Reach `user` through `agent`, one of theirs; false when it is not.
pub async fn set_main_agent(pool: &SqlitePool, user: UserId, agent: AgentId) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE users SET main_agent_id = ?2 \
         WHERE id = ?1 AND EXISTS (SELECT 1 FROM agents WHERE id = ?2 AND owner_id = ?1)",
    )
    .bind(user.to_string())
    .bind(agent.to_string())
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Request {
    pub id: String,
    pub from_user_id: String,
    pub from_agent_id: Option<String>,
    pub from_channel: Option<String>,
    pub from_chat: Option<String>,
    pub to_user_id: String,
    pub to_agent_id: Option<String>,
    pub question: String,
    pub answer: Option<String>,
    pub state: String,
    pub asked_at: String,
    pub closed_at: Option<String>,
    /// How each is called now.
    pub from_name: String,
    pub to_name: String,
    /// Asked on while preparing request `parent_id`, in the chain that
    /// `root_id` began, `depth` down (issue #459).
    pub parent_id: Option<String>,
    pub root_id: Option<String>,
    pub depth: i64,
    /// Who asked first, for whom it is in the end: in a chain.
    pub for_name: Option<String>,
    /// Asked on by an agent, it waits for its owner to send it.
    pub held: bool,
    /// What came of it was given to the agent that asked on.
    pub handed: bool,
}

impl Request {
    /// The agent that asked, unless it was deleted.
    pub fn from_agent(&self) -> Result<Option<AgentId>> {
        self.from_agent_id
            .as_deref()
            .map(|id| {
                Ok(AgentId::from_uuid(parse_db_uuid(
                    id,
                    "person_requests.from_agent_id",
                )?))
            })
            .transpose()
    }

    pub fn from_user(&self) -> Result<UserId> {
        Ok(UserId::from_uuid(parse_db_uuid(
            &self.from_user_id,
            "person_requests.from_user_id",
        )?))
    }

    pub fn to_user(&self) -> Result<UserId> {
        Ok(UserId::from_uuid(parse_db_uuid(
            &self.to_user_id,
            "person_requests.to_user_id",
        )?))
    }
}

const SELECT: &str = "SELECT r.id, r.from_user_id, r.from_agent_id, r.from_channel, r.from_chat, \
     r.to_user_id, r.to_agent_id, r.question, r.answer, r.state, r.asked_at, r.closed_at, \
     f.display_name AS from_name, t.display_name AS to_name, \
     r.parent_id, r.root_id, r.depth, ff.display_name AS for_name, r.held, r.handed \
     FROM person_requests r JOIN users f ON f.id = r.from_user_id \
     JOIN users t ON t.id = r.to_user_id \
     LEFT JOIN person_requests rr ON rr.id = r.root_id \
     LEFT JOIN users ff ON ff.id = rr.from_user_id";

#[derive(Debug, Clone)]
pub struct NewRequest<'a> {
    pub from_user: UserId,
    pub from_agent: AgentId,
    pub from_channel: Option<&'a str>,
    pub from_chat: Option<&'a str>,
    pub to_user: UserId,
    pub to_agent: AgentId,
    pub question: &'a str,
    /// Asked on in a chain; `None` for a first.
    pub chain: Option<Chain<'a>>,
}

/// Where a request asked on is in its chain.
#[derive(Debug, Clone, Copy)]
pub struct Chain<'a> {
    pub parent: &'a str,
    pub root: &'a str,
    pub depth: i64,
}

/// Keep a request, unless `most` of theirs to that person are open already.
/// One asked on in a chain is held for its owner to send, and is kept only
/// if that person is not in the chain yet, nor asked it first (issue #477:
/// what a chain costs is the budget of who asked first, not a number).
pub async fn open(pool: &SqlitePool, new: NewRequest<'_>, most: u32) -> Result<Option<String>> {
    let id = Uuid::now_v7().to_string();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let kept = sqlx::query(
        "INSERT INTO person_requests \
         (id, from_user_id, from_agent_id, from_channel, from_chat, to_user_id, to_agent_id, \
          question, parent_id, root_id, depth, held) \
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?10, ?11, ?12, ?10 IS NOT NULL \
         WHERE (?10 IS NOT NULL OR (SELECT COUNT(*) FROM person_requests WHERE from_user_id = ?2 \
                AND to_user_id = ?6 AND parent_id IS NULL \
                AND state IN ('working', 'waiting')) < ?9) \
         AND (?10 IS NULL OR ( \
              NOT EXISTS (SELECT 1 FROM person_requests c \
                          WHERE (c.id = ?11 OR c.root_id = ?11) AND c.to_user_id = ?6) \
              AND (SELECT from_user_id FROM person_requests WHERE id = ?11) <> ?6))",
    )
    .bind(&id)
    .bind(new.from_user.to_string())
    .bind(new.from_agent.to_string())
    .bind(new.from_channel)
    .bind(new.from_chat)
    .bind(new.to_user.to_string())
    .bind(new.to_agent.to_string())
    .bind(new.question)
    .bind(most)
    .bind(new.chain.map(|c| c.parent))
    .bind(new.chain.map(|c| c.root))
    .bind(new.chain.map_or(0, |c| c.depth))
    .execute(&mut *tx)
    .await?;
    if kept.rows_affected() == 0 {
        return Ok(None);
    }
    // Of what they asked, what neither side keeps among its latest.
    sqlx::query(
        "DELETE FROM person_requests AS r WHERE r.closed_at IS NOT NULL AND r.from_user_id = ?1 \
         AND r.id NOT IN (SELECT id FROM person_requests \
                          WHERE from_user_id = ?1 OR to_user_id = ?1 \
                          ORDER BY asked_at DESC, id DESC LIMIT ?2) \
         AND r.id NOT IN (SELECT id FROM person_requests AS o \
                          WHERE o.from_user_id = r.to_user_id OR o.to_user_id = r.to_user_id \
                          ORDER BY o.asked_at DESC, o.id DESC LIMIT ?2)",
    )
    .bind(new.from_user.to_string())
    .bind(KEPT)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(id))
}

pub async fn find(pool: &SqlitePool, id: &str) -> Result<Option<Request>> {
    Ok(
        sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE r.id = ?1")))
            .bind(id)
            .fetch_optional(pool)
            .await?,
    )
}

/// The requests made of `user`, and those they made, the latest first.
pub async fn of_user(pool: &SqlitePool, user: UserId) -> Result<Vec<Request>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE (r.from_user_id = ?1 OR r.to_user_id = ?1) \
         AND NOT (r.to_user_id = ?1 AND r.held = 1) \
         ORDER BY r.state = 'waiting' DESC, r.asked_at DESC, r.id DESC LIMIT ?2"
    )))
    .bind(user.to_string())
    .bind(KEPT)
    .fetch_all(pool)
    .await?)
}

/// How many requests wait for `user` to say whether the answer goes.
pub async fn waiting_for(pool: &SqlitePool, user: UserId) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM person_requests WHERE (to_user_id = ?1 AND state = 'waiting') \
         OR (from_user_id = ?1 AND held = 1 AND state = 'working')",
    )
    .bind(user.to_string())
    .fetch_one(pool)
    .await?)
}

/// What came of the requests `asker` made of `user` from chat `chat`, the
/// last `most` that were sent, the oldest first: a question may go on from
/// them.
pub async fn sent_before(
    pool: &SqlitePool,
    asker: UserId,
    user: UserId,
    chat: &str,
    most: u32,
) -> Result<Vec<(String, String)>> {
    let mut rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT question, COALESCE(answer, '') FROM person_requests \
         WHERE from_user_id = ?1 AND to_user_id = ?2 AND from_chat = ?3 AND state = 'sent' \
         ORDER BY asked_at DESC, id DESC LIMIT ?4",
    )
    .bind(asker.to_string())
    .bind(user.to_string())
    .bind(chat)
    .bind(most)
    .fetch_all(pool)
    .await?;
    rows.reverse();
    Ok(rows)
}

/// The answer to request `id` waits for who was asked; false when it is no
/// longer prepared (withdrawn, say).
pub async fn set_waiting(pool: &SqlitePool, id: &str, answer: &str) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE person_requests SET state = 'waiting', answer = ?2 \
         WHERE id = ?1 AND state = 'working'",
    )
    .bind(id)
    .bind(answer)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// How a request ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Sent,
    Refused,
    Withdrawn,
    Failed,
}

impl End {
    fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Refused => "refused",
            Self::Withdrawn => "withdrawn",
            Self::Failed => "failed",
        }
    }
}

/// End request `id`, with `answer` in place of what was kept when there is
/// one; false when it had ended.
pub async fn close(pool: &SqlitePool, id: &str, end: End, answer: Option<&str>) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let done = sqlx::query(
        "UPDATE person_requests SET state = ?2, answer = COALESCE(?3, answer), \
         closed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE id = ?1 AND state IN ('working', 'waiting')",
    )
    .bind(id)
    .bind(end.as_str())
    .bind(answer)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() != 1 {
        return Ok(false);
    }
    // What was asked on for it is over, however it ended.
    sqlx::query(END_BELOW).bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(true)
}

/// Send request `id`, which `user`'s agent asked on and holds for them,
/// with `question` in place of what it wrote when they changed it: whether
/// it was theirs to send.
pub async fn release(
    pool: &SqlitePool,
    id: &str,
    user: UserId,
    question: Option<&str>,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE person_requests SET held = 0, question = COALESCE(?3, question) \
         WHERE id = ?1 AND from_user_id = ?2 AND held = 1 AND state = 'working'",
    )
    .bind(id)
    .bind(user.to_string())
    .bind(question)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Keep that what came of request `id`, asked on, was given to the agent
/// that asked on: whether it was not before.
pub async fn hand(pool: &SqlitePool, id: &str) -> Result<bool> {
    let done = sqlx::query("UPDATE person_requests SET handed = 1 WHERE id = ?1 AND handed = 0")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Send `answer` to request `id` at once, as prepared, when it carries no
/// file: whether it went. A file added meanwhile keeps it for its owner.
pub async fn send_at_once(pool: &SqlitePool, id: &str, answer: &str) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE person_requests SET state = 'sent', answer = ?2, \
         closed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE id = ?1 AND state = 'working' \
         AND NOT EXISTS (SELECT 1 FROM person_request_files f WHERE f.request_id = ?1)",
    )
    .bind(id)
    .bind(answer)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The requests asked on while preparing request `parent`, the first first.
pub async fn children(pool: &SqlitePool, parent: &str) -> Result<Vec<Request>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE r.parent_id = ?1 ORDER BY r.asked_at, r.id"
    )))
    .bind(parent)
    .fetch_all(pool)
    .await?)
}

/// The requests of the chain `root` began, itself among them.
pub async fn chain(pool: &SqlitePool, root: &str) -> Result<Vec<Request>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} WHERE r.id = ?1 OR r.root_id = ?1 ORDER BY r.asked_at, r.id"
    )))
    .bind(root)
    .fetch_all(pool)
    .await?)
}

/// Withdraw what was asked on below request `id` and is still open: what it
/// was asked for is over.
pub async fn end_below(pool: &SqlitePool, id: &str) -> Result<u64> {
    let done = sqlx::query(END_BELOW).bind(id).execute(pool).await?;
    Ok(done.rows_affected())
}

const END_BELOW: &str = "WITH RECURSIVE below(id) AS ( \
         SELECT id FROM person_requests WHERE parent_id = ?1 \
         UNION SELECT p.id FROM person_requests p JOIN below b ON p.parent_id = b.id) \
     UPDATE person_requests SET state = 'withdrawn', \
     closed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
     WHERE id IN (SELECT id FROM below) AND state IN ('working', 'waiting')";

/// End what was being prepared when the gateway stopped: no one answers it
/// any more.
pub async fn close_unfinished(pool: &SqlitePool) -> Result<u64> {
    let done = sqlx::query(
        "UPDATE person_requests SET state = 'failed', \
         closed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE state = 'working'",
    )
    .execute(pool)
    .await?;
    // And what was asked on for one of those, as far down as it went.
    loop {
        let below = sqlx::query(
            "UPDATE person_requests SET state = 'withdrawn', \
             closed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
             WHERE state IN ('working', 'waiting') AND parent_id IN \
             (SELECT id FROM person_requests WHERE closed_at IS NOT NULL)",
        )
        .execute(pool)
        .await?;
        if below.rows_affected() == 0 {
            break;
        }
    }
    Ok(done.rows_affected())
}

/// Whether `user`'s agent answers `asker` without asking `user` each time.
pub async fn allows(pool: &SqlitePool, user: UserId, asker: UserId) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM person_allows WHERE user_id = ?1 AND asker_id = ?2)",
    )
    .bind(user.to_string())
    .bind(asker.to_string())
    .fetch_one(pool)
    .await?)
}

pub async fn allow(pool: &SqlitePool, user: UserId, asker: UserId) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO person_allows (user_id, asker_id) VALUES (?1, ?2)")
        .bind(user.to_string())
        .bind(asker.to_string())
        .execute(pool)
        .await?;
    Ok(())
}

/// False when it was not allowed.
pub async fn disallow(pool: &SqlitePool, user: UserId, asker: UserId) -> Result<bool> {
    let done = sqlx::query("DELETE FROM person_allows WHERE user_id = ?1 AND asker_id = ?2")
        .bind(user.to_string())
        .bind(asker.to_string())
        .execute(pool)
        .await?;
    Ok(done.rows_affected() == 1)
}

/// Someone whose questions are answered without asking each time.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Allowed {
    pub id: String,
    pub display_name: String,
    pub allowed_at: String,
}

pub async fn allowed_by(pool: &SqlitePool, user: UserId) -> Result<Vec<Allowed>> {
    Ok(sqlx::query_as(
        "SELECT u.id, u.display_name, p.allowed_at FROM person_allows p \
         JOIN users u ON u.id = p.asker_id WHERE p.user_id = ?1 ORDER BY u.display_name, u.id",
    )
    .bind(user.to_string())
    .fetch_all(pool)
    .await?)
}

/// A file with what someone's agent answered (issue #459).
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct RequestFile {
    pub id: String,
    pub request_id: String,
    pub agent_id: String,
    /// Its id in that agent's outbox.
    pub outbox_id: String,
    pub name: String,
    pub bytes: i64,
}

/// Add the file `outbox_id` of `agent`'s outbox to its answer to request
/// `request`, while it prepares it, as the `most`th at most: its id, or
/// `None` when the request is not that agent's to answer now, or has as
/// many already.
pub async fn attach(
    pool: &SqlitePool,
    request: &str,
    agent: AgentId,
    outbox_id: &str,
    name: &str,
    bytes: i64,
    most: i64,
) -> Result<Option<String>> {
    let id = Uuid::now_v7().to_string();
    let done = sqlx::query(
        "INSERT INTO person_request_files (id, request_id, agent_id, outbox_id, name, bytes, \
         added_at) \
         SELECT ?1, r.id, ?3, ?4, ?5, ?6, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         FROM person_requests r WHERE r.id = ?2 AND r.state = 'working' AND r.to_agent_id = ?3 \
         AND (SELECT COUNT(*) FROM person_request_files f WHERE f.request_id = r.id) < ?7",
    )
    .bind(&id)
    .bind(request)
    .bind(agent.to_string())
    .bind(outbox_id)
    .bind(name)
    .bind(bytes)
    .bind(most)
    .execute(pool)
    .await?;
    Ok((done.rows_affected() == 1).then_some(id))
}

/// Take file `file` out of the answer to request `request`, while it waits
/// for `user`, who was asked: what it was, for its bytes to go too.
pub async fn detach(
    pool: &SqlitePool,
    request: &str,
    file: &str,
    user: UserId,
) -> Result<Option<RequestFile>> {
    Ok(sqlx::query_as(
        "DELETE FROM person_request_files WHERE id = ?2 AND request_id = ?1 AND EXISTS \
         (SELECT 1 FROM person_requests r WHERE r.id = ?1 AND r.to_user_id = ?3 \
          AND r.state = 'waiting') \
         RETURNING id, request_id, agent_id, outbox_id, name, bytes",
    )
    .bind(request)
    .bind(file)
    .bind(user.to_string())
    .fetch_optional(pool)
    .await?)
}

/// The files with the answer to request `request`, the first first.
pub async fn files(pool: &SqlitePool, request: &str) -> Result<Vec<RequestFile>> {
    Ok(sqlx::query_as(
        "SELECT id, request_id, agent_id, outbox_id, name, bytes FROM person_request_files \
         WHERE request_id = ?1 ORDER BY added_at, id",
    )
    .bind(request)
    .fetch_all(pool)
    .await?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::connect_in_memory;
    use crate::repo::agents::NewAgent;
    use crate::repo::roles::NewRole;
    use crate::repo::teams::NewTeam;
    use crate::repo::{logins, roles, team_memberships, teams, users};

    async fn person(pool: &SqlitePool, name: &str) -> UserId {
        let id = UserId::new();
        users::create_with_id(pool, id, name, Some(name))
            .await
            .expect("user");
        id
    }

    async fn agent(pool: &SqlitePool, owner: UserId, name: &str) -> AgentId {
        agents::create(
            pool,
            NewAgent {
                owner_id: owner,
                team_id: None,
                name,
                config: serde_json::json!({}),
            },
        )
        .await
        .expect("agent")
        .id
    }

    async fn team(pool: &SqlitePool, name: &str, people: &[UserId]) -> lanting_core::TeamId {
        let team = teams::create(pool, NewTeam { name }).await.expect("team");
        let role = roles::create(
            pool,
            NewRole {
                team_id: Some(team.id),
                name: "member",
                policy: &lanting_core::Policy::default(),
            },
        )
        .await
        .expect("role");
        for user in people {
            team_memberships::add(pool, *user, team.id, role.id)
                .await
                .expect("member");
        }
        team.id
    }

    #[tokio::test]
    async fn leads_make_the_tree_and_a_team_changed_puts_lines_up_for_review() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cyd, dan) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cyd").await,
            person(&pool, "dan").await,
        );
        let board = team(&pool, "board", &[ada, bob]).await;
        let sales = team(&pool, "sales", &[bob, cyd]).await;
        let finance = team(&pool, "finance", &[dan]).await;
        // The lead is one of the team's people.
        assert!(!teams::set_lead(&pool, sales, Some(dan)).await.unwrap());
        assert!(teams::set_lead(&pool, sales, Some(bob)).await.unwrap());
        assert!(teams::set_lead(&pool, board, Some(ada)).await.unwrap());
        assert!(
            !teams::set_lead(&pool, lanting_core::TeamId::new(), None)
                .await
                .unwrap()
        );
        let tree = teams::tree(&pool).await.unwrap();
        let of = |id: lanting_core::TeamId| {
            tree.iter()
                .find(|t| t.id == id.to_string())
                .expect("team")
                .clone()
        };
        // Bob leads sales and is on the board: sales is under the board.
        assert_eq!(of(sales).under, [board.to_string()]);
        assert_eq!(of(sales).lead, Some((bob.to_string(), "bob".to_string())));
        assert!(of(board).under.is_empty(), "Ada is in no other team");
        assert_eq!(of(finance).lead, None);
        assert_eq!(of(sales).people.len(), 2);
        // A line between Cyd and Dan; it holds as drawn.
        let line = add_line(
            &pool,
            NewLine {
                from: cyd,
                to: dan,
                both_ways: false,
                reason: "the audit",
                made_by: None,
                ends_at: None,
                at: "2026-12-16T00:00:00.000Z",
            },
        )
        .await
        .unwrap()
        .unwrap();
        let review = async || lines(&pool).await.unwrap()[0].review;
        assert!(!review().await);
        // Dan joins the board: up for review; kept, it is not any more.
        let role = roles::create(
            &pool,
            NewRole {
                team_id: Some(board),
                name: "guest",
                policy: &lanting_core::Policy::default(),
            },
        )
        .await
        .unwrap();
        team_memberships::add(&pool, dan, board, role.id)
            .await
            .unwrap();
        assert!(review().await);
        assert_eq!(keep_line(&pool, &line).await.unwrap(), Some(true));
        assert!(!review().await);
        assert_eq!(keep_line(&pool, &line).await.unwrap(), Some(false));
        assert_eq!(keep_line(&pool, "no-such-line").await.unwrap(), None);
        // Bob leaves sales: no lead there any more, and no tree under it.
        team_memberships::remove(&pool, bob, sales).await.unwrap();
        let tree = teams::tree(&pool).await.unwrap();
        let sales_now = tree.iter().find(|t| t.id == sales.to_string()).unwrap();
        assert_eq!((sales_now.lead.clone(), sales_now.under.len()), (None, 0));
        assert!(!review().await, "Bob is on neither end");
        // Cyd leaves sales: the line is up for review again.
        team_memberships::remove(&pool, cyd, sales).await.unwrap();
        assert!(review().await);
        // Who left is not in the tree.
        assert!(teams::set_lead(&pool, board, Some(bob)).await.unwrap());
        logins::set_disabled(&pool, bob, true, false).await.unwrap();
        let tree = teams::tree(&pool).await.unwrap();
        let board_now = tree.iter().find(|t| t.id == board.to_string()).unwrap();
        assert_eq!((board_now.lead.clone(), board_now.people.len()), (None, 2));
        let board_team = teams::find_by_id(&pool, board).await.unwrap().unwrap();
        assert_eq!(board_team.lead, None, "nor leads it, back");
        logins::set_disabled(&pool, bob, false, false)
            .await
            .unwrap();
        logins::set_disabled(&pool, bob, true, false).await.unwrap();
        assert!(
            !teams::set_lead(&pool, board, Some(bob)).await.unwrap(),
            "not someone who left"
        );
        // An ended line is not up for review.
        assert_eq!(keep_line(&pool, &line).await.unwrap(), Some(true));
        sqlx::query("UPDATE reach_lines SET ends_at = '2000-01-01T00:00:00.000Z' WHERE id = ?1")
            .bind(&line)
            .execute(&pool)
            .await
            .unwrap();
        team_memberships::remove(&pool, dan, board).await.unwrap();
        assert!(!review().await);
    }

    #[tokio::test]
    async fn the_people_of_ones_teams_with_an_agent_can_be_asked() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cyd, dan, eve) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cyd").await,
            person(&pool, "dan").await,
            person(&pool, "eve").await,
        );
        for user in [ada, bob, cyd, eve] {
            agent(&pool, user, "main").await;
        }
        team(&pool, "sales", &[ada, bob, dan, eve]).await;
        team(&pool, "board", &[ada, bob]).await;
        team(&pool, "finance", &[cyd]).await;
        logins::set_disabled(&pool, eve, true, false)
            .await
            .expect("left");
        let found = contacts(&pool, ada).await.expect("contacts");
        assert_eq!(
            found,
            [Contact {
                id: bob,
                display_name: "bob".into(),
                name: Some("bob".into()),
                teams: vec!["board".into(), "sales".into()],
                line: None,
            }],
            "not one of no shared team, without an agent, or who left"
        );
        assert!(contacts(&pool, cyd).await.expect("contacts").is_empty());
    }

    #[tokio::test]
    async fn open_teams_and_lines_reach_beyond_the_teams() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cyd, dan) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cyd").await,
            person(&pool, "dan").await,
        );
        team(&pool, "sales", &[ada, bob]).await;
        team(&pool, "finance", &[cyd]).await;
        let ids = async |from: UserId| -> Vec<UserId> {
            reachable(&pool, from)
                .await
                .unwrap()
                .into_iter()
                .map(|(c, _)| c.id)
                .collect()
        };
        assert_eq!(ids(ada).await, [bob]);
        assert!(!related(&pool, ada, cyd).await.unwrap());
        // Finance open to all: everyone reaches Cyd, and she answers them.
        let finance = crate::repo::teams::list_all(&pool)
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.name == "finance")
            .unwrap();
        assert!(
            crate::repo::teams::set_open(&pool, finance.id, true)
                .await
                .unwrap()
        );
        assert_eq!(ids(ada).await, [bob, cyd]);
        assert_eq!(ids(dan).await, [cyd], "in no team, he reaches her too");
        assert!(related(&pool, cyd, ada).await.unwrap());
        let found = reachable(&pool, ada).await.unwrap();
        assert_eq!(found[1].0.teams, ["finance"]);
        // A line from Ada to Dan, one way, for a while.
        let line = add_line(
            &pool,
            NewLine {
                from: ada,
                to: dan,
                both_ways: false,
                reason: "the audit",
                made_by: Some(bob),
                ends_at: Some("2999-01-01T00:00:00.000Z"),
                at: "2026-12-15T00:00:00.000Z",
            },
        )
        .await
        .unwrap()
        .unwrap();
        let found = reachable(&pool, ada).await.unwrap();
        let to_dan = found.iter().find(|(c, _)| c.id == dan).expect("dan");
        assert_eq!(
            to_dan.0.line.as_ref().map(|l| l.reason.as_str()),
            Some("the audit")
        );
        assert!(!ids(dan).await.contains(&ada), "one way");
        assert!(
            related(&pool, dan, ada).await.unwrap(),
            "but he answers her"
        );
        assert!(
            add_line(
                &pool,
                NewLine {
                    from: ada,
                    to: ada,
                    both_ways: false,
                    reason: "x",
                    made_by: None,
                    ends_at: None,
                    at: "2026-12-15T00:00:00.000Z",
                },
            )
            .await
            .unwrap()
            .is_none()
        );
        // Ending soon, reminded once; ended, it holds no more.
        let ending = lines_ending(&pool, "3000-01-01T00:00:00.000Z")
            .await
            .unwrap();
        assert_eq!(ending.len(), 1);
        assert!(line_reminded(&pool, &ending[0].id).await.unwrap());
        assert!(!line_reminded(&pool, &ending[0].id).await.unwrap(), "once");
        assert!(
            lines_ending(&pool, "3000-01-01T00:00:00.000Z")
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("UPDATE reach_lines SET ends_at = '2000-01-01T00:00:00.000Z' WHERE id = ?1")
            .bind(&line)
            .execute(&pool)
            .await
            .unwrap();
        assert!(!ids(ada).await.contains(&dan));
        let all = lines(&pool).await.unwrap();
        assert_eq!(
            (all.len(), all[0].holds, all[0].made_by.as_deref()),
            (1, false, Some("bob"))
        );
        assert!(remove_line(&pool, &line).await.unwrap().is_some());
        assert!(lines(&pool).await.unwrap().is_empty());
        // Both ways: each reaches the other; one reached by a list, by its
        // list alone; an ended line relates no one.
        let draw = async |from: UserId, to: UserId, both: bool, ends: Option<&str>| {
            add_line(
                &pool,
                NewLine {
                    from,
                    to,
                    both_ways: both,
                    reason: "the audit",
                    made_by: None,
                    ends_at: ends,
                    at: "2026-12-15T00:00:00.000Z",
                },
            )
            .await
            .unwrap()
            .unwrap()
        };
        draw(ada, dan, true, None).await;
        assert!(ids(dan).await.contains(&ada), "both ways");
        assert!(
            reached_by(&pool, ada)
                .await
                .unwrap()
                .iter()
                .any(|c| c.id == dan && c.line.as_ref().is_some_and(|l| l.until.is_none()))
        );
        let ended = draw(bob, dan, false, Some("2000-01-01T00:00:00.000Z")).await;
        assert!(!related(&pool, bob, dan).await.unwrap(), "{ended} ended");
        set_reach_list(
            &pool,
            ada,
            &ReachList {
                by_list: true,
                allowed: vec![bob],
            },
            "2026-12-15T00:00:01.000Z",
        )
        .await
        .unwrap();
        assert!(
            !ids(dan).await.contains(&ada),
            "a line does not pass a list"
        );
        assert!(
            !reached_by(&pool, ada)
                .await
                .unwrap()
                .iter()
                .any(|c| c.id == dan)
        );
        // Everyone reaches Cyd, in finance, open to all.
        let by: Vec<UserId> = reached_by(&pool, cyd)
            .await
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(by.len(), 3, "{by:?}");
        // Who left takes their lines along.
        logins::set_disabled(&pool, dan, true, false).await.unwrap();
        assert!(lines(&pool).await.unwrap().is_empty());
        assert!(!ids(ada).await.contains(&dan));
        assert!(
            add_line(
                &pool,
                NewLine {
                    from: bob,
                    to: dan,
                    both_ways: false,
                    reason: "x",
                    made_by: None,
                    ends_at: None,
                    at: "2026-12-15T00:00:00.000Z",
                },
            )
            .await
            .unwrap()
            .is_none(),
            "not to someone who left"
        );
    }

    #[tokio::test]
    async fn someone_reached_by_a_list_is_reached_by_those_on_it_alone() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cyd) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cyd").await,
        );
        for user in [ada, bob, cyd] {
            agent(&pool, user, "main").await;
        }
        team(&pool, "sales", &[ada, bob, cyd]).await;
        let reached = async |from: UserId| -> Vec<UserId> {
            reachable(&pool, from)
                .await
                .unwrap()
                .into_iter()
                .map(|(c, _)| c.id)
                .collect()
        };
        assert!(
            set_reach_list(
                &pool,
                bob,
                &ReachList {
                    by_list: true,
                    allowed: vec![cyd, bob],
                },
                "2026-12-15T00:00:00.000Z",
            )
            .await
            .unwrap()
        );
        assert_eq!(
            reach_list(&pool, bob).await.unwrap(),
            ReachList {
                by_list: true,
                allowed: vec![cyd],
            },
            "not oneself"
        );
        assert_eq!(reached(ada).await, [cyd], "not him");
        assert!(
            !contacts(&pool, ada)
                .await
                .unwrap()
                .iter()
                .any(|c| c.id == bob)
        );
        assert_eq!(reached(cyd).await, [ada, bob], "on his list");
        assert_eq!(
            reached(bob).await,
            [ada, cyd],
            "he reaches others as before"
        );
        // A task of Ada's to him stopped while she was kept out.
        let task = crate::repo::tasks::send(
            &pool,
            crate::repo::tasks::NewTask {
                from_user: ada,
                to_users: &[bob],
                agent: None,
                text: "the weekly report",
                due_at: None,
                remind_minutes: Some(15),
                remind_most: 8,
                notice: false,
            },
            chrono::Utc::now(),
        )
        .await
        .unwrap()
        .remove(0);
        assert!(
            crate::repo::tasks::stop_reminding(&pool, &task, chrono::Utc::now())
                .await
                .unwrap()
        );
        // Off, the list is kept and holds nothing back, and what stopped is
        // looked at again.
        set_reach_list(
            &pool,
            bob,
            &ReachList {
                by_list: false,
                allowed: vec![cyd],
            },
            "2026-12-15T00:00:01.000Z",
        )
        .await
        .unwrap();
        assert_eq!(reached(ada).await, [bob, cyd]);
        assert_eq!(reach_list(&pool, bob).await.unwrap().allowed, [cyd]);
        let task = crate::repo::tasks::find(&pool, &task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            task.next_remind_at.as_deref(),
            Some("2026-12-15T00:00:01.000Z")
        );
    }

    #[tokio::test]
    async fn someone_is_reached_through_the_agent_they_name_or_their_oldest() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob) = (person(&pool, "ada").await, person(&pool, "bob").await);
        assert!(main_agent(&pool, ada).await.expect("none").is_none());
        let first = agent(&pool, ada, "first").await;
        let second = agent(&pool, ada, "second").await;
        let theirs = agent(&pool, bob, "theirs").await;
        let main = async || main_agent(&pool, ada).await.unwrap().unwrap().id;
        assert_eq!(main().await, first);
        assert!(!set_main_agent(&pool, ada, theirs).await.expect("not hers"));
        assert!(set_main_agent(&pool, ada, second).await.expect("named"));
        assert_eq!(main().await, second);
        agents::delete(&pool, second).await.expect("deleted");
        assert_eq!(main().await, first);
    }

    #[tokio::test]
    async fn files_go_with_an_answer_while_it_is_prepared_by_the_agent_asked() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob) = (person(&pool, "ada").await, person(&pool, "bob").await);
        let (from, to) = (
            agent(&pool, ada, "main").await,
            agent(&pool, bob, "main").await,
        );
        let id = open(
            &pool,
            NewRequest {
                from_user: ada,
                from_agent: from,
                from_channel: None,
                from_chat: None,
                to_user: bob,
                to_agent: to,
                question: "the November figures",
                chain: None,
            },
            5,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            attach(&pool, &id, from, "o1", "x.xlsx", 10, 2)
                .await
                .unwrap()
                .is_none(),
            "not the agent asked"
        );
        for n in 0..2 {
            assert!(
                attach(&pool, &id, to, &format!("o{n}"), "november.xlsx", 10, 2)
                    .await
                    .unwrap()
                    .is_some()
            );
        }
        assert!(
            attach(&pool, &id, to, "o3", "more.xlsx", 10, 2)
                .await
                .unwrap()
                .is_none(),
            "two at most"
        );
        assert_eq!(files(&pool, &id).await.unwrap().len(), 2);
        set_waiting(&pool, &id, "here").await.unwrap();
        assert!(
            attach(&pool, &id, to, "o4", "late.xlsx", 10, 9)
                .await
                .unwrap()
                .is_none(),
            "prepared already"
        );
    }

    #[tokio::test]
    async fn what_was_asked_on_ends_with_what_it_was_asked_for() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cyd, dan) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cyd").await,
            person(&pool, "dan").await,
        );
        let (a, b, c) = (
            agent(&pool, ada, "main").await,
            agent(&pool, bob, "main").await,
            agent(&pool, cyd, "main").await,
        );
        let d = agent(&pool, dan, "main").await;
        let ask =
            async |from: UserId, by: AgentId, to: UserId, at: AgentId, chain: Option<Chain<'_>>| {
                open(
                    &pool,
                    NewRequest {
                        from_user: from,
                        from_agent: by,
                        from_channel: None,
                        from_chat: None,
                        to_user: to,
                        to_agent: at,
                        question: "q",
                        chain,
                    },
                    5,
                )
                .await
                .unwrap()
                .unwrap()
            };
        let first = ask(ada, a, bob, b, None).await;
        let on = ask(
            bob,
            b,
            cyd,
            c,
            Some(Chain {
                parent: &first,
                root: &first,
                depth: 1,
            }),
        )
        .await;
        let further = ask(
            cyd,
            c,
            dan,
            d,
            Some(Chain {
                parent: &on,
                root: &first,
                depth: 2,
            }),
        )
        .await;
        assert_eq!(children(&pool, &first).await.unwrap().len(), 1);
        assert_eq!(chain(&pool, &first).await.unwrap().len(), 3);
        let below = find(&pool, &further).await.unwrap().unwrap();
        assert_eq!((below.depth, below.for_name.as_deref()), (2, Some("ada")));
        assert!(below.held, "held for its owner to send");
        assert_eq!(
            payer(&pool, &further, d).await.unwrap(),
            None,
            "nobody pays for what is not sent yet"
        );
        let sees = async |user: UserId| {
            of_user(&pool, user)
                .await
                .unwrap()
                .iter()
                .any(|r| r.id == further)
        };
        assert!(!sees(dan).await, "not his to see before it is sent");
        assert!(sees(cyd).await);
        assert_eq!(waiting_for(&pool, cyd).await.unwrap(), 1);
        assert!(
            !release(&pool, &further, bob, None).await.unwrap(),
            "not his"
        );
        assert!(release(&pool, &further, cyd, Some("better")).await.unwrap());
        assert!(!find(&pool, &further).await.unwrap().unwrap().held);
        assert!(sees(dan).await, "sent, his");
        // Who asked first pays for the chain, while it is open.
        let payer_of = async |id: &str, agent: AgentId| payer(&pool, id, agent).await.unwrap();
        assert_eq!(
            payer_of(&further, d).await,
            Some((first.clone(), ada.to_string(), Some(a.to_string())))
        );
        assert_eq!(
            payer_of(&first, b).await,
            Some((first.clone(), ada.to_string(), Some(a.to_string())))
        );
        assert_eq!(payer_of(&further, c).await, None, "not the agent asked");
        assert!(set_waiting(&pool, &further, "here").await.unwrap());
        assert_eq!(
            payer_of(&further, d).await,
            None,
            "prepared, it waits for its owner: nothing more is spent on it"
        );
        // Not who asked first, nor anyone twice.
        let again = |to: UserId, at: AgentId| {
            open(
                &pool,
                NewRequest {
                    from_user: cyd,
                    from_agent: c,
                    from_channel: None,
                    from_chat: None,
                    to_user: to,
                    to_agent: at,
                    question: "q",
                    chain: Some(Chain {
                        parent: &on,
                        root: &first,
                        depth: 2,
                    }),
                },
                5,
            )
        };
        assert!(again(ada, a).await.unwrap().is_none());
        assert!(again(dan, d).await.unwrap().is_none());
        assert!(hand(&pool, &further).await.unwrap());
        assert!(!hand(&pool, &further).await.unwrap(), "once");
        assert!(close(&pool, &first, End::Withdrawn, None).await.unwrap());
        assert_eq!(payer_of(&further, d).await, None, "ended");
        for id in [&on, &further] {
            assert_eq!(find(&pool, id).await.unwrap().unwrap().state, "withdrawn");
        }

        // A chain asks as many as are sent; a restart ends it all the way down.
        let next = ask(ada, a, bob, b, None).await;
        let most = |parent: &str, depth: i64| {
            let (parent, root, pool) = (parent.to_string(), next.clone(), &pool);
            async move {
                let mut opened = Vec::new();
                for (to, at) in [(cyd, c), (dan, d)] {
                    opened.push(
                        open(
                            pool,
                            NewRequest {
                                from_user: bob,
                                from_agent: b,
                                from_channel: None,
                                from_chat: None,
                                to_user: to,
                                to_agent: at,
                                question: "q",
                                chain: Some(Chain {
                                    parent: &parent,
                                    root: &root,
                                    depth,
                                }),
                            },
                            5,
                        )
                        .await
                        .unwrap(),
                    );
                }
                opened
            }
        };
        let opened = most(&next, 1).await;
        assert!(opened.iter().all(Option::is_some), "no number caps a chain");
        let below = opened[0].clone().unwrap();
        assert!(release(&pool, &below, bob, None).await.unwrap());
        set_waiting(&pool, &below, "here").await.unwrap();
        close_unfinished(&pool).await.unwrap();
        assert_eq!(find(&pool, &next).await.unwrap().unwrap().state, "failed");
        assert_eq!(
            find(&pool, &below).await.unwrap().unwrap().state,
            "withdrawn"
        );
    }

    #[tokio::test]
    async fn a_request_ends_once_and_is_seen_by_both() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cyd) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cyd").await,
        );
        let (from, to) = (
            agent(&pool, ada, "main").await,
            agent(&pool, bob, "main").await,
        );
        let ask = async |question: &str| {
            open(
                &pool,
                NewRequest {
                    from_user: ada,
                    from_agent: from,
                    from_channel: Some("web"),
                    from_chat: Some("chat"),
                    to_user: bob,
                    to_agent: to,
                    question,
                    chain: None,
                },
                2,
            )
            .await
            .expect("db")
        };
        let first = ask("how many?").await.expect("kept");
        let second = ask("and now?").await.expect("kept");
        assert_eq!(ask("a third").await, None, "two are open");
        assert!(set_waiting(&pool, &first, "draft").await.expect("db"));
        assert!(!set_waiting(&pool, &first, "again").await.expect("db"));
        assert_eq!(waiting_for(&pool, bob).await.expect("db"), 1);
        assert_eq!(waiting_for(&pool, ada).await.expect("db"), 0);
        assert!(
            close(&pool, &first, End::Sent, Some("42"))
                .await
                .expect("db")
        );
        assert!(!close(&pool, &first, End::Refused, None).await.expect("db"));
        assert_eq!(close_unfinished(&pool).await.expect("db"), 1);
        let seen = find(&pool, &second).await.expect("db").expect("kept");
        assert_eq!(
            (seen.state.as_str(), seen.to_name.as_str()),
            ("failed", "bob")
        );
        for user in [ada, bob] {
            assert_eq!(of_user(&pool, user).await.expect("db").len(), 2);
        }
        assert!(of_user(&pool, cyd).await.expect("db").is_empty());
        assert_eq!(
            sent_before(&pool, ada, bob, "chat", 5).await.expect("db"),
            [("how many?".to_string(), "42".to_string())]
        );
        assert!(
            sent_before(&pool, ada, bob, "other", 5)
                .await
                .expect("db")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn what_was_given_stays_on_both_sides() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob, cyd) = (
            person(&pool, "ada").await,
            person(&pool, "bob").await,
            person(&pool, "cyd").await,
        );
        let (hers, his, theirs) = (
            agent(&pool, ada, "main").await,
            agent(&pool, bob, "main").await,
            agent(&pool, cyd, "main").await,
        );
        let ask = async |to: UserId, agent: AgentId| {
            let id = open(
                &pool,
                NewRequest {
                    from_user: ada,
                    from_agent: hers,
                    from_channel: None,
                    from_chat: None,
                    to_user: to,
                    to_agent: agent,
                    question: "q",
                    chain: None,
                },
                5,
            )
            .await
            .expect("db")
            .expect("kept");
            close(&pool, &id, End::Withdrawn, None).await.expect("db");
            id
        };
        let given = ask(bob, his).await;
        for _ in 0..KEPT + 5 {
            ask(cyd, theirs).await;
        }
        assert!(
            of_user(&pool, bob)
                .await
                .expect("db")
                .iter()
                .any(|r| r.id == given),
            "Bob keeps what he was asked"
        );
        agents::delete(&pool, his).await.expect("deleted");
        let kept = find(&pool, &given).await.expect("db").expect("kept");
        assert_eq!(kept.to_agent_id, None);
    }

    #[tokio::test]
    async fn whose_questions_go_unasked_is_kept_until_taken_back() {
        let pool = connect_in_memory().await.expect("pool");
        let (ada, bob) = (person(&pool, "ada").await, person(&pool, "bob").await);
        assert!(!allows(&pool, bob, ada).await.expect("db"));
        for _ in 0..2 {
            allow(&pool, bob, ada).await.expect("db");
        }
        assert!(allows(&pool, bob, ada).await.expect("db"));
        assert!(!allows(&pool, ada, bob).await.expect("db"), "one way");
        assert_eq!(
            allowed_by(&pool, bob).await.expect("db")[0].display_name,
            "ada"
        );
        assert!(disallow(&pool, bob, ada).await.expect("db"));
        assert!(!disallow(&pool, bob, ada).await.expect("db"));
    }
}
