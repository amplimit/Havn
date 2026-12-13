//! Per-agent skill metadata repo (spec §9.5).
//!
//! The runtime's `skills_index` table holds the FTS-mirrored body of
//! every active skill plus the curator-relevant signals (`source`,
//! `pinned`, `last_used_at`, `use_count`, `archived_at`). Authoritative
//! file-on-disk lives at `workspace/skills/<name>/SKILL.md`; this row
//! is the index that retrieval and the curator pass query.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::Result;
use crate::agent::conversations::Keywords;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// Given to every agent by the gateway's operator (issue #447); read
    /// only.
    Bundled,
    Workspace,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Self::Bundled => "bundled",
            Self::Workspace => "workspace",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "bundled" => Self::Bundled,
            _ => Self::Workspace,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CuratableSkill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub body: String,
    pub source: Source,
    pub pinned: bool,
    pub last_used_at: Option<DateTime<Utc>>,
    pub use_count: i64,
    /// When it was installed, or last changed or put back.
    #[serde(default)]
    pub installed_at: Option<DateTime<Utc>>,
    /// Its directory under the workspace's `skills/`.
    #[serde(default)]
    pub dir: Option<String>,
}

impl CuratableSkill {
    /// Since when nobody has used or changed it.
    #[must_use]
    pub fn idle_since(&self) -> Option<DateTime<Utc>> {
        self.last_used_at.max(self.installed_at)
    }
}

/// A directory of `skills/` whose skill is not used, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillProblem {
    pub dir: String,
    pub error: String,
}

/// A skill as its SKILL.md has it.
#[derive(Debug, Clone, Copy)]
pub struct Installed<'a> {
    pub source: Source,
    pub dir: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub body: &'a str,
}

/// What a [`CuratableSkill`] is read from.
const COLUMNS: &str = "id, name, description, body, source, pinned, last_used_at, use_count, \
                       installed_at, dir";

/// Why a skill whose directory is gone is not used.
const GONE: &str = "its directory is gone";

/// Put `skill` in the index, or what changed of it. Its uses and pin are
/// kept; one that was archived or gone is active again, as installed now.
pub async fn put(db: impl sqlx::SqliteExecutor<'_>, skill: Installed<'_>) -> Result<bool> {
    let res = sqlx::query(
        "INSERT INTO skills_index (id, name, description, body, source, dir) \
         VALUES (?1, ?2, ?3, ?4, ?7, ?5) \
         ON CONFLICT(name) DO UPDATE SET \
           description  = excluded.description, \
           body         = excluded.body, \
           source       = excluded.source, \
           dir          = excluded.dir, \
           unusable     = NULL, \
           installed_at = iif(archived_at IS NULL AND unusable IS NOT ?6 \
                              AND description IS excluded.description \
                              AND body IS excluded.body, \
                              installed_at, excluded.installed_at), \
           archived_at  = NULL \
         WHERE description IS NOT excluded.description OR body IS NOT excluded.body \
            OR dir IS NOT excluded.dir OR source IS NOT excluded.source OR unusable IS NOT NULL OR archived_at IS NOT NULL",
    )
    .bind(uuid::Uuid::now_v7().to_string())
    .bind(skill.name)
    .bind(skill.description)
    .bind(skill.body)
    .bind(skill.dir)
    .bind(GONE)
    .bind(skill.source.as_str())
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// [`put`] `skill`, one of the workspace's `installed`. Given another name
/// where it is, it stays the skill it was, with its uses and pin.
pub async fn put_among(
    db: &mut sqlx::SqliteConnection,
    skill: Installed<'_>,
    installed: &[Installed<'_>],
) -> Result<bool> {
    if skill.source == Source::Bundled {
        return put(&mut *db, skill).await;
    }
    let before: Option<String> = sqlx::query_scalar(
        "SELECT name FROM skills_index \
         WHERE dir = ?1 AND source = 'workspace' AND archived_at IS NULL \
           AND unusable IS NOT ?2 \
           AND NOT EXISTS (SELECT 1 FROM skills_index WHERE name = ?3)",
    )
    .bind(skill.dir)
    .bind(GONE)
    .bind(skill.name)
    .fetch_optional(&mut *db)
    .await?;
    if let Some(before) = before.filter(|b| installed.iter().all(|s| s.name != *b)) {
        sqlx::query("UPDATE skills_index SET name = ?1 WHERE name = ?2")
            .bind(skill.name)
            .bind(before)
            .execute(&mut *db)
            .await?;
    }
    put(&mut *db, skill).await
}

/// Make the index say what the workspace's `skills/` holds, and those given
/// to every agent: `installed`, and the directories whose skill cannot be
/// used. A skill of the workspace in neither is not used, and keeps its uses
/// and pin for when it is back.
pub async fn sync(
    pool: &SqlitePool,
    installed: &[Installed<'_>],
    problems: &[SkillProblem],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    for skill in installed {
        put_among(&mut tx, *skill, installed).await?;
    }
    let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT name, dir, unusable FROM skills_index \
         WHERE source = 'workspace' AND archived_at IS NULL",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (name, dir, unusable) in rows {
        // What is in the directory of one that is gone is another skill.
        if installed.iter().any(|s| s.name == name) || unusable.as_deref() == Some(GONE) {
            continue;
        }
        let why = problems
            .iter()
            .find(|p| Some(&p.dir) == dir.as_ref())
            .map_or(GONE, |p| p.error.as_str());
        if unusable.as_deref() != Some(why) {
            sqlx::query("UPDATE skills_index SET unusable = ?1 WHERE name = ?2")
                .bind(why)
                .bind(&name)
                .execute(&mut *tx)
                .await?;
        }
    }
    let given: Vec<&str> = installed
        .iter()
        .filter(|s| s.source == Source::Bundled)
        .map(|s| s.name)
        .collect();
    // The uses and pin there may be of the workspace's own by that name.
    sqlx::query(
        "UPDATE skills_index SET source = 'workspace', dir = NULL, unusable = ?2 \
         WHERE source = 'bundled' AND archived_at IS NULL \
         AND name NOT IN (SELECT value FROM json_each(?1))",
    )
    .bind(serde_json::json!(given).to_string())
    .bind(GONE)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The directory the index last had skill `name` in.
pub async fn dir_of(pool: &SqlitePool, name: &str) -> Result<Option<String>> {
    let dir: Option<Option<String>> =
        sqlx::query_scalar("SELECT dir FROM skills_index WHERE name = ?1 AND archived_at IS NULL")
            .bind(name)
            .fetch_optional(pool)
            .await?;
    Ok(dir.flatten())
}

/// Whether the index holds a skill `name` that is not archived, used or not.
pub async fn holds(pool: &SqlitePool, name: &str) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM skills_index WHERE name = ?1 AND archived_at IS NULL)",
    )
    .bind(name)
    .fetch_one(pool)
    .await?)
}

/// Take skill `name` out of the index; whether it was there. An archived
/// one stays, in the trail of what was retired.
pub async fn remove(pool: &SqlitePool, name: &str) -> Result<bool> {
    let res = sqlx::query("DELETE FROM skills_index WHERE name = ?1 AND archived_at IS NULL")
        .bind(name)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Skills the curator is allowed to consider:
/// - `source = workspace` (those given to every agent are not this one's)
/// - `pinned = 0` (operator / agent has marked it sacred)
/// - `archived_at IS NULL` (not already archived)
/// - `unusable IS NULL` (its files are there, and can be read)
///
/// Ordered by `last_used_at NULLS FIRST` so the rule-based aging phase
/// hits the cold candidates first. Bounded by `limit` so a runaway
/// curator doesn't try to reason about thousands of skills in one LLM
/// call (spec §9.5 implies a per-pass cap).
pub async fn list_curatable(pool: &SqlitePool, limit: u32) -> Result<Vec<CuratableSkill>> {
    let rows: Vec<Row> = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM skills_index \
         WHERE source = 'workspace' AND pinned = 0 AND archived_at IS NULL \
           AND unusable IS NULL \
         ORDER BY (last_used_at IS NOT NULL), last_used_at, name \
         LIMIT ?1",
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(CuratableSkill::from).collect())
}

/// Soft-archive a skill by name. Mirrors memory's `forget` shape:
/// sets `archived_at = now`. Returns `true` when a row was flipped.
/// The on-disk SKILL.md is moved separately by the curator (it has the
/// workspace path; this repo just owns the DB column).
pub async fn archive(pool: &SqlitePool, name: &str) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE skills_index \
         SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE name = ?1 AND archived_at IS NULL",
    )
    .bind(name)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Every active row, regardless of source / pinned state. For the
/// dashboard `/skills` page — operators want to see what's installed,
/// including bundled skills they can't curate, but not those that cannot
/// be used ([`SkillProblem`]).
pub async fn list_all_active(pool: &SqlitePool, limit: u32) -> Result<Vec<CuratableSkill>> {
    let rows: Vec<Row> = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM skills_index \
         WHERE archived_at IS NULL AND unusable IS NULL \
         ORDER BY (source = 'bundled') DESC, name ASC \
         LIMIT ?1",
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(CuratableSkill::from).collect())
}

/// Archived rows for the audit trail. `like_pattern` lets the caller
/// filter by suffix (`@archived:%`, `@forgotten:%`) — but the dashboard
/// just calls with `%` to get all. Newest archived first.
pub async fn list_archived(pool: &SqlitePool, limit: u32) -> Result<Vec<CuratableSkill>> {
    let rows: Vec<Row> = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM skills_index \
         WHERE archived_at IS NOT NULL \
         ORDER BY archived_at DESC \
         LIMIT ?1",
    )))
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(CuratableSkill::from).collect())
}

// ---------------------------------------------------------------- //
// Keyword retrieval — FTS5 + use count (spec §13).                 //
// ---------------------------------------------------------------- //

/// Active skills with the terms of `query`
/// ([`query_terms`](crate::agent::conversations::query_terms), any of
/// them) in their name, description or body, those with more of the terms
/// first, then by how well the longer ones match, at most `limit`.
pub async fn search(pool: &SqlitePool, query: &str, limit: u32) -> Result<Vec<CuratableSkill>> {
    let Some(terms) = Keywords::of(query, 2) else {
        return Ok(Vec::new());
    };
    const SEARCHED: [&str; 3] = ["s.name", "s.description", "s.body"];
    let sql = format!(
        "{}SELECT s.id, s.name, s.description, s.body, s.source, s.pinned, s.last_used_at, \
                s.use_count, s.installed_at, s.dir \
         FROM skills_index s {}WHERE s.archived_at IS NULL AND s.unusable IS NULL AND {} \
         ORDER BY {}s.name LIMIT ?",
        terms.with("skills_fts"),
        terms.join("s"),
        terms.any(&SEARCHED),
        terms.order(&SEARCHED),
    );
    let mut q = sqlx::query_as::<_, Row>(sqlx::AssertSqlSafe(sql));
    if let Some(matched) = terms.matched() {
        q = q.bind(matched);
    }
    for like in terms
        .any_binds(SEARCHED.len())
        .into_iter()
        .chain(terms.order_binds(SEARCHED.len()))
    {
        q = q.bind(like);
    }
    let rows: Vec<Row> = q.bind(limit).fetch_all(pool).await?;
    Ok(rows.into_iter().map(CuratableSkill::from).collect())
}

/// Bump `use_count` + `last_used_at` for the given (already-truncated
/// to top-K) ids, as memory's recall bump does.
pub async fn bump_use_for(pool: &SqlitePool, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let placeholders = (0..ids.len())
        .map(|i| format!("?{}", i + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "UPDATE skills_index \
         SET use_count = use_count + 1, \
             last_used_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE id IN ({placeholders})"
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for id in ids {
        q = q.bind(id);
    }
    q.execute(pool).await?;
    Ok(())
}

/// Mark a skill as pinned (or unpinned). Pinned skills are excluded
/// from `list_curatable` so the curator never touches them.
pub async fn set_pinned(pool: &SqlitePool, name: &str, pinned: bool) -> Result<bool> {
    let res = sqlx::query("UPDATE skills_index SET pinned = ?1 WHERE name = ?2")
        .bind(i64::from(pinned))
        .bind(name)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    id: String,
    name: String,
    description: String,
    body: String,
    source: String,
    pinned: i64,
    last_used_at: Option<DateTime<Utc>>,
    use_count: i64,
    installed_at: Option<DateTime<Utc>>,
    dir: Option<String>,
}

impl From<Row> for CuratableSkill {
    fn from(r: Row) -> Self {
        Self {
            id: r.id,
            name: r.name,
            description: r.description,
            body: r.body,
            source: Source::parse(&r.source),
            pinned: r.pinned != 0,
            last_used_at: r.last_used_at,
            use_count: r.use_count,
            installed_at: r.installed_at,
            dir: r.dir,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::agent::connect_in_memory;

    async fn insert(
        pool: &SqlitePool,
        name: &str,
        source: &str,
        pinned: i64,
        last_used_offset_days: Option<i64>,
        archived: bool,
    ) {
        sqlx::query(
            "INSERT INTO skills_index (id, name, description, body, source, pinned, last_used_at, archived_at) \
             VALUES (?1, ?2, 'd', 'b', ?3, ?4, \
                CASE WHEN ?5 IS NULL THEN NULL \
                     ELSE strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?6) END, \
                CASE WHEN ?7 = 1 THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') ELSE NULL END)",
        )
        .bind(uuid::Uuid::now_v7().to_string())
        .bind(name)
        .bind(source)
        .bind(pinned)
        .bind(last_used_offset_days)
        .bind(last_used_offset_days.map_or(String::new(), |d| format!("{d} days")))
        .bind(i64::from(archived))
        .execute(pool)
        .await
        .expect("insert");
    }

    #[tokio::test]
    async fn list_curatable_excludes_bundled_pinned_archived() {
        let pool = connect_in_memory().await.expect("connect");
        insert(&pool, "bundled-one", "bundled", 0, Some(0), false).await;
        insert(&pool, "pinned-one", "workspace", 1, Some(0), false).await;
        insert(&pool, "archived-one", "workspace", 0, Some(0), true).await;
        insert(&pool, "active-cold", "workspace", 0, Some(-100), false).await;
        insert(&pool, "active-hot", "workspace", 0, Some(0), false).await;
        insert(&pool, "active-never", "workspace", 0, None, false).await;

        let curatable = list_curatable(&pool, 50).await.expect("list");
        let names: Vec<&str> = curatable.iter().map(|s| s.name.as_str()).collect();
        assert!(!names.contains(&"bundled-one"));
        assert!(!names.contains(&"pinned-one"));
        assert!(!names.contains(&"archived-one"));
        assert!(names.contains(&"active-cold"));
        assert!(names.contains(&"active-hot"));
        assert!(names.contains(&"active-never"));

        // Order: never-used first (NULL last_used), then oldest used, then newest.
        assert_eq!(names[0], "active-never");
        assert_eq!(names[1], "active-cold");
        assert_eq!(names[2], "active-hot");
    }

    #[tokio::test]
    async fn archive_then_excluded() {
        let pool = connect_in_memory().await.expect("connect");
        insert(&pool, "k", "workspace", 0, Some(-200), false).await;
        assert!(archive(&pool, "k").await.expect("archive"));
        assert!(!archive(&pool, "k").await.expect("archive idempotent"));
        let curatable = list_curatable(&pool, 50).await.expect("list");
        assert!(curatable.iter().all(|s| s.name != "k"));
    }

    #[tokio::test]
    async fn pinning_excludes_from_curator() {
        let pool = connect_in_memory().await.expect("connect");
        insert(&pool, "k", "workspace", 0, Some(-200), false).await;
        assert!(set_pinned(&pool, "k", true).await.expect("pin"));
        let curatable = list_curatable(&pool, 50).await.expect("list");
        assert!(curatable.iter().all(|s| s.name != "k"));
        assert!(set_pinned(&pool, "k", false).await.expect("unpin"));
        let curatable = list_curatable(&pool, 50).await.expect("list");
        assert!(curatable.iter().any(|s| s.name == "k"));
    }

    /// A skill is found by a word inside its Chinese description (issue
    /// #431), the one with more of the words first, archived ones never.
    #[tokio::test]
    async fn search_finds_a_word_inside_a_chinese_description() {
        let pool = connect_in_memory().await.expect("connect");
        for (id, name, description, archived) in [
            ("s1", "expense-report", "整理出差报销单据", false),
            ("s2", "trip-plan", "安排出差的行程和酒店", false),
            ("s3", "old-trip", "出差申请", true),
            ("s4", "daily", "整理今天的日报", false),
            ("s5", "users", "用户管理和权限", false),
            ("s6", "translate", "翻訳して保存します", false),
            ("s7", "go-script", "Go 项目的脚本模板", false),
        ] {
            sqlx::query(
                "INSERT INTO skills_index (id, name, description, body, archived_at) \
                 VALUES (?1, ?2, ?3, 'steps', CASE WHEN ?4 THEN 'now' END)",
            )
            .bind(id)
            .bind(name)
            .bind(description)
            .bind(archived)
            .execute(&pool)
            .await
            .expect("insert");
        }
        let names = |q: &'static str| {
            let pool = pool.clone();
            async move {
                let found = search(&pool, q, 5).await.expect("search");
                found.into_iter().map(|s| s.name).collect::<Vec<_>>()
            }
        };
        assert_eq!(names("报销").await, ["expense-report"]);
        assert_eq!(names("出差 酒店").await, ["trip-plan", "expense-report"]);
        // 出差报销 by its pairs: 出差 and 报销; trip-plan has only 出差.
        assert_eq!(names("出差报销").await, ["expense-report"]);
        assert!(names("机票").await.is_empty());
        // A message as it is written, with no spaces: by two of its pairs
        // of characters (整理, 出差, 报销); trip-plan has only 出差.
        assert_eq!(names("帮我整理这次出差的报销").await, ["expense-report"]);
        assert_eq!(names("订一下出差的酒店").await[0], "trip-plan");
        // One pair alone says little: 今天 is all 今天天气怎么样 shares
        // with 整理今天的日报.
        assert!(names("今天天气怎么样").await.is_empty());
        assert_eq!(names("今天的日报").await, ["daily"]);
        // Hiragana endings are not looked for: お願いします shares します
        // with 翻訳して保存します.
        assert!(names("お願いします").await.is_empty());
        // One Chinese character alone is no term: 用 is not looked for
        // inside 用户.
        assert_eq!(names("用Go写个脚本").await, ["go-script"]);
        // Pairs with a particle say nothing: 天的, 改到 and 午了 are not
        // looked for, and 明天的 is not two pairs.
        assert!(names("明天的会议改到下午了吗").await.is_empty());
        assert!(names("帮我把这个文件发送到群里").await.is_empty());
        // Each run of a message counts its own pairs: 出差 of the first
        // still counts in the second, with 报销.
        assert_eq!(
            names("我下周出差，出差回来怎么报销").await,
            ["expense-report"]
        );
        // A word written on its own is looked for as one, though a pair
        // of the sentence before it is the same.
        assert!(
            names("帮我整理这次出差的报销 出差")
                .await
                .contains(&"trip-plan".to_string())
        );
    }

    /// A short Latin word is looked for as a whole word: "ok" is not
    /// inside "look", and "CI" is kept in a longer message.
    #[tokio::test]
    async fn search_looks_for_a_short_latin_word_as_a_word() {
        let pool = connect_in_memory().await.expect("connect");
        for (id, name, body) in [
            ("s1", "code-review", "Look at the diff and book the notes"),
            ("s2", "ci-fix", "When the CI fails, read its log"),
            ("s3", "deploy", "用CI部署到生产"),
        ] {
            sqlx::query(
                "INSERT INTO skills_index (id, name, description, body) VALUES (?1, ?2, 'd', ?3)",
            )
            .bind(id)
            .bind(name)
            .bind(body)
            .execute(&pool)
            .await
            .expect("insert");
        }
        let names = |q: String| {
            let pool = pool.clone();
            async move {
                let found = search(&pool, &q, 5).await.expect("search");
                found.into_iter().map(|s| s.name).collect::<Vec<_>>()
            }
        };
        assert!(names("ok".into()).await.is_empty());
        let ci = names("please fix the CI".into()).await;
        assert_eq!(ci.len(), 2, "{ci:?}");
        assert!(ci.contains(&"ci-fix".to_string()) && ci.contains(&"deploy".to_string()));
        assert!(names("what is the".into()).await.is_empty());
        // A block with no spaces, such as base64, is no term; the rest of
        // the message still is.
        let pasted = format!("diff {}", "QUJD".repeat(20_000));
        assert_eq!(names(pasted).await, ["code-review"]);
    }
}
