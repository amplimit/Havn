//! Topic pages (issue #337): memory that needs more room than a fact. One
//! page a topic, named by a slug and linked to others with `[[slug]]`;
//! the index of their titles and summaries is what goes into a prompt.
//! Each write keeps the version it replaced, and a forget the last one.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::agent::conversations::{self, Terms};
use crate::{DbError, Result};

/// Characters of a slug, at most.
pub const MAX_SLUG_CHARS: usize = 64;
/// Characters of a title and of a summary, at most.
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_SUMMARY_CHARS: usize = 300;
/// Characters of a domain, at most.
pub const MAX_DOMAIN_CHARS: usize = 60;
/// Bytes of a page's body, at most.
pub const MAX_BODY_BYTES: usize = 100 * 1024;
/// Pages an agent keeps, at most.
pub const MAX_PAGES: u32 = 500;
/// Earlier versions kept of a page, at most: the older go.
pub const MAX_VERSIONS: u32 = 20;
/// Bytes the agent's pages may hold together however little the owner has
/// said; past it, no more than the owner's chats hold.
pub const MIN_PAGES_BYTES: i64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct Page {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub domain: String,
    pub body: String,
    pub set_by_owner: bool,
    pub revision: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Page {
    /// What a writer gives back to say which version it read: a write
    /// over another one is refused. A page forgotten and written again
    /// has another id, so a version of the first is not one of it.
    #[must_use]
    pub fn version(&self) -> String {
        format!("{}.{}", self.id, self.revision)
    }
}

/// `at` as the database writes its own times.
fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// What the index shows of a page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct PageHead {
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub domain: String,
    pub updated_at: DateTime<Utc>,
    pub chars: i64,
}

/// A version a write replaced or a forget removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub struct PageVersion {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub domain: String,
    pub body: String,
    pub set_by_owner: bool,
    pub written_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub ended_by: String,
}

#[derive(Debug, Clone, Copy)]
pub struct NewPage<'a> {
    pub slug: &'a str,
    pub title: &'a str,
    pub summary: &'a str,
    pub domain: &'a str,
    pub body: &'a str,
}

/// Which page a write is over: one writer at a time, each knowing what it
/// replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over<'a> {
    /// Whatever is there: the owner's own edit.
    Any,
    /// The version read ([`Page::version`]), or no page when `None`.
    Read(Option<&'a str>),
}

/// What a write did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    Created {
        id: String,
    },
    Replaced {
        id: String,
        was_chars: usize,
    },
    Unchanged {
        id: String,
    },
    /// The page is not the version the writer read: nothing written.
    Stale {
        now: Option<String>,
    },
}

/// Why `page` cannot be saved, if it cannot.
pub fn check(page: &NewPage<'_>) -> std::result::Result<(), String> {
    check_slug(page.slug)?;
    if page.title.trim().is_empty() || page.title.chars().count() > MAX_TITLE_CHARS {
        return Err(format!("the title is 1 to {MAX_TITLE_CHARS} characters"));
    }
    if page.summary.trim().is_empty() || page.summary.chars().count() > MAX_SUMMARY_CHARS {
        return Err(format!(
            "the summary is one sentence of 1 to {MAX_SUMMARY_CHARS} characters"
        ));
    }
    if page.domain.chars().count() > MAX_DOMAIN_CHARS {
        return Err(format!(
            "the domain is at most {MAX_DOMAIN_CHARS} characters"
        ));
    }
    if page.body.trim().is_empty() {
        return Err("the page has no text".into());
    }
    if page.body.len() > MAX_BODY_BYTES {
        return Err(format!(
            "the page is {} bytes, more than {MAX_BODY_BYTES}: split it into pages linked with [[slug]]",
            page.body.len()
        ));
    }
    Ok(())
}

/// Why `slug` is not one, if it is not: lower-case letters, digits and
/// `-`, 1 to [`MAX_SLUG_CHARS`] of them, not starting or ending with `-`.
pub fn check_slug(slug: &str) -> std::result::Result<(), String> {
    let ok = !slug.is_empty()
        && slug.chars().count() <= MAX_SLUG_CHARS
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !slug.starts_with('-')
        && !slug.ends_with('-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{slug:?} is not a slug: lower-case letters, digits and -, at most {MAX_SLUG_CHARS}, such as kestrel-hosting"
        ))
    }
}

/// `text` as one line: every run of whitespace, line breaks of any kind
/// among them, one space. Text shown in a prompt's list cannot start a
/// section of its own.
#[must_use]
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The slugs `body` links to with `[[slug]]`, each once, in order. A
/// stray `[[` does not swallow the link after it.
#[must_use]
pub fn links(body: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut rest = body;
    while let Some(end) = rest.find("]]") {
        if let Some(start) = rest[..end].rfind("[[") {
            let slug = &rest[start + 2..end];
            if check_slug(slug).is_ok() && !found.iter().any(|s| s == slug) {
                found.push(slug.to_string());
            }
        }
        rest = &rest[end + 2..];
    }
    found
}

/// Save `page` under its slug over `over`: a new page, or a new version
/// of the one there, the version it replaces kept ([`MAX_VERSIONS`] of
/// them). `by_owner`: written on the dashboard. A page written again as
/// it is changes nothing. Refused past [`MAX_PAGES`]; the agent's write is
/// also refused when it makes its pages hold more than the owner's chats
/// they come from (and [`MIN_PAGES_BYTES`]), unless it does not grow the
/// page: pages that outgrow their sources abstract nothing. The domain is
/// kept lower-case, and title, summary and domain as one line each.
pub async fn write(
    pool: &SqlitePool,
    page: NewPage<'_>,
    by_owner: bool,
    over: Over<'_>,
) -> Result<Written> {
    write_as(pool, page, by_owner, !by_owner, over).await
}

/// Save a dreaming pass's correction of `page` (issue #336), as the agent
/// over `over`, with no cap on how much the pages hold: it replaces what
/// an owner's turn contradicts, a few edits of a page, and a page past the
/// cap must still be made true.
pub async fn correct(pool: &SqlitePool, page: NewPage<'_>, over: Over<'_>) -> Result<Written> {
    write_as(pool, page, false, false, over).await
}

/// Bytes of the owner's chats: their turns and the agent's, groups and
/// webhooks aside.
async fn chat_bytes(conn: &mut sqlx::SqliteConnection) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(SUM(length(CAST(c.content AS BLOB))), 0) FROM conversations c \
         JOIN chats h ON h.id = c.channel_id \
         WHERE c.role IN ('user', 'assistant') \
         AND h.scope IN (SELECT scope FROM owner_scopes) \
         AND h.id NOT IN (SELECT chat_id FROM webhook_chats)",
    )
    .fetch_one(conn)
    .await?)
}

/// Bytes the agent's pages hold, but for the one under `slug`.
async fn agent_page_bytes(conn: &mut sqlx::SqliteConnection, slug: &str) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(SUM(length(CAST(body AS BLOB))), 0) FROM memory_pages \
         WHERE slug != ?1 AND set_by_owner = 0",
    )
    .bind(slug)
    .fetch_one(conn)
    .await?)
}

async fn write_as(
    pool: &SqlitePool,
    page: NewPage<'_>,
    by_owner: bool,
    capped: bool,
    over: Over<'_>,
) -> Result<Written> {
    let title = one_line(page.title);
    let summary = one_line(page.summary);
    let domain = one_line(page.domain).to_lowercase();
    let page = NewPage {
        title: &title,
        summary: &summary,
        domain: &domain,
        ..page
    };
    check(&page).map_err(|message| DbError::InvalidValue {
        column: "memory_pages",
        message,
    })?;
    let chats = if capped {
        let mut conn = pool.acquire().await?;
        let pages = agent_page_bytes(&mut conn, page.slug).await?;
        let body = i64::try_from(page.body.len()).unwrap_or(i64::MAX);
        if pages.saturating_add(body) > MIN_PAGES_BYTES {
            Some(chat_bytes(&mut conn).await?)
        } else {
            None
        }
    } else {
        None
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current: Option<Page> = sqlx::query_as("SELECT * FROM memory_pages WHERE slug = ?1")
        .bind(page.slug)
        .fetch_optional(&mut *tx)
        .await?;
    if let Over::Read(read) = over
        && current.as_ref().map(Page::version).as_deref() != read
    {
        return Ok(Written::Stale {
            now: current.as_ref().map(Page::version),
        });
    }
    if capped {
        // Written over the owner's page, all of it becomes the agent's.
        let was = current
            .as_ref()
            .filter(|p| !p.set_by_owner)
            .map_or(0, |p| p.body.len());
        let body = i64::try_from(page.body.len()).unwrap_or(i64::MAX);
        if page.body.len() > was {
            let total = agent_page_bytes(&mut tx, page.slug)
                .await?
                .saturating_add(body);
            // The chats are read only past the floor, from before the lock.
            let allowed = if total <= MIN_PAGES_BYTES {
                MIN_PAGES_BYTES
            } else {
                match chats {
                    Some(chats) => chats,
                    None => chat_bytes(&mut tx).await?,
                }
                .max(MIN_PAGES_BYTES)
            };
            if total > allowed {
                return Err(DbError::InvalidValue {
                    column: "memory_pages",
                    message: format!(
                        "your pages would hold {} KB, more than the {} KB of the chats they \
                         come from: fold this into a page there is, say it in fewer words, \
                         or forget a page of yours",
                        total.saturating_add(1023) / 1024,
                        allowed / 1024
                    ),
                });
            }
        }
    }
    let written = match current {
        Some(old)
            if old.title == page.title
                && old.summary == page.summary
                && old.domain == page.domain
                && old.body == page.body
                && (old.set_by_owner || !by_owner) =>
        {
            Written::Unchanged { id: old.id }
        }
        Some(old) => {
            keep_version(&mut tx, &old, "replaced").await?;
            sqlx::query(
                "UPDATE memory_pages SET title = ?1, summary = ?2, domain = ?3, body = ?4, \
                 set_by_owner = ?5, revision = revision + 1, \
                 updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?6",
            )
            .bind(page.title)
            .bind(page.summary)
            .bind(page.domain)
            .bind(page.body)
            .bind(by_owner)
            .bind(&old.id)
            .execute(&mut *tx)
            .await?;
            Written::Replaced {
                was_chars: old.body.chars().count(),
                id: old.id,
            }
        }
        None => {
            let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM memory_pages")
                .fetch_one(&mut *tx)
                .await?;
            if count >= i64::from(MAX_PAGES) {
                return Err(DbError::InvalidValue {
                    column: "memory_pages",
                    message: format!(
                        "{MAX_PAGES} pages are kept at most: fold this into a page there is, or forget one"
                    ),
                });
            }
            let id = Uuid::now_v7().to_string();
            sqlx::query(
                "INSERT INTO memory_pages (id, slug, title, summary, domain, body, set_by_owner) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .bind(&id)
            .bind(page.slug)
            .bind(page.title)
            .bind(page.summary)
            .bind(page.domain)
            .bind(page.body)
            .bind(by_owner)
            .execute(&mut *tx)
            .await?;
            Written::Created { id }
        }
    };
    tx.commit().await?;
    Ok(written)
}

async fn keep_version(tx: &mut sqlx::SqliteConnection, page: &Page, ended_by: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO memory_page_versions \
         (id, page_id, slug, title, summary, domain, body, set_by_owner, written_at, ended_by) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(&page.id)
    .bind(&page.slug)
    .bind(&page.title)
    .bind(&page.summary)
    .bind(&page.domain)
    .bind(&page.body)
    .bind(page.set_by_owner)
    .bind(stamp(page.updated_at))
    .bind(ended_by)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM memory_page_versions WHERE slug = ?1 AND id NOT IN \
         (SELECT id FROM memory_page_versions WHERE slug = ?1 \
          ORDER BY ended_at DESC, id DESC LIMIT ?2)",
    )
    .bind(&page.slug)
    .bind(MAX_VERSIONS)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// The page under `slug`.
pub async fn get(pool: &SqlitePool, slug: &str) -> Result<Option<Page>> {
    Ok(sqlx::query_as("SELECT * FROM memory_pages WHERE slug = ?1")
        .bind(slug)
        .fetch_optional(pool)
        .await?)
}

const HEAD: &str = "SELECT slug, title, summary, domain, updated_at, length(body) AS chars \
                    FROM memory_pages ";

/// The pages' heads, by domain then slug, at most `limit`.
pub async fn list(pool: &SqlitePool, limit: u32) -> Result<Vec<PageHead>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{HEAD}ORDER BY domain, slug LIMIT ?1"
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// The heads of the pages written last, the newest first, at most
/// `limit`.
pub async fn list_recent(pool: &SqlitePool, limit: u32) -> Result<Vec<PageHead>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{HEAD}ORDER BY updated_at DESC, rowid DESC LIMIT ?1"
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// The slugs of the pages that link to `slug`.
pub async fn linked_from(pool: &SqlitePool, slug: &str) -> Result<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT slug FROM memory_pages WHERE instr(body, ?1) > 0 AND slug != ?2 ORDER BY slug",
    )
    .bind(format!("[[{slug}]]"))
    .bind(slug)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(s,)| s).collect())
}

/// Of `slugs`, those with no page.
pub async fn missing(pool: &SqlitePool, slugs: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for slug in slugs {
        let found: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM memory_pages WHERE slug = ?1")
            .bind(slug)
            .fetch_optional(pool)
            .await?;
        if found.is_none() {
            out.push(slug.clone());
        }
    }
    Ok(out)
}

/// The pages with the terms of `query` ([`conversations::query_terms`],
/// any of them) in their title, summary or body, those with more of the
/// terms first, then by how well the longer ones match, at most `limit`.
pub async fn search(pool: &SqlitePool, query: &str, limit: u32) -> Result<Vec<PageHead>> {
    let (words, how) = conversations::query_terms(query, Terms::Any);
    let (long, short): (Vec<&str>, Vec<&str>) = words
        .iter()
        .map(String::as_str)
        .partition(|t| t.chars().count() >= conversations::TRIGRAM_CHARS);
    if long.is_empty() && short.is_empty() {
        return Ok(Vec::new());
    }
    let joined = if how == Terms::All { " AND " } else { " OR " };
    // Each column on its own: no text of the whole page is built.
    const HAS: &str = "(p.title LIKE ? ESCAPE '\\' OR p.summary LIKE ? ESCAPE '\\' \
                       OR p.body LIKE ? ESCAPE '\\')";
    let mut sql = String::new();
    if !long.is_empty() {
        sql.push_str(
            "WITH m AS MATERIALIZED (SELECT rowid, rank FROM memory_pages_fts \
             WHERE memory_pages_fts MATCH ?) ",
        );
    }
    sql.push_str(
        "SELECT p.slug, p.title, p.summary, p.domain, p.updated_at, length(p.body) AS chars \
         FROM memory_pages p ",
    );
    if !long.is_empty() {
        sql.push_str("LEFT JOIN m ON m.rowid = p.rowid ");
    }
    let mut any: Vec<&str> = Vec::new();
    if !long.is_empty() {
        any.push("m.rowid IS NOT NULL");
    }
    any.extend(short.iter().map(|_| HAS));
    sql.push_str("WHERE ");
    sql.push_str(&any.join(joined));
    let hits: Vec<&str> = (0..long.len() + short.len()).map(|_| HAS).collect();
    sql.push_str(" ORDER BY (");
    sql.push_str(&hits.join(" + "));
    sql.push_str(") DESC, ");
    if !long.is_empty() {
        sql.push_str("COALESCE(m.rank, 0), ");
    }
    sql.push_str("p.updated_at DESC LIMIT ?");
    let mut q = sqlx::query_as::<_, PageHead>(sqlx::AssertSqlSafe(sql));
    if !long.is_empty() {
        let phrases: Vec<String> = long.iter().map(|t| conversations::phrase_of(t)).collect();
        q = q.bind(phrases.join(joined));
    }
    for term in short.iter().chain(long.iter().chain(short.iter())) {
        let like = conversations::like_of(term);
        q = q.bind(like.clone()).bind(like.clone()).bind(like);
    }
    Ok(q.bind(limit).fetch_all(pool).await?)
}

/// Forget the page under `slug`, its last version kept: whether there was
/// one.
pub async fn forget(pool: &SqlitePool, slug: &str) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current: Option<Page> = sqlx::query_as("SELECT * FROM memory_pages WHERE slug = ?1")
        .bind(slug)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(page) = current else {
        return Ok(false);
    };
    keep_version(&mut tx, &page, "forgotten").await?;
    sqlx::query("DELETE FROM memory_pages WHERE id = ?1")
        .bind(&page.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(true)
}

/// The versions of `slug` that were replaced or forgotten, the newest
/// first, at most `limit`.
pub async fn versions(pool: &SqlitePool, slug: &str, limit: u32) -> Result<Vec<PageVersion>> {
    Ok(sqlx::query_as(
        "SELECT id, slug, title, summary, domain, body, set_by_owner, written_at, ended_at, \
         ended_by FROM memory_page_versions WHERE slug = ?1 \
         ORDER BY ended_at DESC, id DESC LIMIT ?2",
    )
    .bind(slug)
    .bind(limit)
    .fetch_all(pool)
    .await?)
}

/// Note that page `page_id` was written in reply to conversation turn
/// `turn`; nothing when the turn is gone.
pub async fn note_source(pool: &SqlitePool, page_id: &str, turn: &str) -> Result<()> {
    sqlx::query(
        "INSERT OR IGNORE INTO memory_page_sources (page_id, turn_id) \
         SELECT ?1, id FROM conversations WHERE id = ?2",
    )
    .bind(page_id)
    .bind(turn)
    .execute(pool)
    .await?;
    Ok(())
}

/// The conversation turns page `page_id` was written in reply to.
pub async fn sources(pool: &SqlitePool, page_id: &str) -> Result<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT turn_id FROM memory_page_sources WHERE page_id = ?1 ORDER BY noted_at, turn_id",
    )
    .bind(page_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(t,)| t).collect())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::agent::connect_in_memory;

    fn page<'a>(slug: &'a str, body: &'a str) -> NewPage<'a> {
        NewPage {
            slug,
            title: "Kestrel hosting",
            summary: "Where Kestrel runs and how it is deployed.",
            domain: "Infrastructure",
            body,
        }
    }

    fn id_of(written: &Written) -> &str {
        match written {
            Written::Created { id } | Written::Replaced { id, .. } | Written::Unchanged { id } => {
                id
            }
            Written::Stale { .. } => panic!("stale: {written:?}"),
        }
    }

    #[tokio::test]
    async fn the_agent_s_pages_hold_no_more_than_the_chats_they_come_from() {
        let pool = connect_in_memory().await.expect("db");
        conversations::note_owner_scope(&pool, "web")
            .await
            .expect("owner");
        let chat = conversations::heartbeat_chat(&pool, "web", "Kestrel")
            .await
            .expect("chat");
        conversations::record_in_chat(
            &pool,
            &chat,
            conversations::Role::User,
            "Kestrel runs on a mini PC.",
        )
        .await
        .expect("turn");
        let big = "k".repeat(40 * 1024);
        write(&pool, page("kestrel-hosting", &big), false, Over::Any)
            .await
            .expect("within the floor");
        // Another person's chat is not what the pages come from.
        let theirs = conversations::heartbeat_chat(&pool, "tg:bob", "Bob")
            .await
            .expect("chat");
        conversations::record_in_chat(
            &pool,
            &theirs,
            conversations::Role::User,
            &"b".repeat(100 * 1024),
        )
        .await
        .expect("turn");
        let more = "n".repeat(30 * 1024);
        let refused = write(&pool, page("neon-db", &more), false, Over::Any).await;
        assert!(
            matches!(&refused, Err(DbError::InvalidValue { message, .. }) if message.contains("70 KB")),
            "{refused:?}"
        );
        // A dreaming pass's correction is not held to it.
        let corrected = format!("{big} Now on Neon.");
        correct(&pool, page("kestrel-hosting", &corrected), Over::Any)
            .await
            .expect("a correction");
        // The owner's own page, and the agent's that shrinks one, are kept;
        // the owner's do not count against the agent's.
        write(&pool, page("neon-db", &more), true, Over::Any)
            .await
            .expect("the owner's");
        write(
            &pool,
            page("saltmarsh", "Rust and SQLite."),
            false,
            Over::Any,
        )
        .await
        .expect("beside the owner's");
        let less = "k".repeat(30 * 1024);
        write(&pool, page("kestrel-hosting", &less), false, Over::Any)
            .await
            .expect("smaller");
        // Chats past the floor: as much as they hold.
        let long = "x".repeat(100 * 1024);
        conversations::record_in_chat(&pool, &chat, conversations::Role::User, &long)
            .await
            .expect("turn");
        let past_floor = "k".repeat(80 * 1024);
        write(
            &pool,
            page("kestrel-hosting", &past_floor),
            false,
            Over::Any,
        )
        .await
        .expect("within the chats");
        // The owner's page taken over is the agent's from then on, all of it.
        let refused = write(&pool, page("neon-db", &more), false, Over::Any).await;
        assert!(
            matches!(refused, Err(DbError::InvalidValue { .. })),
            "{refused:?}"
        );
    }

    #[test]
    fn slugs_links_and_caps_are_checked() {
        assert!(check_slug("kestrel-hosting").is_ok());
        for bad in [
            "",
            "Kestrel",
            "kestrel hosting",
            "-kestrel",
            "kestrel-",
            "鹿特丹",
        ] {
            assert!(check_slug(bad).is_err(), "{bad}");
        }
        assert_eq!(
            links("See [[kestrel]] and [[neon-db]], [[kestrel]] again, [[Not A Slug]]."),
            ["kestrel", "neon-db"]
        );
        assert_eq!(links("see [[ and [[kestrel]], [[a [[b]]"), ["kestrel", "b"]);
        assert!(
            links("[[ kestrel ]]").is_empty(),
            "as written, as linked_from finds it"
        );
        assert!(check(&page("x", " ")).is_err(), "no text");
        let big = "a".repeat(MAX_BODY_BYTES + 1);
        assert!(check(&page("x", &big)).is_err(), "too big");
        assert_eq!(one_line("a\r\n\u{2028}b\u{85}  c"), "a b c");
    }

    #[tokio::test]
    async fn a_writer_replaces_only_the_version_it_read() {
        let pool = connect_in_memory().await.expect("connect");
        let created = write(
            &pool,
            page("kestrel-hosting", "Hetzner"),
            false,
            Over::Read(None),
        )
        .await
        .expect("write");
        assert!(matches!(created, Written::Created { .. }), "{created:?}");
        // Another writer that read nothing: refused.
        let blind = write(
            &pool,
            page("kestrel-hosting", "Render"),
            false,
            Over::Read(None),
        )
        .await
        .expect("write");
        assert!(
            matches!(blind, Written::Stale { now: Some(_) }),
            "{blind:?}"
        );
        let read = get(&pool, "kestrel-hosting")
            .await
            .expect("get")
            .expect("page");
        assert_eq!(read.domain, "infrastructure", "lower-case");
        let version = read.version();
        let replaced = write(
            &pool,
            page("kestrel-hosting", "Fly.io. Was Hetzner until 2026-11-20."),
            false,
            Over::Read(Some(&version)),
        )
        .await
        .expect("write");
        assert_eq!(
            replaced,
            Written::Replaced {
                id: read.id.clone(),
                was_chars: 7
            }
        );
        // The version read is gone now: a second write on it is refused.
        let late = write(
            &pool,
            page("kestrel-hosting", "Render"),
            false,
            Over::Read(Some(&version)),
        )
        .await
        .expect("write");
        assert!(matches!(late, Written::Stale { .. }), "{late:?}");
        let again = get(&pool, "kestrel-hosting")
            .await
            .expect("get")
            .expect("page");
        let same = write(
            &pool,
            page("kestrel-hosting", "Fly.io. Was Hetzner until 2026-11-20."),
            false,
            Over::Read(Some(&again.version())),
        )
        .await
        .expect("write");
        assert_eq!(same, Written::Unchanged { id: read.id });
    }

    #[tokio::test]
    async fn a_page_keeps_its_versions_and_its_last_when_forgotten() {
        let pool = connect_in_memory().await.expect("connect");
        let first = write(
            &pool,
            page("kestrel-hosting", "Hetzner, Falkenstein"),
            false,
            Over::Any,
        )
        .await
        .expect("write");
        let id = id_of(&first).to_string();
        let moved = write(
            &pool,
            page(
                "kestrel-hosting",
                "Fly.io, Amsterdam. Was Hetzner until 2026-11-20.",
            ),
            false,
            Over::Any,
        )
        .await
        .expect("write");
        assert_eq!(id_of(&moved), id, "a new version of the page, same id");
        let kept = versions(&pool, "kestrel-hosting", 10)
            .await
            .expect("versions");
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].body, "Hetzner, Falkenstein");
        assert_eq!(kept[0].ended_by, "replaced");

        // On the dashboard: set by the owner.
        write(
            &pool,
            page(
                "kestrel-hosting",
                "Fly.io, Amsterdam. Was Hetzner until 2026-11-20.",
            ),
            true,
            Over::Any,
        )
        .await
        .expect("write");
        assert!(
            get(&pool, "kestrel-hosting")
                .await
                .expect("get")
                .expect("page")
                .set_by_owner
        );

        assert!(forget(&pool, "kestrel-hosting").await.expect("forget"));
        assert!(!forget(&pool, "kestrel-hosting").await.expect("again"));
        assert!(get(&pool, "kestrel-hosting").await.expect("get").is_none());
        let kept = versions(&pool, "kestrel-hosting", 10)
            .await
            .expect("versions");
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[0].ended_by, "forgotten");
        assert!(kept[0].set_by_owner);

        // At most MAX_VERSIONS are kept.
        for n in 0..MAX_VERSIONS + 5 {
            write(
                &pool,
                page("kestrel-hosting", &format!("v{n}")),
                false,
                Over::Any,
            )
            .await
            .expect("write");
        }
        assert_eq!(
            versions(&pool, "kestrel-hosting", 100)
                .await
                .expect("versions")
                .len(),
            MAX_VERSIONS as usize
        );
    }

    #[tokio::test]
    async fn pages_are_listed_searched_and_linked() {
        let pool = connect_in_memory().await.expect("connect");
        write(
            &pool,
            NewPage {
                slug: "kestrel",
                title: "Kestrel",
                summary: "Tidewater's shipment API.",
                domain: "projects",
                body: "A Go API. Hosting: see [[kestrel-hosting]]. Database: [[neon]].",
            },
            false,
            Over::Any,
        )
        .await
        .expect("write");
        write(
            &pool,
            page(
                "kestrel-hosting",
                "Runs on Fly.io in Amsterdam; staging Postgres on port 6544.",
            ),
            false,
            Over::Any,
        )
        .await
        .expect("write");
        write(
            &pool,
            NewPage {
                slug: "rotterdam-fair",
                title: "鹿特丹展会",
                summary: "12 月的港口物流展会。",
                domain: "events",
                body: "12 月 9 号到 12 号在鹿特丹。",
            },
            false,
            Over::Any,
        )
        .await
        .expect("write");

        let all = list(&pool, 10).await.expect("list");
        assert_eq!(
            all.iter().map(|h| h.slug.as_str()).collect::<Vec<_>>(),
            ["rotterdam-fair", "kestrel-hosting", "kestrel"],
            "by domain, then slug"
        );
        let recent = list_recent(&pool, 1).await.expect("recent");
        assert_eq!(recent[0].slug, "rotterdam-fair", "the newest first");
        let port = search(&pool, "What port does staging Postgres use?", 10)
            .await
            .expect("search");
        assert_eq!(
            port.first().map(|h| h.slug.as_str()),
            Some("kestrel-hosting")
        );
        let trip = search(&pool, "12 月 鹿特丹", 10).await.expect("search");
        assert_eq!(
            trip.first().map(|h| h.slug.as_str()),
            Some("rotterdam-fair")
        );
        assert!(
            search(&pool, "zebracorn", 10)
                .await
                .expect("search")
                .is_empty()
        );

        assert_eq!(
            linked_from(&pool, "kestrel-hosting").await.expect("linked"),
            ["kestrel"]
        );
        let body = get(&pool, "kestrel")
            .await
            .expect("get")
            .expect("page")
            .body;
        assert_eq!(
            missing(&pool, &links(&body)).await.expect("missing"),
            ["neon"]
        );
    }

    #[tokio::test]
    async fn a_page_keeps_the_turns_it_was_written_in() {
        use crate::agent::conversations::Role;
        let pool = connect_in_memory().await.expect("connect");
        let chat = conversations::heartbeat_chat(&pool, "webchat:1", "notes")
            .await
            .expect("chat");
        let turn = conversations::record_in_chat(&pool, &chat, Role::User, "Kestrel moved")
            .await
            .expect("record")
            .expect("turn");
        let written = write(&pool, page("kestrel-hosting", "Fly.io"), false, Over::Any)
            .await
            .expect("write");
        let id = id_of(&written);
        note_source(&pool, id, &turn).await.expect("note");
        note_source(&pool, id, "gone")
            .await
            .expect("a turn not there");
        assert_eq!(sources(&pool, id).await.expect("sources"), [turn]);
    }
}
