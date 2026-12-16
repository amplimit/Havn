//! Teams repository (spec §5.1).
//!
//! A `team` groups users for shared agents, shared credentials, and a
//! single audit log. Membership is mediated by [`super::team_memberships`];
//! per-team policy lives in [`super::roles`]. Both repos cascade DELETE
//! through here so dropping a team cleans up its memberships and roles
//! without orphaned rows.

use chrono::{DateTime, Utc};
use havn_core::{TeamId, UserId};
use sqlx::SqlitePool;

use crate::repo::parse_db_uuid;
use crate::{DbError, Result};

#[derive(Debug, Clone)]
pub struct Team {
    pub id: TeamId,
    pub name: String,
    pub created_at: DateTime<Utc>,
    /// Everyone reaches its people (issue #459): accounting, IT.
    pub open_to_all: bool,
    /// One of its people who leads it (issue #459).
    pub lead: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NewTeam<'a> {
    pub name: &'a str,
}

pub async fn create(pool: &SqlitePool, new: NewTeam<'_>) -> Result<Team> {
    let id = TeamId::new();
    sqlx::query("INSERT INTO teams (id, name) VALUES (?1, ?2)")
        .bind(id.to_string())
        .bind(new.name)
        .execute(pool)
        .await?;
    find_by_id(pool, id).await?.ok_or(DbError::NotFound)
}

pub async fn find_by_id(pool: &SqlitePool, id: TeamId) -> Result<Option<Team>> {
    let row: Option<TeamRow> = sqlx::query_as::<_, TeamRow>(
        "SELECT id, name, created_at, open_to_all, lead_user_id FROM teams WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(pool)
    .await?;
    row.map(Team::try_from).transpose()
}

/// Every team in the system, oldest first. Used by the admin dashboard
/// landing page; small enough that pagination isn't worth it.
pub async fn list_all(pool: &SqlitePool) -> Result<Vec<Team>> {
    let rows: Vec<TeamRow> = sqlx::query_as::<_, TeamRow>(
        "SELECT id, name, created_at, open_to_all, lead_user_id FROM teams ORDER BY created_at",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(Team::try_from).collect()
}

/// Rename a team. Idempotent if the new name matches the current.
pub async fn rename(pool: &SqlitePool, id: TeamId, name: &str) -> Result<Team> {
    let res = sqlx::query("UPDATE teams SET name = ?1 WHERE id = ?2")
        .bind(name)
        .bind(id.to_string())
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    find_by_id(pool, id).await?.ok_or(DbError::NotFound)
}

/// Open team `id` to everyone, or not: whether there is one.
pub async fn set_open(pool: &SqlitePool, id: TeamId, open: bool) -> Result<bool> {
    let res = sqlx::query("UPDATE teams SET open_to_all = ?2 WHERE id = ?1")
        .bind(id.to_string())
        .bind(open)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() == 1)
}

/// Make `lead`, one of team `id`'s people who has not left, its lead, or
/// none: whether it is a team and they are in it.
pub async fn set_lead(pool: &SqlitePool, id: TeamId, lead: Option<UserId>) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE teams SET lead_user_id = ?2 WHERE id = ?1 AND (?2 IS NULL OR EXISTS \
         (SELECT 1 FROM team_memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.team_id = ?1 AND m.user_id = ?2 AND u.disabled_at IS NULL))",
    )
    .bind(id.to_string())
    .bind(lead.map(|l| l.to_string()))
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// A team as the tree of teams has it (issue #459).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeTeam {
    pub id: String,
    pub name: String,
    pub open_to_all: bool,
    /// Its lead, id and name.
    pub lead: Option<(String, String)>,
    /// Its people who are there, id and name.
    pub people: Vec<(String, String)>,
    /// The teams its lead is in besides: those it is under.
    pub under: Vec<String>,
}

/// The teams as a tree: each with its lead and people, and the teams it is
/// under, which its lead is in. The teams say it all; nothing is kept of it.
pub async fn tree(pool: &SqlitePool) -> Result<Vec<TreeTeam>> {
    let teams = list_all(pool).await?;
    let members: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT m.team_id, u.id, u.display_name FROM team_memberships m \
         JOIN users u ON u.id = m.user_id WHERE u.disabled_at IS NULL \
         ORDER BY u.display_name, u.id",
    )
    .fetch_all(pool)
    .await?;
    let mut out: Vec<TreeTeam> = teams
        .iter()
        .map(|t| {
            let id = t.id.to_string();
            let people: Vec<(String, String)> = members
                .iter()
                .filter(|(team, _, _)| *team == id)
                .map(|(_, user, name)| (user.clone(), name.clone()))
                .collect();
            let lead = t
                .lead
                .as_ref()
                .and_then(|l| people.iter().find(|(user, _)| user == l).cloned());
            TreeTeam {
                id,
                name: t.name.clone(),
                open_to_all: t.open_to_all,
                lead,
                people,
                under: Vec::new(),
            }
        })
        .collect();
    let leads: Vec<(usize, String)> = out
        .iter()
        .enumerate()
        .filter_map(|(at, t)| t.lead.as_ref().map(|(lead, _)| (at, lead.clone())))
        .collect();
    for (at, lead) in leads {
        let mine = out[at].id.clone();
        out[at].under = members
            .iter()
            .filter(|(team, user, _)| *user == lead && *team != mine)
            .map(|(team, _, _)| team.clone())
            .collect();
    }
    Ok(out)
}

/// Hard-delete. Cascades through `roles` and `team_memberships`, sets
/// `agents.team_id`/`audit_log.team_id` to NULL, and
/// deletes the team's credentials (a trigger of migration 0032, as
/// `credentials.scope_id` has no foreign key). Caller should warn the user
/// before invoking.
pub async fn delete(pool: &SqlitePool, id: TeamId) -> Result<()> {
    let res = sqlx::query("DELETE FROM teams WHERE id = ?1")
        .bind(id.to_string())
        .execute(pool)
        .await?;
    if res.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

#[derive(Debug, sqlx::FromRow)]
struct TeamRow {
    id: String,
    name: String,
    created_at: DateTime<Utc>,
    open_to_all: bool,
    lead_user_id: Option<String>,
}

impl TryFrom<TeamRow> for Team {
    type Error = DbError;
    fn try_from(r: TeamRow) -> Result<Self> {
        Ok(Self {
            id: TeamId::from_uuid(parse_db_uuid(&r.id, "teams.id")?),
            name: r.name,
            created_at: r.created_at,
            open_to_all: r.open_to_all,
            lead: r.lead_user_id,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::connect_in_memory;

    #[tokio::test]
    async fn create_then_round_trip() {
        let pool = connect_in_memory().await.expect("db");
        let t = create(
            &pool,
            NewTeam {
                name: "engineering",
            },
        )
        .await
        .expect("create");
        let by_id = find_by_id(&pool, t.id).await.expect("find").expect("some");
        assert_eq!(by_id.name, "engineering");
        assert_eq!(by_id.id, t.id);
    }

    #[tokio::test]
    async fn list_all_returns_oldest_first() {
        let pool = connect_in_memory().await.expect("db");
        for n in ["a", "b", "c"] {
            create(&pool, NewTeam { name: n }).await.expect("create");
        }
        let teams = list_all(&pool).await.expect("list");
        assert_eq!(teams.len(), 3);
        assert_eq!(teams[0].name, "a");
        assert_eq!(teams[2].name, "c");
    }

    #[tokio::test]
    async fn rename_updates_name() {
        let pool = connect_in_memory().await.expect("db");
        let t = create(&pool, NewTeam { name: "old" })
            .await
            .expect("create");
        let renamed = rename(&pool, t.id, "new").await.expect("rename");
        assert_eq!(renamed.name, "new");
    }

    #[tokio::test]
    async fn delete_then_find_returns_none() {
        let pool = connect_in_memory().await.expect("db");
        let t = create(&pool, NewTeam { name: "doomed" })
            .await
            .expect("create");
        delete(&pool, t.id).await.expect("delete");
        assert!(find_by_id(&pool, t.id).await.expect("find").is_none());
    }
}
