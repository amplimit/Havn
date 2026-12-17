//! `lanting login {on,off,link,status}` — the dashboard's own login (issue
//! #453), and the accounts that use it. Straight to the gateway's database,
//! as `lanting user`: it is also the way back in for whoever is locked out. A
//! running gateway looks there at each request, so it holds at once. What is
//! done is in the audit log, as done by the gateway's first user, which the
//! host acts as.

use std::str::FromStr as _;

use anyhow::Context as _;
use lanting_core::UserId;
use lanting_db::DbError;
use lanting_db::repo::audit::{self, NewAuditEntry};
use lanting_db::repo::logins;
use lanting_db::repo::users::{self, User};

use crate::paths::{CliConfig, load_config};
use crate::user::open_db_pub;

/// Whether a proxy says who is calling; the gateway reads the variable too.
fn proxied(cfg: &CliConfig) -> bool {
    cfg.trust_header.enabled
        || std::env::var("LANTING_TRUST_HEADER")
            .is_ok_and(|v| ["1", "true", "TRUE"].contains(&v.as_str()))
}

/// The user `who` names: an id, or what they sign in with.
async fn find(pool: &sqlx::SqlitePool, who: &str) -> anyhow::Result<User> {
    let found = match UserId::from_str(who) {
        Ok(id) => users::find_by_id(pool, id).await?,
        Err(_) => logins::by_name(pool, who).await?.map(|(user, _)| user),
    };
    found.with_context(|| format!("nobody is called {who:?} here: see `lanting user list`"))
}

async fn note(pool: &sqlx::SqlitePool, action: &str, about: Option<&User>) -> anyhow::Result<()> {
    note_with(pool, action, about, serde_json::json!({ "on_host": true })).await
}

async fn note_with(
    pool: &sqlx::SqlitePool,
    action: &str,
    about: Option<&User>,
    mut details: serde_json::Value,
) -> anyhow::Result<()> {
    let host = users::ensure_default(pool).await?;
    details["on_host"] = true.into();
    if let Some(user) = about {
        details["user_id"] = user.id.to_string().into();
        details["name"] = user.external_id.clone().into();
    }
    let entry = NewAuditEntry {
        team_id: None,
        user_id: host.id,
        agent_id: None,
        action,
        details,
    };
    audit::record(pool, entry)
        .await
        .context("writing the audit log")?;
    Ok(())
}

/// Where the dashboard is opened: under the public names it is given, or on
/// this host.
fn addresses(cfg: &CliConfig) -> Vec<String> {
    let local = |origin: &str| {
        let host = origin.split_once("://").map_or(origin, |(_, rest)| rest);
        ["localhost", "127.", "[::1]"]
            .iter()
            .any(|name| host.starts_with(name))
    };
    let public: Vec<String> = cfg
        .allowed_origins
        .iter()
        .filter(|origin| !local(origin))
        .map(|origin| origin.trim_end_matches('/').to_string())
        .collect();
    if public.is_empty() {
        let listen = cfg.dashboard_listen.as_deref().unwrap_or("127.0.0.1:3000");
        vec![format!("http://{listen}")]
    } else {
        public
    }
}

fn print_link(cfg: &CliConfig, user: &User, token: &str) {
    println!(
        "{} chooses a password here, once and within 24 hours:",
        user.external_id.as_deref().unwrap_or(&user.display_name)
    );
    for address in addresses(cfg) {
        println!("  {address}/join#{token}");
    }
}

pub async fn on(name: &str) -> anyhow::Result<()> {
    let cfg = load_config()?;
    if proxied(&cfg) {
        anyhow::bail!(
            "trust_header is enabled: a proxy signs people in. The gateway uses one of the two"
        );
    }
    let pool = open_db_pub().await?;
    // The user this host acts as, whose the agents so far are.
    let user = users::ensure_default(&pool).await?;
    if user.disabled {
        let called = user.external_id.unwrap_or(user.display_name);
        anyhow::bail!(
            "the gateway's first user, {called}, is disabled, and would be its operator: \
             `lanting user enable {called}` first if that is right"
        );
    }
    logins::turn_on(&pool, user.id, name.trim(), None)
        .await
        .map_err(|e| match e {
            DbError::Conflict("users.external_id") => {
                anyhow::anyhow!("someone else here is called {name:?}")
            }
            DbError::Conflict("the name they have") => {
                let called = user.external_id.as_deref().unwrap_or_default();
                anyhow::anyhow!(
                    "the gateway's first user, whose the agents so far are, is called {called:?}: \
                     `lanting login on {called}`. To give them another name first, `lanting user \
                     set-external-id {} <name>`",
                    user.id
                )
            }
            e => e.into(),
        })?;
    let user = find(&pool, name.trim()).await?;
    note(&pool, "login.turned_on", Some(&user)).await?;
    println!("The dashboard asks for a login now.");
    if logins::password_hash(&pool, user.id).await?.is_some() {
        println!(
            "{name} has a password; `lanting login link {name}` gives a link to choose another."
        );
        return Ok(());
    }
    let token = logins::new_link(&pool, user.id).await?;
    note(&pool, "login.link_made", Some(&user)).await?;
    print_link(&cfg, &user, &token);
    Ok(())
}

pub async fn off() -> anyhow::Result<()> {
    let pool = open_db_pub().await?;
    if logins::turn_off(&pool).await? {
        note(&pool, "login.turned_off", None).await?;
        println!(
            "The dashboard asks for no login now: whoever can open it can do everything. \
             The accounts stay."
        );
    } else {
        println!("The dashboard asks for no login.");
    }
    Ok(())
}

pub async fn link(who: &str) -> anyhow::Result<()> {
    let cfg = load_config()?;
    let pool = open_db_pub().await?;
    if !logins::is_on(&pool).await? {
        anyhow::bail!("the dashboard asks for no login: `lanting login on <name>` turns it on");
    }
    let user = find(&pool, who).await?;
    let token = logins::new_link(&pool, user.id)
        .await
        .map_err(|e| match e {
            DbError::NotFound => anyhow::anyhow!(
                "{who} is disabled, or has no name to sign in with (`lanting user set-external-id`)"
            ),
            e => e.into(),
        })?;
    note(&pool, "login.link_made", Some(&user)).await?;
    print_link(&cfg, &user, &token);
    Ok(())
}

pub async fn status() -> anyhow::Result<()> {
    let pool = open_db_pub().await?;
    if !logins::is_on(&pool).await? {
        println!("The dashboard asks for no login.");
        return Ok(());
    }
    println!("The dashboard asks for a login.");
    for person in logins::people(&pool).await? {
        let mut about = Vec::new();
        if person.operator {
            about.push("operator");
        }
        if person.disabled {
            about.push("disabled");
        }
        if !person.has_password {
            about.push("no password yet");
        }
        println!(
            "{}  {:24}  {:24}  {}",
            person.id,
            person.name.as_deref().unwrap_or("-"),
            person.display_name,
            about.join(", ")
        );
    }
    Ok(())
}

/// `lanting user invite`.
pub async fn invite(name: &str, display_name: Option<&str>) -> anyhow::Result<()> {
    let name = name.trim();
    let cfg = load_config()?;
    let pool = open_db_pub().await?;
    if !logins::is_on(&pool).await? {
        anyhow::bail!("the dashboard asks for no login: `lanting login on <name>` turns it on");
    }
    if logins::by_name(&pool, name).await?.is_some() {
        anyhow::bail!(
            "someone here is called {name:?}: `lanting login link {name}` gives a new link"
        );
    }
    let user = users::create_with_id(
        &pool,
        UserId::new(),
        display_name.unwrap_or(name),
        Some(name),
    )
    .await?;
    note(&pool, "user.added", Some(&user)).await?;
    let token = logins::new_link(&pool, user.id).await?;
    note(&pool, "login.link_made", Some(&user)).await?;
    print_link(&cfg, &user, &token);
    Ok(())
}

/// `lanting user line add`.
pub async fn add_line(
    from: &str,
    to: &str,
    reason: &str,
    both: bool,
    days: i64,
) -> anyhow::Result<()> {
    use lanting_db::repo::person_requests::{NewLine, add_line as draw};
    let reason = reason.trim();
    if reason.is_empty() {
        anyhow::bail!("say why, with --reason");
    }
    if !(0..=3650).contains(&days) {
        anyhow::bail!("--days: 0 (no end) to 3650");
    }
    let pool = open_db_pub().await?;
    let (one, other) = (find(&pool, from).await?, find(&pool, to).await?);
    let now = chrono::Utc::now();
    let ends_at =
        (days > 0).then(|| lanting_db::repo::tasks::stamp(now + chrono::Duration::days(days)));
    let at = lanting_db::repo::tasks::stamp(now);
    let id = draw(
        &pool,
        NewLine {
            from: one.id,
            to: other.id,
            both_ways: both,
            reason,
            made_by: None,
            ends_at: ends_at.as_deref(),
            at: &at,
        },
    )
    .await?
    .context("a line goes between two people who are both here, not from someone to themselves")?;
    note_with(
        &pool,
        "user.line.added",
        Some(&one),
        serde_json::json!({
            "line": id,
            "to": other.id.to_string(),
            "both_ways": both,
            "ends_at": ends_at,
        }),
    )
    .await?;
    let way = if both { "and" } else { "reaches" };
    match ends_at {
        Some(end) => println!("{from} {way} {to} until {end} (line {id})."),
        None => println!("{from} {way} {to}, with no end (line {id})."),
    }
    Ok(())
}

/// `lanting user line list`.
pub async fn list_lines() -> anyhow::Result<()> {
    let pool = open_db_pub().await?;
    let lines = lanting_db::repo::person_requests::lines(&pool).await?;
    if lines.is_empty() {
        println!("(no lines)");
    }
    for l in lines {
        println!(
            "{}  {} {} {}  until {}{}{}  \"{}\"",
            l.id,
            l.from_name,
            if l.both_ways { "<->" } else { "->" },
            l.to_name,
            l.ends_at.as_deref().unwrap_or("no end"),
            if l.holds { "" } else { " (ended)" },
            if l.review {
                " (review: a team changed)"
            } else {
                ""
            },
            l.reason
        );
    }
    Ok(())
}

/// `lanting user line remove`.
pub async fn remove_line(id: &str) -> anyhow::Result<()> {
    let pool = open_db_pub().await?;
    let line = lanting_db::repo::person_requests::remove_line(&pool, id)
        .await?
        .with_context(|| format!("no line {id:?}: see `lanting user line list`"))?;
    note_with(
        &pool,
        "user.line.removed",
        None,
        serde_json::json!({ "line": id, "from": line.from_user_id, "to": line.to_user_id }),
    )
    .await?;
    println!("The line {} -> {} is gone.", line.from_name, line.to_name);
    Ok(())
}

/// `lanting user line keep`.
pub async fn keep_line(id: &str) -> anyhow::Result<()> {
    let pool = open_db_pub().await?;
    match lanting_db::repo::person_requests::keep_line(&pool, id).await? {
        None => anyhow::bail!("no line {id:?}: see `lanting user line list`"),
        Some(false) => println!("The line {id} is not up for review."),
        Some(true) => {
            note_with(
                &pool,
                "user.line.kept",
                None,
                serde_json::json!({ "line": id }),
            )
            .await?;
            println!("The line {id} stays as it is.");
        }
    }
    Ok(())
}

/// `lanting team lead`.
pub async fn lead_team(team: &str, who: Option<&str>) -> anyhow::Result<()> {
    let id = lanting_core::TeamId::from_str(team)
        .map_err(|_| anyhow::anyhow!("team id must be a UUID v7 (got {team:?})"))?;
    let pool = open_db_pub().await?;
    if lanting_db::repo::teams::find_by_id(&pool, id)
        .await?
        .is_none()
    {
        anyhow::bail!("no team {team}: see `lanting team list`");
    }
    let lead = match who {
        Some(who) => Some(find(&pool, who).await?),
        None => None,
    };
    if !lanting_db::repo::teams::set_lead(&pool, id, lead.as_ref().map(|l| l.id)).await? {
        anyhow::bail!(
            "{} is not one of team {team}'s people, or has left",
            who.unwrap_or("-")
        );
    }
    note_with(
        &pool,
        "team.lead_set",
        None,
        serde_json::json!({ "team_id": team, "lead": lead.as_ref().map(|l| l.id.to_string()) }),
    )
    .await?;
    match who {
        Some(who) => println!("{who} leads team {team} now."),
        None => println!("Team {team} has no lead now."),
    }
    Ok(())
}

/// `lanting team open`.
pub async fn open_team(team: &str, open: bool) -> anyhow::Result<()> {
    let id = lanting_core::TeamId::from_str(team)
        .map_err(|_| anyhow::anyhow!("team id must be a UUID v7 (got {team:?})"))?;
    let pool = open_db_pub().await?;
    if !lanting_db::repo::teams::set_open(&pool, id, open).await? {
        anyhow::bail!("no team {team}: see `lanting team list`");
    }
    note_with(
        &pool,
        "team.opened",
        None,
        serde_json::json!({ "team_id": team, "open": open }),
    )
    .await?;
    if open {
        println!("Everyone reaches the people of team {team} now.");
    } else {
        println!("Only the people of team {team} reach each other again.");
    }
    Ok(())
}

/// `lanting user reach`.
pub async fn reach(who: &str, only: Option<Vec<String>>, off: bool) -> anyhow::Result<()> {
    use lanting_db::repo::person_requests::{ReachList, reach_list, set_reach_list};
    let pool = open_db_pub().await?;
    let user = find(&pool, who).await?;
    let changing = only.is_some() || off;
    let list = match (only, off) {
        (Some(names), _) => {
            let mut allowed = Vec::new();
            for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
                let one = find(&pool, name).await?;
                if one.id != user.id && !allowed.contains(&one.id) {
                    allowed.push(one.id);
                }
            }
            ReachList {
                by_list: true,
                allowed,
            }
        }
        (None, true) => ReachList {
            by_list: false,
            ..reach_list(&pool, user.id).await?
        },
        (None, false) => reach_list(&pool, user.id).await?,
    };
    if changing {
        let at = lanting_db::repo::tasks::stamp(chrono::Utc::now());
        set_reach_list(&pool, user.id, &list, &at).await?;
        let kept = reach_list(&pool, user.id).await?;
        note_with(
            &pool,
            "user.reach_list.updated",
            Some(&user),
            serde_json::json!({
                "by_list": kept.by_list,
                "allowed": kept.allowed.iter().map(ToString::to_string).collect::<Vec<_>>(),
            }),
        )
        .await?;
    }
    let kept = reach_list(&pool, user.id).await?;
    let mut names = Vec::new();
    for id in &kept.allowed {
        if let Some(one) = users::find_by_id(&pool, *id).await? {
            names.push(one.external_id.unwrap_or(one.display_name));
        }
    }
    if kept.by_list {
        if names.is_empty() {
            println!(
                "Nobody reaches {who}: nobody asks them, hands them tasks or sends them notices."
            );
        } else {
            println!(
                "Only {} reach {who}: ask them, hand them tasks or send them notices.",
                names.join(", ")
            );
        }
    } else {
        println!("The people of {who}'s teams reach them.");
        if !names.is_empty() {
            println!("Kept for `--only`: {}.", names.join(", "));
        }
    }
    Ok(())
}

/// `lanting user disable` and `enable`.
pub async fn set_disabled(who: &str, disabled: bool) -> anyhow::Result<()> {
    let proxied = proxied(&load_config()?);
    let pool = open_db_pub().await?;
    let user = find(&pool, who).await?;
    logins::set_disabled(&pool, user.id, disabled, proxied)
        .await
        .map_err(|e| match e {
            DbError::Conflict(_) => anyhow::anyhow!(
                "{who} is the gateway's first user, which this host acts as: not disabled"
            ),
            e => e.into(),
        })?;
    let action = if disabled {
        "user.disabled"
    } else {
        "user.enabled"
    };
    note(&pool, action, Some(&user)).await?;
    if disabled {
        println!(
            "{who} is signed out and cannot sign in; a running gateway stops their agents within \
             a minute. Nothing is deleted."
        );
    } else {
        println!("{who} can sign in again; their agents start when they are used.");
    }
    Ok(())
}

/// `lanting user operator`.
pub async fn set_operator(who: &str, operator: bool) -> anyhow::Result<()> {
    let pool = open_db_pub().await?;
    let user = find(&pool, who).await?;
    logins::set_operator(&pool, user.id, operator)
        .await
        .map_err(|e| match e {
            DbError::Conflict(_) => anyhow::anyhow!(
                "{who} is the gateway's first user, which this host acts as: stays an operator"
            ),
            e => e.into(),
        })?;
    let action = if operator {
        "user.operator_made"
    } else {
        "user.operator_removed"
    };
    note(&pool, action, Some(&user)).await?;
    if operator {
        println!("{who} may change the gateway's own settings on the dashboard.");
    } else {
        println!("{who} may no longer change the gateway's own settings.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_at_the_public_name_or_on_this_host() {
        let mut cfg = CliConfig::default();
        assert_eq!(addresses(&cfg), ["http://127.0.0.1:3000"]);
        cfg.dashboard_listen = Some("127.0.0.1:8102".into());
        cfg.allowed_origins = vec!["http://localhost:3001".into()];
        assert_eq!(addresses(&cfg), ["http://127.0.0.1:8102"]);
        cfg.allowed_origins
            .push("https://lanting.example.com/".into());
        assert_eq!(addresses(&cfg), ["https://lanting.example.com"]);
    }
}
