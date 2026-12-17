//! Who signs in to the dashboard (issue #453): the accounts are the users,
//! with a password, an operator's mark and whether they left; the browsers
//! signed in; and the links by which a person chooses a password.
//!
//! Secrets are kept as they come in from the caller: a password as the hash
//! the gateway made of it, a token here as its SHA-256.

use lanting_core::UserId;
use sha2::{Digest as _, Sha256};
use sqlx::SqlitePool;

use crate::repo::users::{self, User};
use crate::{DbError, Result};

/// A browser not used for this long is signed out.
pub const SESSION_SECS: i64 = 30 * 24 * 60 * 60;
/// How long a link is good.
pub const LINK_SECS: i64 = 24 * 60 * 60;
/// Browsers of someone's that are remembered at most.
const BROWSERS: i64 = 20;
/// Everything that lets a browser in, or knows it.
const LETS_IN: [&str; 3] = ["login_sessions", "login_links", "login_browsers"];
/// `last_used_at` is written this often at most.
const NOTE_SECS: i64 = 60;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A new secret for a cookie or a link: 32 random bytes, in hex.
///
/// # Errors
///
/// When the system gives no random bytes.
pub fn new_token() -> Result<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| DbError::Random(e.to_string()))?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// Whether the dashboard asks for a login.
pub async fn is_on(pool: &SqlitePool) -> Result<bool> {
    Ok(sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM login_on)")
        .fetch_one(pool)
        .await?)
}

/// Have the dashboard ask for a login. `user`, an operator from then on,
/// signs in as `name`, with the password of `password_hash` when there is
/// one, and is shown by it when they were only called `lanting` so far. Someone
/// who has a name keeps it: under another their agents could become someone
/// else's.
pub async fn turn_on(
    pool: &SqlitePool,
    user: UserId,
    name: &str,
    password_hash: Option<&str>,
) -> Result<()> {
    users::check_external_id(Some(name))?;
    let mut tx = pool.begin().await?;
    let called: Option<Option<String>> =
        sqlx::query_scalar("SELECT external_id FROM users WHERE id = ?1")
            .bind(user.to_string())
            .fetch_optional(&mut *tx)
            .await?;
    if called.flatten().is_some_and(|called| called != name) {
        return Err(DbError::Conflict("the name they have"));
    }
    let done = sqlx::query(
        "UPDATE users SET external_id = ?2, password_hash = COALESCE(?3, password_hash), \
         display_name = CASE display_name WHEN 'lanting' THEN ?2 ELSE display_name END, \
         operator = 1, disabled_at = NULL WHERE id = ?1",
    )
    .bind(user.to_string())
    .bind(name)
    .bind(password_hash)
    .execute(&mut *tx)
    .await
    .map_err(users::unique_violation)?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    sqlx::query("INSERT OR IGNORE INTO login_on (id) VALUES (1)")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Have it ask for none: every browser is signed out and every link void.
/// The accounts and their passwords stay. Whether it was on.
pub async fn turn_off(pool: &SqlitePool) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let was = sqlx::query("DELETE FROM login_on")
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    for table in LETS_IN {
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(was)
}

/// Whoever signs in as `name`, and the hash of their password when they
/// have one: exactly that name, or else the only one that differs in case
/// alone, as phones write one.
pub async fn by_name(pool: &SqlitePool, name: &str) -> Result<Option<(User, Option<String>)>> {
    let user = match users::find_by_external_id(pool, name).await? {
        Some(user) => user,
        None => {
            let alike: Vec<String> = sqlx::query_scalar(
                "SELECT external_id FROM users WHERE external_id = ?1 COLLATE NOCASE LIMIT 2",
            )
            .bind(name)
            .fetch_all(pool)
            .await?;
            let [only] = alike.as_slice() else {
                return Ok(None);
            };
            match users::find_by_external_id(pool, only).await? {
                Some(user) => user,
                None => return Ok(None),
            }
        }
    };
    let hash = password_hash(pool, user.id).await?;
    Ok(Some((user, hash)))
}

pub async fn password_hash(pool: &SqlitePool, user: UserId) -> Result<Option<String>> {
    let hash: Option<Option<String>> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?1")
            .bind(user.to_string())
            .fetch_optional(pool)
            .await?;
    hash.ok_or(DbError::NotFound)
}

/// The browser something is done from: what it is not signed out of, nor
/// forgotten.
#[derive(Debug, Clone, Copy, Default)]
pub struct Here<'a> {
    /// Its session's id.
    pub session: Option<&'a str>,
    /// What it is known by.
    pub browser: Option<&'a str>,
}

/// Change `user`'s password, and sign out their browsers but the one `here`.
/// [`DbError::NotFound`] when it is not the one of hash `present` any more:
/// whoever knew that one does not change it after it was changed.
pub async fn set_password(
    pool: &SqlitePool,
    user: UserId,
    present: &str,
    password_hash: &str,
    here: Here<'_>,
) -> Result<()> {
    let mut tx = pool.begin().await?;
    let done =
        sqlx::query("UPDATE users SET password_hash = ?3 WHERE id = ?1 AND password_hash = ?2")
            .bind(user.to_string())
            .bind(present)
            .bind(password_hash)
            .execute(&mut *tx)
            .await?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    sqlx::query("DELETE FROM login_sessions WHERE user_id = ?1 AND id IS NOT ?2")
        .bind(user.to_string())
        .bind(here.session)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM login_links WHERE user_id = ?1")
        .bind(user.to_string())
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM login_browsers WHERE user_id = ?1 AND token_hash IS NOT ?2")
        .bind(user.to_string())
        .bind(here.browser.map(hash))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// A browser signed in.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Session {
    pub id: String,
    /// What its `User-Agent` says.
    pub browser: String,
    pub created_at: i64,
    pub last_used_at: i64,
}

/// Sign `user` in on `browser`, by the password of hash `present`: the token
/// for its cookie. [`DbError::NotFound`] when they left, or that is not their
/// password any more.
pub async fn sign_in(
    pool: &SqlitePool,
    user: UserId,
    present: &str,
    browser: &str,
) -> Result<String> {
    let token = new_token()?;
    let now = now();
    sqlx::query("DELETE FROM login_sessions WHERE last_used_at <= ?1")
        .bind(now - SESSION_SECS)
        .execute(pool)
        .await?;
    // Not one who left, or changed it, while the password was checked.
    let done = sqlx::query(
        "INSERT INTO login_sessions (id, token_hash, user_id, browser, created_at, last_used_at) \
         SELECT ?1, ?2, id, ?4, ?5, ?5 FROM users \
         WHERE id = ?3 AND disabled_at IS NULL AND password_hash = ?6",
    )
    .bind(uuid::Uuid::now_v7().to_string())
    .bind(hash(&token))
    .bind(user.to_string())
    .bind(browser)
    .bind(now)
    .bind(present)
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(token)
}

/// Whether `user` signed in before on the browser that holds `token`.
pub async fn knows_browser(pool: &SqlitePool, user: UserId, token: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM login_browsers WHERE token_hash = ?1 AND user_id = ?2)",
    )
    .bind(hash(token))
    .bind(user.to_string())
    .fetch_one(pool)
    .await?)
}

/// Remember the browser `user` signed in on by the password of hash
/// `present`: the token for its cookie, unless it is known by `before`.
pub async fn remember_browser(
    pool: &SqlitePool,
    user: UserId,
    present: &str,
    before: Option<&str>,
) -> Result<Option<String>> {
    if let Some(before) = before {
        let used = sqlx::query(
            "UPDATE login_browsers SET last_used_at = ?3 WHERE token_hash = ?1 AND user_id = ?2",
        )
        .bind(hash(before))
        .bind(user.to_string())
        .bind(now())
        .execute(pool)
        .await?;
        if used.rows_affected() > 0 {
            return Ok(None);
        }
    }
    let token = new_token()?;
    let mut tx = pool.begin().await?;
    // Not by a password that was changed meanwhile.
    let done = sqlx::query(
        "INSERT INTO login_browsers (token_hash, user_id, last_used_at) \
         SELECT ?1, id, ?3 FROM users WHERE id = ?2 AND password_hash = ?4",
    )
    .bind(hash(&token))
    .bind(user.to_string())
    .bind(now())
    .bind(present)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM login_browsers WHERE user_id = ?1 AND token_hash NOT IN \
         (SELECT token_hash FROM login_browsers WHERE user_id = ?1 \
          ORDER BY last_used_at DESC, rowid DESC LIMIT ?2)",
    )
    .bind(user.to_string())
    .bind(BROWSERS)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((done.rows_affected() > 0).then_some(token))
}

/// Whose browser holds `token`, and its session's id, unless it is signed
/// out, was not used for [`SESSION_SECS`], or its user left.
pub async fn signed_in(pool: &SqlitePool, token: &str) -> Result<Option<(String, User)>> {
    let now = now();
    let found: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT s.id, s.user_id, s.last_used_at FROM login_sessions s \
         JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = ?1 AND s.last_used_at > ?2 AND u.disabled_at IS NULL",
    )
    .bind(hash(token))
    .bind(now - SESSION_SECS)
    .fetch_optional(pool)
    .await?;
    let Some((session, user, last)) = found else {
        return Ok(None);
    };
    if last + NOTE_SECS <= now
        && let Err(e) = sqlx::query("UPDATE login_sessions SET last_used_at = ?2 WHERE id = ?1")
            .bind(&session)
            .bind(now)
            .execute(pool)
            .await
    {
        tracing::warn!(error = %e, "could not note that a browser was used");
    }
    let user = UserId::from_uuid(crate::repo::parse_db_uuid(&user, "login_sessions.user_id")?);
    Ok(users::find_by_id(pool, user)
        .await?
        .map(|user| (session, user)))
}

/// Whether session `id` is still one, as [`signed_in`] tells.
pub async fn is_signed_in(pool: &SqlitePool, id: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM login_sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.id = ?1 AND s.last_used_at > ?2 AND u.disabled_at IS NULL)",
    )
    .bind(id)
    .bind(now() - SESSION_SECS)
    .fetch_one(pool)
    .await?)
}

pub async fn sessions(pool: &SqlitePool, user: UserId) -> Result<Vec<Session>> {
    Ok(sqlx::query_as(
        "SELECT id, browser, created_at, last_used_at FROM login_sessions \
         WHERE user_id = ?1 AND last_used_at > ?2 ORDER BY last_used_at DESC",
    )
    .bind(user.to_string())
    .bind(now() - SESSION_SECS)
    .fetch_all(pool)
    .await?)
}

/// Sign out `user`'s browser `session`. Whether it was signed in.
pub async fn sign_out(pool: &SqlitePool, user: UserId, session: &str) -> Result<bool> {
    let done = sqlx::query("DELETE FROM login_sessions WHERE user_id = ?1 AND id = ?2")
        .bind(user.to_string())
        .bind(session)
        .execute(pool)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Sign out `user`'s browsers but `keep`: how many.
pub async fn sign_out_others(pool: &SqlitePool, user: UserId, keep: Option<&str>) -> Result<u64> {
    let done = sqlx::query("DELETE FROM login_sessions WHERE user_id = ?1 AND id IS NOT ?2")
        .bind(user.to_string())
        .bind(keep)
        .execute(pool)
        .await?;
    Ok(done.rows_affected())
}

/// A link by which `user` chooses a password: its token. The one they had is
/// void.
pub async fn new_link(pool: &SqlitePool, user: UserId) -> Result<String> {
    let token = new_token()?;
    let done = sqlx::query(
        "INSERT INTO login_links (user_id, token_hash, expires_at) \
         SELECT id, ?2, ?3 FROM users \
         WHERE id = ?1 AND disabled_at IS NULL AND external_id IS NOT NULL \
         ON CONFLICT (user_id) DO UPDATE SET \
         token_hash = excluded.token_hash, expires_at = excluded.expires_at",
    )
    .bind(user.to_string())
    .bind(hash(&token))
    .bind(now() + LINK_SECS)
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(token)
}

/// Whose link `token` is, while it is good.
pub async fn link_user(pool: &SqlitePool, token: &str) -> Result<Option<User>> {
    let user: Option<String> = sqlx::query_scalar(
        "SELECT l.user_id FROM login_links l JOIN users u ON u.id = l.user_id \
         WHERE l.token_hash = ?1 AND l.expires_at > ?2 AND u.disabled_at IS NULL",
    )
    .bind(hash(token))
    .bind(now())
    .fetch_optional(pool)
    .await?;
    let Some(user) = user else {
        return Ok(None);
    };
    let user = UserId::from_uuid(crate::repo::parse_db_uuid(&user, "login_links.user_id")?);
    users::find_by_id(pool, user).await
}

/// Use up link `token`: whose it was, with the password of `password_hash`
/// and signed out everywhere. `None` when it is not good (any more).
pub async fn use_link(pool: &SqlitePool, token: &str, password_hash: &str) -> Result<Option<User>> {
    let Some(user) = link_user(pool, token).await? else {
        return Ok(None);
    };
    let mut tx = pool.begin().await?;
    // Whoever deletes it has it.
    let used = sqlx::query("DELETE FROM login_links WHERE token_hash = ?1")
        .bind(hash(token))
        .execute(&mut *tx)
        .await?;
    if used.rows_affected() == 0 {
        return Ok(None);
    }
    sqlx::query("UPDATE users SET password_hash = ?2 WHERE id = ?1")
        .bind(user.id.to_string())
        .bind(password_hash)
        .execute(&mut *tx)
        .await?;
    for table in ["login_sessions", "login_browsers"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE user_id = ?1"
        )))
        .bind(user.id.to_string())
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Some(user))
}

/// Someone with an account, as the operator sees them.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Person {
    pub id: String,
    pub name: Option<String>,
    pub display_name: String,
    pub operator: bool,
    pub disabled: bool,
    pub has_password: bool,
    /// When the link they were given ends, while it does not.
    pub link_until: Option<i64>,
    pub agents: i64,
    pub last_seen_at: Option<i64>,
}

pub async fn people(pool: &SqlitePool) -> Result<Vec<Person>> {
    Ok(sqlx::query_as(
        "SELECT u.id, u.external_id AS name, u.display_name, u.operator, \
         u.disabled_at IS NOT NULL AS disabled, u.password_hash IS NOT NULL AS has_password, \
         (SELECT expires_at FROM login_links l WHERE l.user_id = u.id AND l.expires_at > ?1) \
           AS link_until, \
         (SELECT COUNT(*) FROM agents a WHERE a.owner_id = u.id) AS agents, \
         (SELECT MAX(last_used_at) FROM login_sessions s WHERE s.user_id = u.id) AS last_seen_at \
         FROM users u ORDER BY u.created_at, u.id",
    )
    .bind(now())
    .fetch_all(pool)
    .await?)
}

/// Whether `user` may change what is the whole gateway's. Not one who left.
pub async fn is_operator(pool: &SqlitePool, user: UserId) -> Result<bool> {
    let operator: Option<bool> =
        sqlx::query_scalar("SELECT operator AND disabled_at IS NULL FROM users WHERE id = ?1")
            .bind(user.to_string())
            .fetch_optional(pool)
            .await?;
    operator.ok_or(DbError::NotFound)
}

/// The user the gateway's host acts as, and whoever opens a dashboard that
/// asks for no login: the first operator, as [`users::ensure_default`] tells.
pub async fn host_user(pool: &SqlitePool) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT id FROM users ORDER BY operator DESC, created_at, id LIMIT 1")
            .fetch_optional(pool)
            .await?,
    )
}

/// Make `user` an operator, or one no longer: never the one the host acts as.
pub async fn set_operator(pool: &SqlitePool, user: UserId, operator: bool) -> Result<()> {
    if !operator && host_user(pool).await?.as_deref() == Some(user.to_string().as_str()) {
        return Err(DbError::Conflict("the gateway's first user"));
    }
    change(
        pool,
        "UPDATE users SET operator = ?2 WHERE id = ?1",
        user,
        operator,
    )
    .await
}

/// Note that `user` left, or is back. One who left is signed out and their
/// link void. Never the one the host acts as, unless it acts as nobody: where
/// a proxy says who is calling (`proxied`).
pub async fn set_disabled(
    pool: &SqlitePool,
    user: UserId,
    disabled: bool,
    proxied: bool,
) -> Result<()> {
    if disabled && !proxied && host_user(pool).await?.as_deref() == Some(user.to_string().as_str())
    {
        return Err(DbError::Conflict("the gateway's first user"));
    }
    change(
        pool,
        "UPDATE users SET disabled_at = \
         CASE WHEN ?2 THEN COALESCE(disabled_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')) END \
         WHERE id = ?1",
        user,
        disabled,
    )
    .await?;
    if disabled {
        for table in LETS_IN {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE user_id = ?1"
            )))
            .bind(user.to_string())
            .execute(pool)
            .await?;
        }
        // Who leaves takes their lines along (issue #459): back, they are
        // drawn again if wanted.
        sqlx::query("DELETE FROM reach_lines WHERE from_user_id = ?1 OR to_user_id = ?1")
            .bind(user.to_string())
            .execute(pool)
            .await?;
        // And leads no team: back, they are named again if wanted.
        sqlx::query("UPDATE teams SET lead_user_id = NULL WHERE lead_user_id = ?1")
            .bind(user.to_string())
            .execute(pool)
            .await?;
    }
    Ok(())
}

async fn change(pool: &SqlitePool, sql: &'static str, user: UserId, to: bool) -> Result<()> {
    let done = sqlx::query(sql)
        .bind(user.to_string())
        .bind(to)
        .execute(pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// The agents that are to run though their owner left.
pub async fn agents_of_the_disabled(pool: &SqlitePool) -> Result<Vec<(String, String)>> {
    Ok(sqlx::query_as(
        "SELECT a.id, a.owner_id FROM agents a JOIN users u ON u.id = a.owner_id \
         WHERE u.disabled_at IS NOT NULL AND a.status = 'running'",
    )
    .fetch_all(pool)
    .await?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    async fn two(pool: &SqlitePool) -> (UserId, UserId) {
        let first = users::ensure_default(pool).await.unwrap().id;
        let second = UserId::new();
        users::create_with_id(pool, second, "Bob", Some("bob"))
            .await
            .unwrap();
        sqlx::query("UPDATE users SET password_hash = 'h' WHERE id = ?1")
            .bind(second.to_string())
            .execute(pool)
            .await
            .unwrap();
        (first, second)
    }

    #[tokio::test]
    async fn the_first_user_is_the_operator_and_stays() {
        let pool = crate::connect_in_memory().await.unwrap();
        let (first, second) = two(&pool).await;
        assert!(is_operator(&pool, first).await.unwrap());
        assert!(!is_operator(&pool, second).await.unwrap());
        assert!(set_operator(&pool, first, false).await.is_err());
        assert!(set_disabled(&pool, first, true, false).await.is_err());
        set_operator(&pool, second, true).await.unwrap();
        assert!(is_operator(&pool, second).await.unwrap());
        set_disabled(&pool, second, true, false).await.unwrap();
        assert!(!is_operator(&pool, second).await.unwrap(), "left");
        set_disabled(&pool, first, true, true).await.unwrap();
    }

    #[tokio::test]
    async fn a_login_is_turned_on_with_a_name_and_off_with_everyone_out() {
        let pool = crate::connect_in_memory().await.unwrap();
        let (first, second) = two(&pool).await;
        assert!(!is_on(&pool).await.unwrap());
        assert!(
            turn_on(&pool, first, "bob", None).await.is_err(),
            "taken by another"
        );
        assert!(!is_on(&pool).await.unwrap(), "nothing of it was kept");
        turn_on(&pool, first, "ada", Some("h1")).await.unwrap();
        turn_on(&pool, first, "ada", None).await.unwrap();
        assert!(
            turn_on(&pool, first, "eve", None).await.is_err(),
            "keeps her name"
        );
        let (user, hash) = by_name(&pool, "Ada").await.unwrap().unwrap();
        assert_eq!((user.id, hash.as_deref()), (first, Some("h1")));
        assert_eq!(user.display_name, "ada");
        assert!(by_name(&pool, "eve").await.unwrap().is_none());

        let token = sign_in(&pool, second, "h", "Firefox").await.unwrap();
        let link = new_link(&pool, second).await.unwrap();
        assert!(turn_off(&pool).await.unwrap());
        assert!(signed_in(&pool, &token).await.unwrap().is_none());
        assert!(link_user(&pool, &link).await.unwrap().is_none());
        assert!(!turn_off(&pool).await.unwrap());
    }

    #[tokio::test]
    async fn names_that_differ_in_case_alone_need_the_exact_one() {
        let pool = crate::connect_in_memory().await.unwrap();
        let (_, bob) = two(&pool).await;
        let other = UserId::new();
        users::create_with_id(&pool, other, "Bob 2", Some("Bob"))
            .await
            .unwrap();
        assert_eq!(by_name(&pool, "bob").await.unwrap().unwrap().0.id, bob);
        assert_eq!(by_name(&pool, "Bob").await.unwrap().unwrap().0.id, other);
        assert!(by_name(&pool, "BOB").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_session_ends_when_signed_out_unused_or_its_user_left() {
        let pool = crate::connect_in_memory().await.unwrap();
        let (_, bob) = two(&pool).await;
        let a = sign_in(&pool, bob, "h", "A").await.unwrap();
        let b = sign_in(&pool, bob, "h", "B").await.unwrap();
        let (session, user) = signed_in(&pool, &a).await.unwrap().unwrap();
        assert_eq!(user.id, bob);
        assert_eq!(sessions(&pool, bob).await.unwrap().len(), 2);
        let stored: String = sqlx::query_scalar("SELECT token_hash FROM login_sessions LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(stored != a && stored != b, "hashed");

        assert_eq!(
            sign_out_others(&pool, bob, Some(&session)).await.unwrap(),
            1
        );
        assert!(signed_in(&pool, &b).await.unwrap().is_none());
        let (first, _) = two(&crate::connect_in_memory().await.unwrap()).await;
        assert!(
            !sign_out(&pool, first, &session).await.unwrap(),
            "not theirs"
        );

        sqlx::query("UPDATE login_sessions SET last_used_at = last_used_at - ?1")
            .bind(SESSION_SECS + 1)
            .execute(&pool)
            .await
            .unwrap();
        assert!(signed_in(&pool, &a).await.unwrap().is_none(), "unused");

        let c = sign_in(&pool, bob, "h", "C").await.unwrap();
        set_disabled(&pool, bob, true, false).await.unwrap();
        assert!(signed_in(&pool, &c).await.unwrap().is_none());
        assert!(sign_in(&pool, bob, "h", "D").await.is_err());
        assert!(new_link(&pool, bob).await.is_err());
        set_disabled(&pool, bob, false, false).await.unwrap();
        assert!(signed_in(&pool, &c).await.unwrap().is_none(), "stays out");
        sign_in(&pool, bob, "h", "E").await.unwrap();
    }

    #[tokio::test]
    async fn a_password_that_was_changed_meanwhile_is_good_for_nothing() {
        let pool = crate::connect_in_memory().await.unwrap();
        let (_, bob) = two(&pool).await;
        // Read and found right before the change, used after it.
        let old = password_hash(&pool, bob).await.unwrap().unwrap();
        set_password(&pool, bob, &old, "h2", Here::default())
            .await
            .unwrap();
        assert!(sign_in(&pool, bob, &old, "A").await.is_err());
        assert!(
            set_password(&pool, bob, &old, "h3", Here::default())
                .await
                .is_err()
        );
        assert_eq!(
            password_hash(&pool, bob).await.unwrap().as_deref(),
            Some("h2")
        );
        sign_in(&pool, bob, "h2", "A").await.unwrap();
    }

    #[tokio::test]
    async fn browsers_are_known_until_the_password_changes() {
        let pool = crate::connect_in_memory().await.unwrap();
        let (first, bob) = two(&pool).await;
        let remember = |before: Option<String>| {
            let pool = pool.clone();
            async move {
                remember_browser(&pool, bob, "h", before.as_deref())
                    .await
                    .unwrap()
            }
        };
        let token = remember(None).await.unwrap();
        assert!(knows_browser(&pool, bob, &token).await.unwrap());
        assert!(!knows_browser(&pool, first, &token).await.unwrap());
        assert_eq!(remember(Some(token.clone())).await, None, "known already");
        for _ in 0..BROWSERS {
            remember(None).await.unwrap();
        }
        assert!(!knows_browser(&pool, bob, &token).await.unwrap(), "pruned");
        let (here, other) = (remember(None).await.unwrap(), remember(None).await.unwrap());
        let at = Here {
            session: None,
            browser: Some(&here),
        };
        set_password(&pool, bob, "h", "h2", at).await.unwrap();
        assert!(knows_browser(&pool, bob, &here).await.unwrap());
        assert!(!knows_browser(&pool, bob, &other).await.unwrap());
        assert_eq!(remember(None).await, None, "by the old password");
    }

    #[tokio::test]
    async fn a_link_is_good_once_and_only_the_last_one() {
        let pool = crate::connect_in_memory().await.unwrap();
        let (first, bob) = two(&pool).await;
        assert!(new_link(&pool, first).await.is_err(), "has no name yet");
        let old = new_link(&pool, bob).await.unwrap();
        let link = new_link(&pool, bob).await.unwrap();
        assert!(use_link(&pool, &old, "h").await.unwrap().is_none());
        let before = sign_in(&pool, bob, "h", "A").await.unwrap();
        assert_eq!(use_link(&pool, &link, "h2").await.unwrap().unwrap().id, bob);
        assert!(use_link(&pool, &link, "h3").await.unwrap().is_none());
        assert_eq!(
            password_hash(&pool, bob).await.unwrap().as_deref(),
            Some("h2")
        );
        assert!(signed_in(&pool, &before).await.unwrap().is_none());

        let late = new_link(&pool, bob).await.unwrap();
        sqlx::query("UPDATE login_links SET expires_at = 0")
            .execute(&pool)
            .await
            .unwrap();
        assert!(use_link(&pool, &late, "h4").await.unwrap().is_none());
        let people = people(&pool).await.unwrap();
        assert_eq!(people.len(), 2);
        assert!(people[0].operator && people[1].has_password);
        assert_eq!(people[1].link_until, None);
    }
}
