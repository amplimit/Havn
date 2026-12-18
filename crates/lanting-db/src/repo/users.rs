//! Users repository — the root of every ownership chain.
//!
//! The User row is an authorisation key. Who a caller is comes from the
//! upstream reverse proxy, which authenticates the human and forwards the
//! resolved subject as the identity header (`X-User-ID` by default); the
//! gateway looks it up here, by internal id or by `external_id` (migration
//! 0008). Or from the dashboard's own login, where `external_id` is the name
//! they sign in with ([`super::logins`]).

use std::str::FromStr as _;

use chrono::{DateTime, Utc};
use lanting_core::UserId;
use sqlx::SqlitePool;

use crate::repo::parse_db_uuid;
use crate::{DbError, Result};

#[derive(Debug, Clone)]
pub struct User {
    pub id: UserId,
    pub display_name: String,
    /// Subject the upstream proxy emits for this user (username or
    /// email), matched exactly and case-sensitively.
    pub external_id: Option<String>,
    /// They left: they are not let in and their agents do not run.
    pub disabled: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NewUser<'a> {
    pub display_name: &'a str,
}

pub async fn create(pool: &SqlitePool, new: NewUser<'_>) -> Result<User> {
    let id = UserId::new();
    sqlx::query(
        "INSERT INTO users (id, display_name, operator) \
         VALUES (?1, ?2, NOT EXISTS (SELECT 1 FROM users))",
    )
    .bind(id.to_string())
    .bind(new.display_name)
    .execute(pool)
    .await?;

    find_by_id(pool, id).await?.ok_or(DbError::NotFound)
}

/// A user for the tests of migrations, as any release could store one.
#[cfg(test)]
pub(crate) async fn of_any_release(pool: &SqlitePool) -> UserId {
    let id = UserId::new();
    sqlx::query("INSERT INTO users (id, display_name) VALUES (?1, 'u')")
        .bind(id.to_string())
        .execute(pool)
        .await
        .map(|_| id)
        .unwrap_or_else(|e| panic!("insert a user: {e}"))
}

/// Insert a user with a caller-supplied ID and optional external
/// identity. Used by `lanting user add` in the multi-tenant deployment
/// shape: the operator records the value the upstream proxy will emit
/// (the internal id itself, or `external_id`) so header lookups match.
pub async fn create_with_id(
    pool: &SqlitePool,
    id: UserId,
    display_name: &str,
    external_id: Option<&str>,
) -> Result<User> {
    check_external_id(external_id)?;
    sqlx::query(
        "INSERT INTO users (id, display_name, external_id, operator) \
         VALUES (?1, ?2, ?3, NOT EXISTS (SELECT 1 FROM users))",
    )
    .bind(id.to_string())
    .bind(display_name)
    .bind(external_id)
    .execute(pool)
    .await
    .map_err(unique_violation)?;
    find_by_id(pool, id).await?.ok_or(DbError::NotFound)
}

/// Attach, replace or (with `None`) clear the external identity of an
/// existing user. Returns the previous value.
pub async fn set_external_id(
    pool: &SqlitePool,
    id: UserId,
    external_id: Option<&str>,
) -> Result<Option<String>> {
    check_external_id(external_id)?;
    let mut tx = pool.begin().await?;
    let previous: Option<Option<String>> =
        sqlx::query_scalar("SELECT external_id FROM users WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await?;
    let previous = previous.ok_or(DbError::NotFound)?;
    sqlx::query("UPDATE users SET external_id = ?2 WHERE id = ?1")
        .bind(id.to_string())
        .bind(external_id)
        .execute(&mut *tx)
        .await
        .map_err(unique_violation)?;
    tx.commit().await?;
    Ok(previous)
}

// The gateway sees a trimmed header value of visible ASCII; Node joins a
// repeated header with ", "; and any UUID form could be confused with an
// internal user id. Values outside these rules could never match safely.
pub(crate) fn check_external_id(external_id: Option<&str>) -> Result<()> {
    let Some(v) = external_id else {
        return Ok(());
    };
    let problem = if v.is_empty() || v.trim() != v {
        Some("must be non-empty, without surrounding whitespace")
    } else if !v.bytes().all(|b| b == b' ' || b.is_ascii_graphic()) {
        Some("may only contain visible ASCII characters and inner spaces")
    } else if v.contains(',') {
        Some("may not contain a comma")
    } else if UserId::from_str(v).is_ok() {
        Some("may not be a UUID, which would be confused with an internal user id")
    } else {
        None
    };
    match problem {
        Some(problem) => Err(DbError::InvalidValue {
            column: "users.external_id",
            message: format!("{v:?} {problem}"),
        }),
        None => Ok(()),
    }
}

pub(crate) fn unique_violation(e: sqlx::Error) -> DbError {
    match &e {
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            if db.message().contains("external_id") {
                DbError::Conflict("users.external_id")
            } else {
                DbError::Conflict("users.id")
            }
        }
        _ => DbError::from(e),
    }
}

pub async fn find_by_id(pool: &SqlitePool, id: UserId) -> Result<Option<User>> {
    let row: Option<UserRow> = sqlx::query_as::<_, UserRow>(
        "SELECT id, display_name, external_id, disabled_at, created_at FROM users WHERE id = ?1",
    )
    .bind(id.to_string())
    .fetch_optional(pool)
    .await?;

    row.map(User::try_from).transpose()
}

pub async fn find_by_external_id(pool: &SqlitePool, external_id: &str) -> Result<Option<User>> {
    let row: Option<UserRow> = sqlx::query_as::<_, UserRow>(
        "SELECT id, display_name, external_id, disabled_at, created_at FROM users WHERE external_id = ?1",
    )
    .bind(external_id)
    .fetch_optional(pool)
    .await?;

    row.map(User::try_from).transpose()
}

pub async fn list(pool: &SqlitePool) -> Result<Vec<User>> {
    let rows: Vec<UserRow> = sqlx::query_as::<_, UserRow>(
        "SELECT id, display_name, external_id, disabled_at, created_at FROM users ORDER BY created_at",
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter().map(User::try_from).collect()
}

/// Single-user-mode bootstrap. Returns the only user in the database,
/// creating a default `lanting` user if none exist. Used by the gateway
/// on first startup before the reverse proxy is wired up — the
/// loopback-only single-user path. It is an operator, also when
/// the one before it was deleted.
pub async fn ensure_default(pool: &SqlitePool) -> Result<User> {
    if let Some(user) = find_first(pool).await? {
        sqlx::query("UPDATE users SET operator = 1 WHERE id = ?1 AND operator = 0")
            .bind(user.id.to_string())
            .execute(pool)
            .await?;
        return Ok(user);
    }
    create(
        pool,
        NewUser {
            display_name: "lanting",
        },
    )
    .await
}

async fn find_first(pool: &SqlitePool) -> Result<Option<User>> {
    let row: Option<UserRow> = sqlx::query_as::<_, UserRow>(
        "SELECT id, display_name, external_id, disabled_at, created_at FROM users \
         ORDER BY operator DESC, created_at, id LIMIT 1",
    )
    .fetch_optional(pool)
    .await?;
    row.map(User::try_from).transpose()
}

#[derive(Debug, sqlx::FromRow)]
struct UserRow {
    id: String,
    display_name: String,
    external_id: Option<String>,
    disabled_at: Option<String>,
    created_at: DateTime<Utc>,
}

impl TryFrom<UserRow> for User {
    type Error = DbError;
    fn try_from(r: UserRow) -> Result<Self> {
        Ok(Self {
            id: UserId::from_uuid(parse_db_uuid(&r.id, "users.id")?),
            display_name: r.display_name,
            external_id: r.external_id,
            disabled: r.disabled_at.is_some(),
            created_at: r.created_at,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::connect_in_memory;

    #[tokio::test]
    async fn a_user_s_language_is_kept_until_cleared() {
        let pool = connect_in_memory().await.expect("connect");
        let user = create(
            &pool,
            NewUser {
                display_name: "Ada",
            },
        )
        .await
        .expect("create");
        assert_eq!(language(&pool, user.id).await.expect("read"), None);
        set_language(&pool, user.id, Some("zh")).await.expect("set");
        assert_eq!(
            language(&pool, user.id).await.expect("read").as_deref(),
            Some("zh")
        );
        assert!(matches!(
            set_language(&pool, user.id, Some("fr")).await,
            Err(DbError::InvalidValue { .. })
        ));
        set_language(&pool, user.id, None).await.expect("clear");
        assert_eq!(language(&pool, user.id).await.expect("read"), None);
        assert!(matches!(
            set_language(&pool, UserId::new(), Some("en")).await,
            Err(DbError::NotFound)
        ));
    }

    #[tokio::test]
    async fn a_user_s_theme_is_kept_until_cleared() {
        let pool = connect_in_memory().await.expect("connect");
        let user = create(
            &pool,
            NewUser {
                display_name: "Ada",
            },
        )
        .await
        .expect("create");
        assert_eq!(theme(&pool, user.id).await.expect("read"), None);
        set_theme(&pool, user.id, Some("dark")).await.expect("set");
        assert_eq!(
            theme(&pool, user.id).await.expect("read").as_deref(),
            Some("dark")
        );
        assert!(matches!(
            set_theme(&pool, user.id, Some("blue")).await,
            Err(DbError::InvalidValue { .. })
        ));
        set_theme(&pool, user.id, None).await.expect("clear");
        assert_eq!(theme(&pool, user.id).await.expect("read"), None);
        assert!(matches!(
            set_theme(&pool, UserId::new(), Some("light")).await,
            Err(DbError::NotFound)
        ));
    }

    #[tokio::test]
    async fn create_and_find_round_trip() {
        let pool = connect_in_memory().await.expect("connect");
        let created = create(
            &pool,
            NewUser {
                display_name: "Ada",
            },
        )
        .await
        .expect("create");
        let by_id = find_by_id(&pool, created.id)
            .await
            .expect("find")
            .expect("some");
        assert_eq!(created.id, by_id.id);
        assert_eq!(by_id.display_name, "Ada");
    }

    #[tokio::test]
    async fn ensure_default_creates_then_returns_existing() {
        let pool = connect_in_memory().await.expect("connect");
        let first = ensure_default(&pool).await.expect("ensure 1");
        let second = ensure_default(&pool).await.expect("ensure 2");
        assert_eq!(first.id, second.id);
        assert_eq!(first.display_name, "lanting");
    }

    #[tokio::test]
    async fn create_with_id_round_trip() {
        let pool = connect_in_memory().await.expect("connect");
        let id = UserId::new();
        let u = create_with_id(&pool, id, "Alice", None)
            .await
            .expect("create_with_id");
        assert_eq!(u.id, id);
        assert_eq!(u.display_name, "Alice");
    }

    #[tokio::test]
    async fn duplicate_id_returns_conflict() {
        let pool = connect_in_memory().await.expect("connect");
        let id = UserId::new();
        create_with_id(&pool, id, "first", None)
            .await
            .expect("first");
        let dup = create_with_id(&pool, id, "second", None).await;
        assert!(
            matches!(dup, Err(DbError::Conflict("users.id"))),
            "got {dup:?}"
        );
    }

    #[tokio::test]
    async fn external_id_round_trip_is_exact() {
        let pool = connect_in_memory().await.expect("connect");
        let id = UserId::new();
        create_with_id(&pool, id, "Alice", Some("alice@example.com"))
            .await
            .expect("create");
        let found = find_by_external_id(&pool, "alice@example.com")
            .await
            .expect("find")
            .expect("some");
        assert_eq!(found.id, id);
        assert_eq!(found.external_id.as_deref(), Some("alice@example.com"));
        assert!(
            find_by_external_id(&pool, "Alice@example.com")
                .await
                .expect("find")
                .is_none(),
            "matching is case-sensitive"
        );
    }

    #[tokio::test]
    async fn duplicate_external_id_returns_conflict() {
        let pool = connect_in_memory().await.expect("connect");
        create_with_id(&pool, UserId::new(), "a", Some("alice"))
            .await
            .expect("first");
        let dup = create_with_id(&pool, UserId::new(), "b", Some("alice")).await;
        assert!(
            matches!(dup, Err(DbError::Conflict("users.external_id"))),
            "got {dup:?}"
        );
        let other = create_with_id(&pool, UserId::new(), "c", None)
            .await
            .expect("no external id");
        let taken = set_external_id(&pool, other.id, Some("alice")).await;
        assert!(
            matches!(taken, Err(DbError::Conflict("users.external_id"))),
            "got {taken:?}"
        );
        create_with_id(&pool, UserId::new(), "d", None)
            .await
            .expect("several users without an external id");
    }

    #[tokio::test]
    async fn set_external_id_links_existing_user() {
        let pool = connect_in_memory().await.expect("connect");
        let user = ensure_default(&pool).await.expect("bootstrap");
        let previous = set_external_id(&pool, user.id, Some("ops@example.com"))
            .await
            .expect("set");
        assert_eq!(previous, None);
        let found = find_by_external_id(&pool, "ops@example.com")
            .await
            .expect("find")
            .expect("some");
        assert_eq!(found.id, user.id);
        let previous = set_external_id(&pool, user.id, Some("ops"))
            .await
            .expect("replace");
        assert_eq!(previous.as_deref(), Some("ops@example.com"));
        let previous = set_external_id(&pool, user.id, None).await.expect("clear");
        assert_eq!(previous.as_deref(), Some("ops"));
        assert!(
            find_by_external_id(&pool, "ops")
                .await
                .expect("find")
                .is_none()
        );
        let missing = set_external_id(&pool, UserId::new(), Some("x")).await;
        assert!(matches!(missing, Err(DbError::NotFound)), "got {missing:?}");
    }

    #[tokio::test]
    async fn unusable_external_ids_are_refused() {
        let pool = connect_in_memory().await.expect("connect");
        let existing = ensure_default(&pool)
            .await
            .expect("bootstrap")
            .id
            .to_string();
        let urn = format!("urn:uuid:{existing}");
        let upper = existing.to_uppercase();
        for bad in [
            "",
            " alice",
            "alice ",
            "al\tice",
            "j\u{f6}rg@example.com",
            "alice, bob",
            existing.as_str(),
            upper.as_str(),
            urn.as_str(),
            "4a1f0c528f3e4b8e9d550c6a2b1e7f10",
        ] {
            let res = create_with_id(&pool, UserId::new(), "x", Some(bad)).await;
            assert!(
                matches!(res, Err(DbError::InvalidValue { .. })),
                "{bad:?}: {res:?}"
            );
        }
        create_with_id(&pool, UserId::new(), "x", Some("Alice Smith"))
            .await
            .expect("inner space is fine");
    }

    #[tokio::test]
    async fn external_id_migration_keeps_existing_users() {
        use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .in_memory(true)
                    .foreign_keys(true),
            )
            .await
            .expect("connect");
        crate::MIGRATOR
            .run_to(7, &pool)
            .await
            .expect("migrate up to 0007");
        let id = UserId::new();
        sqlx::query("INSERT INTO users (id, display_name) VALUES (?1, 'old')")
            .bind(id.to_string())
            .execute(&pool)
            .await
            .expect("legacy insert");

        crate::MIGRATOR.run(&pool).await.expect("migrate to latest");
        let user = find_by_id(&pool, id).await.expect("find").expect("some");
        assert_eq!(user.display_name, "old");
        assert_eq!(user.external_id, None);
        set_external_id(&pool, id, Some("old@example.com"))
            .await
            .expect("set on migrated row");
    }
}

/// `user`'s IANA time zone, `None` when they have not set one.
pub async fn timezone(pool: &SqlitePool, user: UserId) -> Result<Option<String>> {
    let zone: Option<Option<String>> =
        sqlx::query_scalar("SELECT timezone FROM users WHERE id = ?1")
            .bind(user.to_string())
            .fetch_optional(pool)
            .await?;
    Ok(zone.flatten())
}

/// Set `user`'s time zone; `None` clears it.
pub async fn set_timezone(pool: &SqlitePool, user: UserId, zone: Option<&str>) -> Result<()> {
    let done = sqlx::query("UPDATE users SET timezone = ?2 WHERE id = ?1")
        .bind(user.to_string())
        .bind(zone)
        .execute(pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// The languages the dashboard is in.
pub const LANGUAGES: [&str; 2] = ["en", "zh"];

/// The language `user` reads the dashboard in, `None` when they have not
/// chosen one.
pub async fn language(pool: &SqlitePool, user: UserId) -> Result<Option<String>> {
    let language: Option<Option<String>> =
        sqlx::query_scalar("SELECT language FROM users WHERE id = ?1")
            .bind(user.to_string())
            .fetch_optional(pool)
            .await?;
    Ok(language.flatten())
}

/// Set the language `user` reads the dashboard in, one of [`LANGUAGES`];
/// `None` clears it.
pub async fn set_language(pool: &SqlitePool, user: UserId, language: Option<&str>) -> Result<()> {
    if let Some(language) = language
        && !LANGUAGES.contains(&language)
    {
        return Err(DbError::InvalidValue {
            column: "users.language",
            message: format!("{language:?} is not one of en, zh"),
        });
    }
    let done = sqlx::query("UPDATE users SET language = ?2 WHERE id = ?1")
        .bind(user.to_string())
        .bind(language)
        .execute(pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// The themes the dashboard has.
pub const THEMES: [&str; 2] = ["light", "dark"];

/// The theme `user` sees the dashboard in, `None` when they have not
/// chosen one.
pub async fn theme(pool: &SqlitePool, user: UserId) -> Result<Option<String>> {
    let theme: Option<Option<String>> = sqlx::query_scalar("SELECT theme FROM users WHERE id = ?1")
        .bind(user.to_string())
        .fetch_optional(pool)
        .await?;
    Ok(theme.flatten())
}

/// Set the theme `user` sees the dashboard in, one of [`THEMES`]; `None`
/// clears it.
pub async fn set_theme(pool: &SqlitePool, user: UserId, theme: Option<&str>) -> Result<()> {
    if let Some(theme) = theme
        && !THEMES.contains(&theme)
    {
        return Err(DbError::InvalidValue {
            column: "users.theme",
            message: format!("{theme:?} is not one of light, dark"),
        });
    }
    let done = sqlx::query("UPDATE users SET theme = ?2 WHERE id = ?1")
        .bind(user.to_string())
        .bind(theme)
        .execute(pool)
        .await?;
    if done.rows_affected() == 0 {
        return Err(DbError::NotFound);
    }
    Ok(())
}

/// A user's own domain lists, added to the policy of every agent they
/// own (migration 0014).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserDomains {
    pub allowed_domains: Vec<String>,
    pub blocked_domains: Vec<String>,
}

/// `user`'s domain lists; empty when they never set any.
pub async fn domains(pool: &SqlitePool, user: UserId) -> Result<UserDomains> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT allowed, blocked FROM user_domains WHERE user_id = ?1")
            .bind(user.to_string())
            .fetch_optional(pool)
            .await?;
    let Some((allowed, blocked)) = row else {
        return Ok(UserDomains::default());
    };
    let parse = |column: &'static str, raw: &str| {
        serde_json::from_str::<Vec<String>>(raw).map_err(|e| DbError::InvalidValue {
            column,
            message: e.to_string(),
        })
    };
    Ok(UserDomains {
        allowed_domains: parse("user_domains.allowed", &allowed)?,
        blocked_domains: parse("user_domains.blocked", &blocked)?,
    })
}

pub async fn set_domains(pool: &SqlitePool, user: UserId, lists: &UserDomains) -> Result<()> {
    let json = |list: &[String]| serde_json::to_string(list).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "INSERT INTO user_domains (user_id, allowed, blocked) VALUES (?1, ?2, ?3) \
         ON CONFLICT(user_id) DO UPDATE SET allowed = excluded.allowed, blocked = excluded.blocked",
    )
    .bind(user.to_string())
    .bind(json(&lists.allowed_domains))
    .bind(json(&lists.blocked_domains))
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod domain_tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn domain_lists_round_trip_and_go_with_the_user() {
        let pool = crate::connect_in_memory().await.expect("db");
        let user = create(&pool, NewUser { display_name: "u" })
            .await
            .expect("user")
            .id;
        assert_eq!(
            domains(&pool, user).await.expect("read"),
            UserDomains::default()
        );
        let lists = UserDomains {
            allowed_domains: vec!["docs.rs".into()],
            blocked_domains: vec!["ads.example".into()],
        };
        set_domains(&pool, user, &lists).await.expect("set");
        set_domains(&pool, user, &lists).await.expect("set again");
        assert_eq!(domains(&pool, user).await.expect("read"), lists);
        sqlx::query("DELETE FROM users WHERE id = ?1")
            .bind(user.to_string())
            .execute(&pool)
            .await
            .expect("delete");
        let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_domains")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(left, 0);
    }
}
