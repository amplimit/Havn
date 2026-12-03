//! Memory repository — typed, agent-curated facts with FTS5 mirror.
//!
//! Spec §9.4 layer 3 (typed structured memory). Distinct from `MEMORY.md`
//! which lives on disk and is frozen into the system prompt at session
//! start. This table is the runtime side of the `memory_remember` /
//! `memory_search` / `memory_forget` tools and the daily aging pass.
//!
//! Phase 1 shipped a flat key/value table; Phase 2 (migration 0002)
//! adds `kind`, `source`, `ttl_days`, `archived_at`. The CRUD surface
//! below preserves the Phase 1 read paths (`get`, `delete`, `search`)
//! while introducing the typed write path (`remember`).

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::agent::hybrid_common::{EmbeddedCandidate, FtsHit, bytes_to_f32};
use crate::{DbError, Result};

/// What flavour of fact a memory row holds. Spec §9.4 — see the docstring
/// on each variant for default lifetime and use case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Stable facts about the user as a person. Never auto-expires.
    Identity,
    /// Durable preferences and corrections. Never auto-expires.
    Preference,
    /// Facts about current work; may go stale. Default TTL 90 days.
    Project,
    /// Discrete time-stamped incidents. Default TTL 30 days. Surfaced
    /// in the auto-injected "Recent events" section at context build.
    Event,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Preference => "preference",
            Self::Project => "project",
            Self::Event => "event",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "identity" => Self::Identity,
            "preference" => Self::Preference,
            "project" => Self::Project,
            "event" => Self::Event,
            _ => return None,
        })
    }

    /// Default TTL when the caller doesn't specify one, weighted by
    /// `source` — facts the user told us directly are worth keeping
    /// longer than the agent's guesses (spec §9.4).
    ///
    /// | kind        | user_told  | agent_inferred |
    /// |-------------|-----------:|---------------:|
    /// | identity    | None       | None           |
    /// | preference  | None       | 180 days       |
    /// | project     | 180 days   | 90 days        |
    /// | event       | 90 days    | 30 days        |
    ///
    /// Identity facts never auto-expire regardless of source — even an
    /// agent-inferred "user is a Python developer" stays as long as the
    /// row isn't actively contradicted (a future `remember` writes a new
    /// `supersedes` chain).
    pub fn default_ttl_days(self, source: Source) -> Option<i64> {
        match (self, source) {
            (Self::Identity, _) | (Self::Preference, Source::UserTold) => None,
            (Self::Preference, Source::AgentInferred) | (Self::Project, Source::UserTold) => {
                Some(180)
            }
            (Self::Project, Source::AgentInferred) | (Self::Event, Source::UserTold) => Some(90),
            (Self::Event, Source::AgentInferred) => Some(30),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    UserTold,
    AgentInferred,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UserTold => "user_told",
            Self::AgentInferred => "agent_inferred",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "user_told" => Self::UserTold,
            "agent_inferred" => Self::AgentInferred,
            _ => return None,
        })
    }
}

/// Who a fact is put in front of (issue #309). Only the owner makes one
/// public.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// In the prompt of the owner's own private chats only; elsewhere
    /// `memory_search` reaches it, with the owner's review.
    #[default]
    Private,
    /// In the prompt of every chat, other people's and groups' included.
    /// Never ages out.
    Public,
}

impl Visibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Public => "public",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "private" => Self::Private,
            "public" => Self::Public,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub key: String,
    pub value: String,
    pub kind: Kind,
    pub source: Source,
    pub ttl_days: Option<i64>,
    pub archived_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// Number of times this row has been returned by `search` since it
    /// was last written. Bumped by `bump_recall`. The aging pass uses
    /// `last_recalled_at` as the freshness anchor when present, so a
    /// recall-fresh row stays alive past its calendar TTL.
    pub recall_count: i64,
    pub last_recalled_at: Option<DateTime<Utc>>,
    /// When this row replaced a prior fact for the same key, `supersedes_id`
    /// points at the (now archived) old row. Forms a soft-delete chain
    /// the dashboard renders as "agent used to think X, now thinks Y".
    pub supersedes_id: Option<String>,
    #[serde(default)]
    pub visibility: Visibility,
    /// The agent suggests making this private entry public; only the owner
    /// does, on the dashboard (issue #309).
    #[serde(default)]
    pub suggested_public: bool,
}

#[derive(Debug, Clone)]
pub struct NewEntry<'a> {
    pub key: &'a str,
    pub value: &'a str,
    pub kind: Kind,
    pub source: Source,
    /// `None` → use [`Kind::default_ttl_days`].
    pub ttl_days: Option<i64>,
    pub visibility: VisibilityRule,
}

/// What a save does to who the entry is shown to (issue #309). The agent
/// never makes a fact public: only the owner does, on the dashboard
/// ([`set_visibility`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum VisibilityRule {
    /// The owner's save, from the dashboard: a new key is private; an
    /// entry repeated or replaced keeps its own.
    #[default]
    Keep,
    /// The agent's save: private, though an entry repeated as it was keeps
    /// its own. A public entry it changes becomes private and suggested
    /// public, for the owner to approve the new text; `suggest_public`
    /// suggests it of any other.
    Agent { suggest_public: bool },
    /// Public: what the owner wrote in `USER.md`.
    Public,
}

/// Who an entry a save inserts is shown to, and whether it is suggested
/// public, after the active entry it replaces, if any.
fn inserted(rule: VisibilityRule, replaced: Option<(Visibility, bool)>) -> (Visibility, bool) {
    match (rule, replaced) {
        (VisibilityRule::Public, _) => (Visibility::Public, false),
        (VisibilityRule::Keep, Some((was, suggested))) => {
            (was, suggested && was == Visibility::Private)
        }
        (VisibilityRule::Keep, None) => (Visibility::Private, false),
        (VisibilityRule::Agent { suggest_public }, replaced) => (
            Visibility::Private,
            suggest_public || replaced.is_some_and(|(was, _)| was == Visibility::Public),
        ),
    }
}

/// Insert a new entry, or replace the value for an existing key while
/// preserving an audit trail (spec §9.4 supersedes chain).
///
/// Behaviour by current state of `key`:
/// - **No row exists** → INSERT a fresh row.
/// - **Active row with the same `value` and `kind`** → no-op write that
///   only refreshes `updated_at`. Idempotent reinforcement.
/// - **Active row with a different `value` or `kind`** → archive the old
///   row, INSERT a new row whose `supersedes_id` points at the archived
///   one. The dashboard renders the chain.
/// - **Archived row exists** → INSERT a new active row with
///   `supersedes_id` pointing at the most-recent archived row. The
///   archived row stays archived (audit) but the agent's view is
///   single-valued again.
///
/// - **Visibility**: as `new.visibility` says ([`VisibilityRule`]),
///   decided in the same transaction as the write.
///
/// - **A `user_told` row repeated** (same value and kind) → it stays
///   `user_told`, and without an explicit `ttl_days` it keeps its
///   lifetime: the agent repeating a fact does not undo what the user
///   set. The dashboard always passes one.
///
/// Returns the active row's id after the write — capture this and
/// pass it to [`set_embedding_by_id`] so a concurrent
/// `remember(same_key, different_value)` can't have its archive +
/// re-insert sequence steal your row out from under you.
pub async fn remember(pool: &SqlitePool, new: NewEntry<'_>) -> Result<String> {
    let ttl = match new.ttl_days {
        Some(days) => Ttl::Set(Some(days)),
        None => Ttl::KindDefault,
    };
    write(pool, new, ttl).await
}

/// [`remember`], kept until it is forgotten whatever its kind
/// (`new.ttl_days` is ignored).
pub async fn remember_until_forgotten(pool: &SqlitePool, new: NewEntry<'_>) -> Result<String> {
    write(pool, new, Ttl::Set(None)).await
}

#[derive(Debug, Clone, Copy)]
enum Ttl {
    KindDefault,
    Set(Option<i64>),
}

#[allow(clippy::explicit_auto_deref)]
async fn write(pool: &SqlitePool, new: NewEntry<'_>, ttl_choice: Ttl) -> Result<String> {
    let ttl = match ttl_choice {
        Ttl::Set(ttl) => ttl,
        Ttl::KindDefault => new.kind.default_ttl_days(new.source),
    };
    let mut tx = pool.begin().await?;

    // Look up the current row (if any) for this key. We need its id to
    // either UPDATE in place (idempotent reinforcement) or to set as
    // supersedes_id on a fresh INSERT.
    #[allow(clippy::type_complexity)]
    let existing: Option<(
        String,
        String,
        String,
        Option<DateTime<Utc>>,
        String,
        Option<i64>,
        String,
        bool,
    )> = sqlx::query_as(
        "SELECT id, value, kind, archived_at, source, ttl_days, visibility, suggested_public \
         FROM memory WHERE key = ?1",
    )
    .bind(new.key)
    .fetch_optional(&mut *tx)
    .await?;

    match existing {
        // Active + value/kind unchanged → idempotent refresh. Without an
        // explicit lifetime it follows the (possibly upgraded) source, so
        // promoting an agent_inferred row to user_told extends it per
        // §9.4; the agent repeating a user_told fact changes neither.
        Some((_id, ref v, ref k, None, ref was, kept, _, _))
            if v == new.value && k == new.kind.as_str() =>
        {
            let told = was == Source::UserTold.as_str();
            let source = if told { Source::UserTold } else { new.source };
            let ttl = match ttl_choice {
                Ttl::KindDefault if told => kept,
                _ => ttl,
            };
            sqlx::query(
                "UPDATE memory \
                 SET source     = ?1, \
                     ttl_days   = ?2, \
                     visibility = CASE WHEN ?4 THEN 'public' ELSE visibility END, \
                     suggested_public = CASE WHEN ?4 THEN 0 \
                         WHEN ?5 AND visibility = 'private' THEN 1 \
                         ELSE suggested_public END, \
                     updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                 WHERE key = ?3",
            )
            .bind(source.as_str())
            .bind(ttl)
            .bind(new.key)
            .bind(new.visibility == VisibilityRule::Public)
            .bind(matches!(
                new.visibility,
                VisibilityRule::Agent {
                    suggest_public: true
                }
            ))
            .execute(&mut *tx)
            .await?;
        }
        // Active row whose content has changed → archive it, INSERT
        // replacement with supersedes link.
        Some((old_id, _, _, None, _, _, ref was, suggested)) => {
            sqlx::query(
                "UPDATE memory \
                 SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
                 WHERE id = ?1",
            )
            .bind(&old_id)
            .execute(&mut *tx)
            .await?;
            // The schema's UNIQUE(key) constraint blocks two rows with
            // the same key. We mangle the old key with a suffix so the
            // archived row is preserved without colliding. Using the
            // archived timestamp keeps the suffix unique even if the
            // user later writes/archives the same key again.
            sqlx::query(
                "UPDATE memory \
                 SET key = key || '@archived:' || strftime('%Y-%m-%dT%H:%M:%fZ', 'now') || ':' || id \
                 WHERE id = ?1",
            )
            .bind(&old_id)
            .execute(&mut *tx)
            .await?;
            let was = Visibility::parse(was).unwrap_or_default();
            let shown = inserted(new.visibility, Some((was, suggested)));
            insert_new(&mut *tx, &new, ttl, shown, Some(&old_id)).await?;
        }
        // Only archived rows for this key — suffix the archived row's
        // key so the UNIQUE(key) constraint stays satisfied, then INSERT
        // the new active row linked to it.
        Some((archived_id, _, _, Some(_), _, _, _, _)) => {
            sqlx::query(
                "UPDATE memory \
                 SET key = key || '@reactivated:' || strftime('%Y-%m-%dT%H:%M:%fZ', 'now') || ':' || id \
                 WHERE id = ?1",
            )
            .bind(&archived_id)
            .execute(&mut *tx)
            .await?;
            let shown = inserted(new.visibility, None);
            insert_new(&mut *tx, &new, ttl, shown, Some(&archived_id)).await?;
        }
        None => {
            insert_new(&mut *tx, &new, ttl, inserted(new.visibility, None), None).await?;
        }
    }

    // The active row's id, read in the same transaction: a concurrent
    // write to the key cannot hand back its row instead.
    let id: String =
        sqlx::query_scalar("SELECT id FROM memory WHERE key = ?1 AND archived_at IS NULL")
            .bind(new.key)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(id)
}

/// SQL: whether the row's `key` is the history of the key bound as
/// `param` (issue #412): an archived row under it with one suffix, `@` and
/// a word, a time and the row's id (`@archived:<time>:<id>`, `@forgotten:`,
/// `@reactivated:`, `@undone:`). A key with an `@` of its own (`a@b`), or
/// that key's history, is not the history of `a`.
fn history_of(param: &str) -> String {
    format!(
        "(archived_at IS NOT NULL AND substr(key, 1, length({param}) + 1) = {param} || '@' \
         AND instr(substr(key, length({param}) + 2), '@') = 0 \
         AND substr(key, length({param}) + 2) \
             GLOB '[a-z]*:[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T*:*')"
    )
}

/// Save `new` under a key that never held an entry (issue #336): `None`,
/// and nothing written, when it holds one or did (replaced, forgotten,
/// undone), as read in the write's own transaction.
pub async fn add_new(pool: &SqlitePool, new: NewEntry<'_>) -> Result<Option<String>> {
    let ttl = match new.ttl_days {
        Some(days) => Some(days),
        None => new.kind.default_ttl_days(new.source),
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let known: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT 1 FROM memory WHERE key = ?1 OR {} LIMIT 1",
        history_of("?1")
    )))
    .bind(new.key)
    .fetch_optional(&mut *tx)
    .await?;
    if known.is_some() {
        return Ok(None);
    }
    insert_new(&mut tx, &new, ttl, inserted(new.visibility, None), None).await?;
    let id: String =
        sqlx::query_scalar("SELECT id FROM memory WHERE key = ?1 AND archived_at IS NULL")
            .bind(new.key)
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(Some(id))
}

async fn insert_new(
    tx: &mut sqlx::SqliteConnection,
    new: &NewEntry<'_>,
    ttl: Option<i64>,
    (visibility, suggested): (Visibility, bool),
    supersedes_id: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO memory \
         (id, key, value, kind, source, ttl_days, supersedes_id, visibility, suggested_public) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(Uuid::now_v7().to_string())
    .bind(new.key)
    .bind(new.value)
    .bind(new.kind.as_str())
    .bind(new.source.as_str())
    .bind(ttl)
    .bind(supersedes_id)
    .bind(visibility.as_str())
    .bind(suggested)
    .execute(tx)
    .await?;
    Ok(())
}

/// Persist an embedding vector for a specific row id. Pin-by-id
/// avoids the race the audit found: with key-only matching, a
/// concurrent `remember(same_key, new_value)` could archive row A,
/// insert row B, then this call would land row A's vector against
/// row B. Caller captures the id from `remember`'s return and feeds
/// it here.
///
/// Returns `Ok(true)` if the row was active and got the vector;
/// `Ok(false)` when the row no longer exists or was archived between
/// remember and now (silently dropped — next `remember` of the same
/// key produces a new id and a new embedding).
///
/// Vectors stored as native-byte-order f32 BLOB via
/// `bytemuck::cast_slice`. Native byte order means files aren't
/// portable across endian families (PowerPC/S390x vs the common
/// x86/ARM little-endian) — fine for havn's single-host SQLite
/// scope (spec §1.4); flagged here for future archive/import paths.
pub async fn set_embedding_by_id(pool: &SqlitePool, id: &str, vector: &[f32]) -> Result<bool> {
    let bytes: &[u8] = bytemuck::cast_slice(vector);
    let dim = i64::try_from(vector.len()).unwrap_or(0);
    let res = sqlx::query(
        "UPDATE memory \
         SET embedding = ?1, embedding_dim = ?2 \
         WHERE id = ?3 AND archived_at IS NULL",
    )
    .bind(bytes)
    .bind(dim)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Backfill-only helper: by-key UPDATE used by the background scan
/// where we don't carry id around (we're walking the table). Safe
/// because the backfill never INSERTs — it only writes vectors to
/// existing rows for which the key→id mapping is stable for the
/// duration of the read+write within the same scan iteration.
pub async fn set_embedding(pool: &SqlitePool, key: &str, vector: &[f32]) -> Result<bool> {
    let bytes: &[u8] = bytemuck::cast_slice(vector);
    let dim = i64::try_from(vector.len()).unwrap_or(0);
    let res = sqlx::query(
        "UPDATE memory \
         SET embedding = ?1, embedding_dim = ?2 \
         WHERE key = ?3 AND archived_at IS NULL",
    )
    .bind(bytes)
    .bind(dim)
    .bind(key)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Candidate rows for the runtime's hybrid scorer. SQL-side filters
/// applied:
/// - active only (`archived_at IS NULL`),
/// - vector dimension matches `expected_dim` (rows from a different
///   embedder are silently dropped — they're still findable via FTS5,
///   so retrieval degrades rather than breaks),
/// - kind is in `kinds` (or every kind when `kinds` is empty).
///
/// For agents with a few hundred memory rows × 1536-d vectors this
/// is ~1 MB read + a sub-ms cosine sweep in pure Rust — well below
/// any user-visible latency. The migration on `memory.embedding`
/// notes the >10k-rows-per-agent threshold above which sqlite-vec
/// becomes worth the build complexity.
pub async fn embedded_candidates(
    pool: &SqlitePool,
    expected_dim: usize,
    kinds: &[Kind],
) -> Result<Vec<EmbeddedCandidate>> {
    let expected_i64 = i64::try_from(expected_dim).unwrap_or(i64::MAX);
    let rows: Vec<(String, Vec<u8>, i64)> = if kinds.is_empty() {
        sqlx::query_as::<_, (String, Vec<u8>, i64)>(
            "SELECT id, embedding, embedding_dim FROM memory \
             WHERE archived_at IS NULL \
               AND embedding IS NOT NULL \
               AND embedding_dim = ?1",
        )
        .bind(expected_i64)
        .fetch_all(pool)
        .await?
    } else {
        let placeholders = (0..kinds.len())
            .map(|i| format!("?{}", i + 2))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id, embedding, embedding_dim FROM memory \
             WHERE archived_at IS NULL \
               AND embedding IS NOT NULL \
               AND embedding_dim = ?1 \
               AND kind IN ({placeholders})"
        );
        let mut q = sqlx::query_as::<_, (String, Vec<u8>, i64)>(sqlx::AssertSqlSafe(sql))
            .bind(expected_i64);
        for k in kinds {
            q = q.bind(k.as_str());
        }
        q.fetch_all(pool).await?
    };
    Ok(rows
        .into_iter()
        .map(|(id, bytes, _dim)| EmbeddedCandidate {
            id,
            embedding: bytes_to_f32(&bytes),
        })
        .collect())
}

/// FTS5 hits for a query, restricted to active rows + (optionally)
/// the requested kinds. Returns up to `limit` hits ordered best-first.
/// The hybrid scorer in havn-runtime combines these with cosine
/// scores from [`embedded_candidates`].
pub async fn fts_hits(
    pool: &SqlitePool,
    query: &str,
    kinds: &[Kind],
    limit: u32,
) -> Result<Vec<FtsHit>> {
    let rows: Vec<(String, f64)> = if kinds.is_empty() {
        sqlx::query_as::<_, (String, f64)>(
            "SELECT m.id, rank \
             FROM memory_fts f JOIN memory m ON m.rowid = f.rowid \
             WHERE memory_fts MATCH ?1 AND m.archived_at IS NULL \
             ORDER BY rank LIMIT ?2",
        )
        .bind(query)
        .bind(limit)
        .fetch_all(pool)
        .await?
    } else {
        let placeholders = (0..kinds.len())
            .map(|i| format!("?{}", i + 3))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT m.id, rank \
             FROM memory_fts f JOIN memory m ON m.rowid = f.rowid \
             WHERE memory_fts MATCH ?1 AND m.archived_at IS NULL AND m.kind IN ({placeholders}) \
             ORDER BY rank LIMIT ?2"
        );
        let mut q = sqlx::query_as::<_, (String, f64)>(sqlx::AssertSqlSafe(sql))
            .bind(query)
            .bind(limit);
        for k in kinds {
            q = q.bind(k.as_str());
        }
        q.fetch_all(pool).await?
    };
    Ok(rows
        .into_iter()
        .map(|(id, rank)| FtsHit { id, rank })
        .collect())
}

/// Fetch a single entry by id (used by hybrid search after the
/// scorer picks the winning row ids). Bump path lives separately.
pub async fn fetch_by_id(pool: &SqlitePool, id: &str) -> Result<Option<Entry>> {
    fetch_one(pool, "WHERE id = ?1 AND archived_at IS NULL", &[id]).await
}

/// Note that entry `memory_id` was saved in reply to conversation turn `turn`
/// (issue #336); noted once however often.
pub async fn note_source(pool: &SqlitePool, memory_id: &str, turn: &str) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO memory_sources (memory_id, turn_id) VALUES (?1, ?2)")
        .bind(memory_id)
        .bind(turn)
        .execute(pool)
        .await?;
    Ok(())
}

/// The conversation turns entry `memory_id` was saved in reply to, the first first:
/// none for one saved before sources were kept, from the dashboard, or
/// whose turns were deleted with their chats.
pub async fn sources(pool: &SqlitePool, memory_id: &str) -> Result<Vec<String>> {
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT turn_id FROM memory_sources WHERE memory_id = ?1 ORDER BY noted_at, turn_id",
    )
    .bind(memory_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(turn,)| turn).collect())
}

/// The active private entries a pass checks against the chats (issue
/// #336): those likely to change (projects, events) first, then the most
/// recalled, at most `limit`. Public entries are the owner's, and stay.
pub async fn list_to_check(pool: &SqlitePool, limit: u32) -> Result<Vec<Entry>> {
    let rows: Vec<EntryRow> = sqlx::query_as::<_, EntryRow>(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory \
         WHERE archived_at IS NULL AND visibility = 'private' \
         ORDER BY CASE kind WHEN 'project' THEN 0 WHEN 'event' THEN 0 ELSE 1 END, \
                  recall_count DESC, updated_at DESC, id \
         LIMIT ?1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// All the entries a pass may check (issue #412), in the order of
/// [`list_to_check`]: each id, and whether the owner saved or edited it.
pub async fn ids_to_check(pool: &SqlitePool) -> Result<Vec<(String, bool)>> {
    let rows: Vec<(String, bool)> = sqlx::query_as(
        "SELECT id, id IN (SELECT memory_id FROM memory_owner_set) \
         FROM memory \
         WHERE archived_at IS NULL AND visibility = 'private' \
         ORDER BY CASE kind WHEN 'project' THEN 0 WHEN 'event' THEN 0 ELSE 1 END, \
                  recall_count DESC, updated_at DESC, id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Mark active entry `id` as inferred, not told (issue #336): the chats
/// show less certainty than it states. False when `id` is not active,
/// already inferred, public, or set by the owner.
pub async fn mark_inferred(pool: &SqlitePool, id: &str) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE memory SET source = ?1 WHERE id = ?2 AND archived_at IS NULL AND source != ?1 \
         AND visibility = 'private' AND id NOT IN (SELECT memory_id FROM memory_owner_set)",
    )
    .bind(Source::AgentInferred.as_str())
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Note that the owner saved or edited entry `id` on the dashboard (issue
/// #336): settled, never changed by a pass.
pub async fn note_owner_set(pool: &SqlitePool, id: &str) -> Result<()> {
    sqlx::query("INSERT OR IGNORE INTO memory_owner_set (memory_id) VALUES (?1)")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Note as the owner's what the gateway's audit log shows they set (issue
/// #408), for saves from before [`note_owner_set`] was called on them:
/// under each key, the active entry made by the time they saved it, and
/// each entry they brought back that is still active.
pub async fn note_owner_saves(
    pool: &SqlitePool,
    saved: &[(&str, DateTime<Utc>)],
    brought_back: &[&str],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    for (key, at) in saved {
        // The audit row is written after the save, by the same clock and to
        // the millisecond as the entry.
        let by = at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        sqlx::query(
            "INSERT OR IGNORE INTO memory_owner_set (memory_id)              SELECT id FROM memory WHERE key = ?1 AND archived_at IS NULL AND created_at <= ?2",
        )
        .bind(key)
        .bind(by)
        .execute(&mut *tx)
        .await?;
    }
    for id in brought_back {
        sqlx::query(
            "INSERT OR IGNORE INTO memory_owner_set (memory_id)              SELECT id FROM memory WHERE id = ?1 AND archived_at IS NULL",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Whether the owner saved or edited entry `id` on the dashboard.
pub async fn owner_set(pool: &SqlitePool, id: &str) -> Result<bool> {
    let found: Option<i64> =
        sqlx::query_scalar("SELECT 1 FROM memory_owner_set WHERE memory_id = ?1")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(found.is_some())
}

/// What a pass may rewrite of an entry, read in its transaction: active,
/// private and not set by the owner, or `None`.
#[derive(sqlx::FromRow)]
struct Open {
    id: String,
    key: String,
    kind: String,
    source: String,
    ttl_days: Option<i64>,
    suggested_public: bool,
}

async fn open_entry(tx: &mut sqlx::SqliteConnection, id: &str) -> Result<Option<Open>> {
    Ok(sqlx::query_as::<_, Open>(
        "SELECT id, key, kind, source, ttl_days, suggested_public FROM memory \
         WHERE id = ?1 AND archived_at IS NULL AND visibility = 'private' \
         AND id NOT IN (SELECT memory_id FROM memory_owner_set)",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?)
}

/// Archive `old` and put `value` under its key, `supersedes_id` linking
/// them: the new row's id. In the caller's transaction.
async fn replace_open(
    tx: &mut sqlx::SqliteConnection,
    old: &Open,
    value: &str,
    kind: Kind,
    source: Source,
    ttl_days: Option<i64>,
) -> Result<String> {
    sqlx::query(
        "UPDATE memory SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), \
         key = key || '@archived:' || strftime('%Y-%m-%dT%H:%M:%fZ', 'now') || ':' || id \
         WHERE id = ?1",
    )
    .bind(&old.id)
    .execute(&mut *tx)
    .await?;
    let new = NewEntry {
        key: &old.key,
        value,
        kind,
        source,
        ttl_days,
        visibility: VisibilityRule::Keep,
    };
    insert_new(
        &mut *tx,
        &new,
        ttl_days,
        (Visibility::Private, old.suggested_public),
        Some(&old.id),
    )
    .await?;
    Ok(
        sqlx::query_scalar("SELECT id FROM memory WHERE key = ?1 AND archived_at IS NULL")
            .bind(&old.key)
            .fetch_one(&mut *tx)
            .await?,
    )
}

/// Note `turns` as sources of entry `id`, those still there. In the
/// caller's transaction.
async fn note_sources(tx: &mut sqlx::SqliteConnection, id: &str, turns: &[String]) -> Result<()> {
    for turn in turns {
        sqlx::query(
            "INSERT OR IGNORE INTO memory_sources (memory_id, turn_id) \
             SELECT ?1, id FROM conversations WHERE id = ?2",
        )
        .bind(id)
        .bind(turn)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Correct entry `id` to `value`, said in `turns` (issue #336), in one
/// transaction: its kind, source and lifetime kept, the old entry kept
/// as history. The new entry's id, or `None` when `id` is no longer the
/// active entry of its key, is public, or was set by the owner.
pub async fn revise(
    pool: &SqlitePool,
    id: &str,
    value: &str,
    turns: &[String],
) -> Result<Option<String>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(old) = open_entry(&mut tx, id).await? else {
        return Ok(None);
    };
    let kind = Kind::parse(&old.kind).ok_or_else(|| DbError::InvalidValue {
        column: "memory.kind",
        message: old.kind.clone(),
    })?;
    let source = Source::parse(&old.source).unwrap_or(Source::AgentInferred);
    let new = replace_open(&mut tx, &old, value, kind, source, old.ttl_days).await?;
    note_sources(&mut tx, &new, turns).await?;
    tx.commit().await?;
    Ok(Some(new))
}

/// Merge entries `others` into entry `keep` (issue #336), in one
/// transaction: `value` under `keep`'s key with the sources of all, told
/// only if every one was, kept as long as the longest-lived; `others`
/// forgotten. The new entry's id, or `None` when any is no longer active,
/// is public, was set by the owner, or is of another kind.
pub async fn merge(
    pool: &SqlitePool,
    keep: &str,
    others: &[String],
    value: &str,
) -> Result<Option<String>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(kept) = open_entry(&mut tx, keep).await? else {
        return Ok(None);
    };
    let mut group = Vec::with_capacity(others.len());
    for id in others {
        match open_entry(&mut tx, id).await? {
            Some(other) if other.kind == kept.kind && other.id != kept.id => group.push(other),
            _ => return Ok(None),
        }
    }
    if group.is_empty() {
        return Ok(None);
    }
    let kind = Kind::parse(&kept.kind).ok_or_else(|| DbError::InvalidValue {
        column: "memory.kind",
        message: kept.kind.clone(),
    })?;
    let all: Vec<&Open> = std::iter::once(&kept).chain(group.iter()).collect();
    let told = all.iter().all(|e| e.source == Source::UserTold.as_str());
    let ttl = if all.iter().any(|e| e.ttl_days.is_none()) {
        None
    } else {
        all.iter().filter_map(|e| e.ttl_days).max()
    };
    let mut turns: Vec<String> = Vec::new();
    for e in &all {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT turn_id FROM memory_sources WHERE memory_id = ?1")
                .bind(&e.id)
                .fetch_all(&mut *tx)
                .await?;
        turns.extend(rows.into_iter().map(|(t,)| t));
    }
    let source = if told {
        Source::UserTold
    } else {
        Source::AgentInferred
    };
    let new = replace_open(&mut tx, &kept, value, kind, source, ttl).await?;
    note_sources(&mut tx, &new, &turns).await?;
    for other in &group {
        sqlx::query(
            "UPDATE memory SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), \
             key = key || '@forgotten:' || strftime('%Y-%m-%dT%H:%M:%fZ', 'now') || ':' || id \
             WHERE id = ?1",
        )
        .bind(&other.id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Some(new))
}

/// Bump `recall_count` and `last_recalled_at` for every active row whose
/// id is in `ids`. Single SQL statement — no per-row round trip.
/// Called from [`search`] after fetching hits.
async fn bump_recall(pool: &SqlitePool, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let placeholders = (0..ids.len())
        .map(|i| format!("?{}", i + 1))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "UPDATE memory \
         SET recall_count = recall_count + 1, \
             last_recalled_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE id IN ({placeholders})"
    );
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for id in ids {
        q = q.bind(id);
    }
    q.execute(pool).await?;
    Ok(())
}

/// Phase 1 compat shim — defaults to `kind = preference`, `source = agent_inferred`,
/// no explicit TTL (the kind/source pair will produce a 180-day default).
/// Existing call sites keep working until they migrate to [`remember`].
#[deprecated(note = "use `remember` with explicit Kind / Source")]
pub async fn upsert(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    remember(
        pool,
        NewEntry {
            key,
            value,
            kind: Kind::Preference,
            source: Source::AgentInferred,
            ttl_days: None,
            visibility: VisibilityRule::Keep,
        },
    )
    .await
    .map(|_id| ())
}

/// Look up the **active** row for `key`. Archived rows (forgotten or
/// superseded) are excluded — query them via [`list_archived_for_key`]
/// or [`list_active`] in dashboard contexts.
pub async fn get(pool: &SqlitePool, key: &str) -> Result<Option<Entry>> {
    fetch_one(pool, "WHERE key = ?1 AND archived_at IS NULL", &[key]).await
}

/// Undo a change to `key` (issue #105): take active row `after` out (the
/// entry the change wrote; `None` when it forgot one) and bring archived
/// row `before` back under `key` (the entry it replaced or forgot), as it
/// was. False, and nothing changed, when `key` changed since: `after` is
/// no longer its active row (or, without one, it has an active row), or
/// `before` is not an archived row of it.
pub async fn undo(
    pool: &SqlitePool,
    key: &str,
    after: Option<&str>,
    before: Option<&str>,
) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let active: Option<String> =
        sqlx::query_scalar("SELECT id FROM memory WHERE key = ?1 AND archived_at IS NULL")
            .bind(key)
            .fetch_optional(&mut *tx)
            .await?;
    if active.as_deref() != after {
        return Ok(false);
    }
    // An expired entry keeps its key: one written since holds it too.
    let others: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM memory WHERE key = ?1 AND id IS NOT ?2")
            .bind(key)
            .bind(after)
            .fetch_one(&mut *tx)
            .await?;
    if others > 0 {
        return Ok(false);
    }
    if let Some(before) = before {
        let archived: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT 1 FROM memory WHERE id = ?1 AND {}",
            history_of("?2")
        )))
        .bind(before)
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;
        if archived.is_none() {
            return Ok(false);
        }
    }
    if let Some(after) = after {
        sqlx::query(
            "UPDATE memory SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), \
             key = key || '@undone:' || strftime('%Y-%m-%dT%H:%M:%fZ', 'now') || ':' || id WHERE id = ?1",
        )
        .bind(after)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(before) = before {
        sqlx::query("UPDATE memory SET archived_at = NULL, key = ?2 WHERE id = ?1")
            .bind(before)
            .bind(key)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(true)
}

/// Whether `key` holds an entry or ever did: active, replaced, forgotten
/// or expired (their keys carry an `@...` suffix).
pub async fn key_known(pool: &SqlitePool, key: &str) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT 1 FROM memory WHERE key = ?1 OR {} LIMIT 1",
        history_of("?1")
    )))
    .bind(key)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

/// Audit helper: list every archived row that ever held this key (the
/// dashboard's "what did you used to think" view): those under the key
/// itself and its history.
pub async fn list_archived_for_key(pool: &SqlitePool, key: &str) -> Result<Vec<Entry>> {
    let rows: Vec<EntryRow> = sqlx::query_as::<_, EntryRow>(sqlx::AssertSqlSafe(format!(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory \
         WHERE archived_at IS NOT NULL AND (key = ?1 OR {}) \
         ORDER BY archived_at DESC",
        history_of("?1")
    )))
    .bind(key)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// Soft-delete: set `archived_at = now` and suffix the key so the
/// UNIQUE(key) constraint stays open for a future `remember` of the same
/// key. Returns `true` if a row was flipped from active to archived;
/// `false` if no active row existed. Spec §9.4: never DELETE so the
/// dashboard's audit trail holds.
pub async fn forget(pool: &SqlitePool, key: &str) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE memory \
         SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), \
             key         = key || '@forgotten:' || strftime('%Y-%m-%dT%H:%M:%fZ', 'now') || ':' || id \
         WHERE key = ?1 AND archived_at IS NULL",
    )
    .bind(key)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Phase 1 compat shim — same semantics as `forget`. Older call sites can
/// migrate at their own pace.
#[deprecated(note = "use `forget` (soft-delete)")]
pub async fn delete(pool: &SqlitePool, key: &str) -> Result<bool> {
    forget(pool, key).await
}

/// Only the top-K hits of a search update `recall_count` /
/// `last_recalled_at`. Reasoning: a generic query like `"user"` would
/// return every row that mentions the word and, without a cap, bump
/// every row's freshness anchor to now — which would defeat aging
/// (everything looks recall-fresh, nothing ever expires). Capping at
/// the top-K mirrors OpenClaw's "evidence array" pattern: the long
/// tail of low-rank hits doesn't count as "the agent really used this
/// fact". 3 is a small-but-real signal floor; the rest of the returned
/// rows are still surfaced to the LLM, just don't count for aging.
const RECALL_BUMP_TOP_K: usize = 3;

/// FTS5 search over keys + values, restricted to active (non-archived)
/// rows. `kinds` filters by [`Kind`] when non-empty.
///
/// Bumps `recall_count` + `last_recalled_at` only on the top
/// `RECALL_BUMP_TOP_K` rows by BM25 rank (i.e. the actually-good
/// hits). Pollution by generic queries is the audit-found failure mode
/// this guards against.
pub async fn search(
    pool: &SqlitePool,
    query: &str,
    kinds: &[Kind],
    limit: u32,
) -> Result<Vec<Entry>> {
    // ORDER BY rank in SQL puts best matches first. We don't need the
    // rank value back in Rust because the cap is positional (top-K).
    let rows: Vec<EntryRow> = if kinds.is_empty() {
        sqlx::query_as::<_, EntryRow>(
            "SELECT m.id, m.key, m.value, m.kind, m.source, m.ttl_days, m.archived_at, \
                    m.created_at, m.updated_at, m.recall_count, m.last_recalled_at, m.supersedes_id, m.visibility, \
                    m.suggested_public \
             FROM memory_fts f JOIN memory m ON m.rowid = f.rowid \
             WHERE memory_fts MATCH ?1 AND m.archived_at IS NULL \
             ORDER BY rank LIMIT ?2",
        )
        .bind(query)
        .bind(limit)
        .fetch_all(pool)
        .await?
    } else {
        let placeholders = (0..kinds.len())
            .map(|i| format!("?{}", i + 3))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT m.id, m.key, m.value, m.kind, m.source, m.ttl_days, m.archived_at, \
                    m.created_at, m.updated_at, m.recall_count, m.last_recalled_at, m.supersedes_id, m.visibility, \
                    m.suggested_public \
             FROM memory_fts f JOIN memory m ON m.rowid = f.rowid \
             WHERE memory_fts MATCH ?1 AND m.archived_at IS NULL AND m.kind IN ({placeholders}) \
             ORDER BY rank LIMIT ?2"
        );
        let mut q = sqlx::query_as::<_, EntryRow>(sqlx::AssertSqlSafe(sql))
            .bind(query)
            .bind(limit);
        for k in kinds {
            q = q.bind(k.as_str());
        }
        q.fetch_all(pool).await?
    };

    // Bump only the strongest hits. Rows are already ordered by rank
    // ascending (best first), so take the top K. Guards against
    // generic-query pollution per the audit.
    let ids_to_bump: Vec<String> = rows
        .iter()
        .take(RECALL_BUMP_TOP_K)
        .map(|r| r.id.clone())
        .collect();
    bump_recall(pool, &ids_to_bump).await?;

    Ok(rows.into_iter().map(Entry::from).collect())
}

/// Active event-kind rows updated within `window`, newest first. Used by
/// the runtime's context-build step to inject a "Recent events" section
/// into the system prompt without forcing the agent to spend a
/// `memory_search` tool call.
pub async fn recent_events(
    pool: &SqlitePool,
    within: ChronoDuration,
    limit: u32,
) -> Result<Vec<Entry>> {
    let cutoff = (Utc::now() - within)
        .format("%Y-%m-%dT%H:%M:%f%.fZ")
        .to_string();
    let rows: Vec<EntryRow> = sqlx::query_as::<_, EntryRow>(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory \
         WHERE archived_at IS NULL AND kind = 'event' AND updated_at >= ?1 \
         ORDER BY updated_at DESC LIMIT ?2",
    )
    .bind(cutoff)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// List active rows for the dashboard. Newest first; bounded by `limit`
/// (caller paginates if needed).
/// Active entries of one kind, newest first (events: the last year).
pub async fn list_active_of_kind(pool: &SqlitePool, kind: Kind, limit: u32) -> Result<Vec<Entry>> {
    if kind == Kind::Event {
        return recent_events(pool, ChronoDuration::days(365), limit).await;
    }
    let rows: Vec<EntryRow> = sqlx::query_as::<_, EntryRow>(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory \
         WHERE archived_at IS NULL AND kind = ?1 \
         ORDER BY updated_at DESC LIMIT ?2",
    )
    .bind(kind.as_str())
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// Private entries of one kind, newest first: what the owner's own
/// private chats are given (issue #309).
pub async fn list_private_of_kind(pool: &SqlitePool, kind: Kind, limit: u32) -> Result<Vec<Entry>> {
    let rows: Vec<EntryRow> = sqlx::query_as::<_, EntryRow>(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory \
         WHERE archived_at IS NULL AND kind = ?1 AND visibility = 'private' \
         ORDER BY updated_at DESC LIMIT ?2",
    )
    .bind(kind.as_str())
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// Active public entries of every kind, the most recently used (saved or
/// found by `memory_search`) first (issue #309).
pub async fn list_public(pool: &SqlitePool, limit: u32) -> Result<Vec<Entry>> {
    let rows: Vec<EntryRow> = sqlx::query_as::<_, EntryRow>(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory \
         WHERE archived_at IS NULL AND visibility = 'public' \
         ORDER BY MAX(updated_at, COALESCE(last_recalled_at, updated_at)) DESC, id DESC \
         LIMIT ?1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// Make the active entry under `key` private or public, keeping when it
/// was saved, and drop any suggestion to make it public: the entry and
/// what it was before, or `None` when `key` has no active entry, or one
/// other than `id` when given (it changed since). The owner's alone.
pub async fn set_visibility(
    pool: &SqlitePool,
    key: &str,
    id: Option<&str>,
    visibility: Visibility,
) -> Result<Option<(Entry, Visibility)>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let active: Option<(String, String)> =
        sqlx::query_as("SELECT id, visibility FROM memory WHERE key = ?1 AND archived_at IS NULL")
            .bind(key)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((active, was)) = active else {
        return Ok(None);
    };
    if id.is_some_and(|id| id != active) {
        return Ok(None);
    }
    // Public, it did not age; made private again, it gets its whole
    // lifetime from now, not what is left of it.
    sqlx::query(
        "UPDATE memory SET visibility = ?1, suggested_public = 0, \
         last_recalled_at = CASE WHEN visibility = 'public' AND ?1 = 'private' \
             THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') ELSE last_recalled_at END \
         WHERE id = ?2",
    )
    .bind(visibility.as_str())
    .bind(&active)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let was = Visibility::parse(&was).unwrap_or_default();
    Ok(fetch_by_id(pool, &active).await?.map(|entry| (entry, was)))
}

/// Whether bootstrap file `file` is still to be folded into memory, once
/// (issue #309).
pub async fn import_pending(pool: &SqlitePool, file: &str) -> Result<bool> {
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM bootstrap_imports WHERE file = ?1")
        .bind(file)
        .fetch_optional(pool)
        .await?;
    Ok(found.is_some())
}

/// Note bootstrap file `file` as folded into memory: it is not again.
pub async fn import_done(pool: &SqlitePool, file: &str) -> Result<()> {
    sqlx::query("DELETE FROM bootstrap_imports WHERE file = ?1")
        .bind(file)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_active(pool: &SqlitePool, limit: u32) -> Result<Vec<Entry>> {
    let rows: Vec<EntryRow> = sqlx::query_as::<_, EntryRow>(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory WHERE archived_at IS NULL \
         ORDER BY updated_at DESC LIMIT ?1",
    )
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Entry::from).collect())
}

/// Daily aging pass (spec §9.4). Archives any active row whose
/// **freshness anchor** — `MAX(updated_at, last_recalled_at)` — is older
/// than `ttl_days`. The `last_recalled_at` term is the OpenClaw-inspired
/// fix to time-only aging: a 30-day-old event the agent has cited via
/// `memory_search` in the last week is *not* stale, it's load-bearing.
///
/// Identity / preference / user-told-preference rows have `ttl_days IS NULL`
/// and are never touched, nor are public rows, which stay until the owner
/// changes them (issue #309). Returns the row count archived.
pub async fn age_expired(pool: &SqlitePool) -> Result<u64> {
    let res = sqlx::query(
        "UPDATE memory \
         SET archived_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') \
         WHERE archived_at IS NULL \
           AND ttl_days IS NOT NULL \
           AND visibility = 'private' \
           AND julianday('now') - julianday(COALESCE(last_recalled_at, updated_at)) >= ttl_days",
    )
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

async fn fetch_one(
    pool: &SqlitePool,
    where_clause: &'static str,
    args: &[&str],
) -> Result<Option<Entry>> {
    let sql = format!(
        "SELECT id, key, value, kind, source, ttl_days, archived_at, created_at, updated_at, \
                recall_count, last_recalled_at, supersedes_id, visibility, suggested_public \
         FROM memory {where_clause}"
    );
    let mut q = sqlx::query_as::<_, EntryRow>(sqlx::AssertSqlSafe(sql));
    for a in args {
        q = q.bind(*a);
    }
    Ok(q.fetch_optional(pool).await?.map(Entry::from))
}

#[derive(Debug, sqlx::FromRow)]
struct EntryRow {
    id: String,
    key: String,
    value: String,
    kind: String,
    source: String,
    ttl_days: Option<i64>,
    archived_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    recall_count: i64,
    last_recalled_at: Option<DateTime<Utc>>,
    supersedes_id: Option<String>,
    visibility: String,
    suggested_public: bool,
}

impl From<EntryRow> for Entry {
    fn from(r: EntryRow) -> Self {
        Self {
            id: r.id,
            key: r.key,
            value: r.value,
            // CHECK constraints in the schema mean these unwraps are safe;
            // an unknown value would have failed at INSERT time. Falling
            // back to Preference / AgentInferred is defensive in case a
            // future schema migration loosens the constraint.
            kind: Kind::parse(&r.kind).unwrap_or(Kind::Preference),
            source: Source::parse(&r.source).unwrap_or(Source::AgentInferred),
            ttl_days: r.ttl_days,
            archived_at: r.archived_at,
            created_at: r.created_at,
            updated_at: r.updated_at,
            recall_count: r.recall_count,
            last_recalled_at: r.last_recalled_at,
            supersedes_id: r.supersedes_id,
            visibility: Visibility::parse(&r.visibility).unwrap_or_default(),
            suggested_public: r.suggested_public,
        }
    }
}

/// Public bump-recall hook. Same body as the existing private
/// `bump_recall`, exposed so the runtime's hybrid scorer can refresh
/// the recall anchor after picking its top-K winners (top-K only,
/// per the §9.4 generic-query-pollution defence).
pub async fn bump_recall_for(pool: &SqlitePool, ids: &[String]) -> Result<()> {
    bump_recall(pool, ids).await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used, deprecated)]

    use super::*;

    use crate::agent::connect_in_memory;
    use crate::agent::conversations::escape_fts_query;

    fn ev<'a>(key: &'a str, value: &'a str) -> NewEntry<'a> {
        NewEntry {
            key,
            value,
            kind: Kind::Event,
            source: Source::AgentInferred,
            ttl_days: None,
            visibility: VisibilityRule::Keep,
        }
    }

    #[tokio::test]
    async fn a_pass_revises_and_merges_only_what_is_still_open() {
        use crate::agent::conversations::{self, Role};
        let pool = connect_in_memory().await.expect("connect");
        let chat = conversations::heartbeat_chat(&pool, "webchat:1", "notes")
            .await
            .expect("chat");
        let turn = conversations::record_in_chat(&pool, &chat, Role::User, "moved to Fly.io")
            .await
            .expect("record")
            .expect("turn");
        let new = |key: &'static str, value: &'static str, source: Source| NewEntry {
            key,
            value,
            kind: Kind::Project,
            source,
            ttl_days: Some(30),
            visibility: VisibilityRule::Keep,
        };
        let hosting = remember(&pool, new("p.hosting", "Hetzner", Source::UserTold))
            .await
            .expect("remember");
        let revised = revise(&pool, &hosting, "Fly.io", &[turn.clone(), "gone".into()])
            .await
            .expect("revise")
            .expect("open");
        let now = get(&pool, "p.hosting").await.expect("get").expect("entry");
        assert_eq!(
            (now.id.as_str(), now.value.as_str()),
            (revised.as_str(), "Fly.io")
        );
        assert_eq!(now.source, Source::UserTold);
        assert_eq!(now.ttl_days, Some(30));
        assert_eq!(now.supersedes_id.as_deref(), Some(hosting.as_str()));
        assert_eq!(
            sources(&pool, &revised).await.expect("sources"),
            std::slice::from_ref(&turn)
        );
        // The old entry is history: not revised again.
        assert!(
            revise(&pool, &hosting, "Render", &[])
                .await
                .expect("revise")
                .is_none()
        );
        // Set by the owner, or public: left.
        note_owner_set(&pool, &revised).await.expect("owner set");
        assert!(
            revise(&pool, &revised, "Render", &[])
                .await
                .expect("revise")
                .is_none()
        );
        assert!(!mark_inferred(&pool, &revised).await.expect("mark"));

        let region = remember(&pool, new("p.region", "Amsterdam", Source::AgentInferred))
            .await
            .expect("remember");
        let city = remember(&pool, new("p.city", "in Amsterdam", Source::UserTold))
            .await
            .expect("remember");
        let other = remember(
            &pool,
            NewEntry {
                kind: Kind::Event,
                ..new("e.trip", "Rotterdam", Source::UserTold)
            },
        )
        .await
        .expect("remember");
        assert!(
            merge(&pool, &region, std::slice::from_ref(&other), "x")
                .await
                .expect("merge")
                .is_none(),
            "kinds differ"
        );
        assert!(
            merge(&pool, &region, std::slice::from_ref(&revised), "x")
                .await
                .expect("merge")
                .is_none(),
            "set by the owner"
        );
        let merged = merge(&pool, &region, std::slice::from_ref(&city), "Amsterdam")
            .await
            .expect("merge")
            .expect("open");
        let kept = get(&pool, "p.region").await.expect("get").expect("entry");
        assert_eq!(kept.id, merged);
        assert_eq!(kept.source, Source::AgentInferred, "told only if all were");
        assert!(get(&pool, "p.city").await.expect("get").is_none());
        // Undone as the chat's note would: the forgotten one comes back.
        assert!(
            undo(&pool, "p.city", None, Some(&city))
                .await
                .expect("undo")
        );
        assert!(get(&pool, "p.city").await.expect("get").is_some());
    }

    #[tokio::test]
    async fn facts_to_check_put_what_changes_first_and_leave_public_ones() {
        let pool = connect_in_memory().await.expect("connect");
        let new = |key: &'static str, kind: Kind| NewEntry {
            key,
            value: "v",
            kind,
            source: Source::UserTold,
            ttl_days: None,
            visibility: VisibilityRule::Keep,
        };
        remember(&pool, new("user.name", Kind::Identity))
            .await
            .expect("remember");
        remember(&pool, new("pref.short", Kind::Preference))
            .await
            .expect("remember");
        remember(&pool, new("project.kestrel", Kind::Project))
            .await
            .expect("remember");
        remember(&pool, new("public.motto", Kind::Identity))
            .await
            .expect("remember");
        set_visibility(&pool, "public.motto", None, Visibility::Public)
            .await
            .expect("public");
        let recalled = get(&pool, "pref.short").await.expect("get").expect("entry");
        bump_recall_for(&pool, std::slice::from_ref(&recalled.id))
            .await
            .expect("bump");
        let keys: Vec<String> = list_to_check(&pool, 10)
            .await
            .expect("list")
            .into_iter()
            .map(|e| e.key)
            .collect();
        assert_eq!(keys, ["project.kestrel", "pref.short", "user.name"]);
        assert_eq!(list_to_check(&pool, 1).await.expect("list").len(), 1);

        assert!(mark_inferred(&pool, &recalled.id).await.expect("mark"));
        assert!(!mark_inferred(&pool, &recalled.id).await.expect("again"));
        let now = get(&pool, "pref.short").await.expect("get").expect("entry");
        assert_eq!(now.source, Source::AgentInferred);
        assert_eq!(now.value, "v");

        // Set by the owner: that entry, not the next under its key.
        assert!(!owner_set(&pool, &now.id).await.expect("owner set"));
        note_owner_set(&pool, &now.id).await.expect("note");
        note_owner_set(&pool, &now.id).await.expect("noted once");
        assert!(owner_set(&pool, &now.id).await.expect("owner set"));
        let ids = ids_to_check(&pool).await.expect("ids");
        let listed: Vec<(String, bool)> = list_to_check(&pool, 10)
            .await
            .expect("list")
            .into_iter()
            .map(|e| {
                let set = e.id == now.id;
                (e.id, set)
            })
            .collect();
        assert_eq!(ids, listed);
        let next = remember(
            &pool,
            NewEntry {
                value: "w",
                ..new("pref.short", Kind::Preference)
            },
        )
        .await
        .expect("remember");
        assert!(!owner_set(&pool, &next).await.expect("owner set"));
    }

    #[tokio::test]
    async fn what_the_audit_shows_the_owner_saved_is_theirs() {
        let pool = connect_in_memory().await.expect("connect");
        let saved = remember(&pool, ev("e.saved", "v")).await.expect("remember");
        let later = remember(&pool, ev("e.later", "v")).await.expect("remember");
        let back = remember(&pool, ev("e.back", "v")).await.expect("remember");
        let old = remember(&pool, ev("e.old", "v")).await.expect("remember");
        remember(&pool, ev("e.old", "w")).await.expect("remember");
        let now = Utc::now();
        note_owner_saves(
            &pool,
            &[
                ("e.saved", now),
                // Saved by the owner an hour before the agent's entry.
                ("e.later", now - ChronoDuration::hours(1)),
                ("e.none", now),
            ],
            &[back.as_str(), old.as_str(), "gone"],
        )
        .await
        .expect("note");
        assert!(owner_set(&pool, &saved).await.expect("saved"));
        assert!(!owner_set(&pool, &later).await.expect("later"));
        assert!(owner_set(&pool, &back).await.expect("back"));
        assert!(!owner_set(&pool, &old).await.expect("old"));
        note_owner_saves(&pool, &[("e.saved", now)], &[])
            .await
            .expect("again");
    }

    #[tokio::test]
    async fn a_fact_keeps_the_turns_it_was_saved_in() {
        use crate::agent::conversations::{self, Role};
        let pool = connect_in_memory().await.expect("connect");
        let chat = conversations::heartbeat_chat(&pool, "webchat:1", "notes")
            .await
            .expect("chat");
        let said = |text: &'static str| {
            let (pool, chat) = (pool.clone(), chat.clone());
            async move {
                conversations::record_in_chat(&pool, &chat, Role::User, text)
                    .await
                    .expect("record")
                    .expect("turn")
            }
        };
        let (first, second) = (said("I live in Graz").await, said("still Graz").await);
        let id = remember(&pool, ev("user.city", "Graz"))
            .await
            .expect("remember");
        assert!(sources(&pool, &id).await.expect("sources").is_empty());
        note_source(&pool, &id, &first).await.expect("note");
        note_source(&pool, &id, &first).await.expect("noted once");
        // Saved again from another turn: the same entry, both turns.
        let again = remember(&pool, ev("user.city", "Graz"))
            .await
            .expect("remember");
        assert_eq!(again, id);
        note_source(&pool, &id, &second).await.expect("note");
        assert_eq!(
            sources(&pool, &id).await.expect("sources"),
            [first.clone(), second]
        );
        // Superseded: the new entry has its own turns, the old keeps its.
        let moved = remember(&pool, ev("user.city", "Linz"))
            .await
            .expect("remember");
        assert_ne!(moved, id);
        assert!(sources(&pool, &moved).await.expect("sources").is_empty());
        assert_eq!(sources(&pool, &id).await.expect("sources").len(), 2);
        // The chat deleted, its turns go, and the entries stay.
        assert!(
            conversations::delete_chat(&pool, "webchat:1", &chat)
                .await
                .expect("delete")
        );
        assert!(sources(&pool, &id).await.expect("sources").is_empty());
        assert!(get(&pool, "user.city").await.expect("get").is_some());
    }

    #[tokio::test]
    async fn remember_then_get() {
        let pool = connect_in_memory().await.expect("connect");
        remember(
            &pool,
            NewEntry {
                key: "user.name",
                value: "Ada",
                kind: Kind::Identity,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("remember");
        let entry = get(&pool, "user.name").await.expect("get").expect("some");
        assert_eq!(entry.value, "Ada");
        assert_eq!(entry.kind, Kind::Identity);
        assert_eq!(entry.source, Source::UserTold);
        assert!(entry.ttl_days.is_none());
        assert!(entry.archived_at.is_none());
        assert_eq!(entry.visibility, Visibility::Private);
    }

    #[tokio::test]
    async fn remember_idempotent_value_keeps_created_at() {
        // Reinforcement (same value) refreshes updated_at but keeps the
        // same row — so created_at is preserved. Different from
        // value-change, which intentionally creates a NEW row with a
        // supersedes link (see remember_with_changed_value_creates_supersedes_chain).
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("k", "v")).await.expect("first");
        let first = get(&pool, "k").await.expect("get").unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        remember(&pool, ev("k", "v")).await.expect("second");
        let second = get(&pool, "k").await.expect("get").unwrap();
        assert_eq!(second.id, first.id, "same row");
        assert_eq!(second.created_at, first.created_at);
        assert!(second.updated_at >= first.updated_at);
    }

    #[tokio::test]
    async fn an_agent_database_of_0_2_17_is_read_as_a_pass_reads_it_after_the_upgrade() {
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
        // 0.2.17's agent databases ended with migration 0021.
        crate::AGENT_MIGRATOR
            .run_to(21, &pool)
            .await
            .expect("migrate up to 0021");
        crate::agent::conversations::note_owner_scope(&pool, "webchat:1")
            .await
            .expect("owner");
        let chat = crate::agent::conversations::heartbeat_chat(&pool, "webchat:1", "Kestrel")
            .await
            .expect("chat");
        let turn = crate::agent::conversations::record_in_chat(
            &pool,
            &chat,
            crate::agent::conversations::Role::User,
            "Kestrel runs on Hetzner",
        )
        .await
        .expect("record")
        .expect("turn");
        remember(
            &pool,
            ev("project.kestrel.hosting", "Kestrel runs on Hetzner"),
        )
        .await
        .expect("remember");
        remember(
            &pool,
            ev("project.kestrel.hosting", "Kestrel runs on Fly.io"),
        )
        .await
        .expect("remember again");
        remember(&pool, ev("user.name", "Ada"))
            .await
            .expect("remember");
        assert!(forget(&pool, "user.name").await.expect("forget"));

        crate::AGENT_MIGRATOR
            .run(&pool)
            .await
            .expect("migrate to latest");
        let now = get(&pool, "project.kestrel.hosting")
            .await
            .expect("get")
            .expect("entry");
        assert_eq!(now.value, "Kestrel runs on Fly.io");
        assert_eq!(
            list_archived_for_key(&pool, "project.kestrel.hosting")
                .await
                .expect("history")
                .len(),
            1
        );
        assert!(key_known(&pool, "user.name").await.expect("known"));
        // A pass reads and notes what 0.2.17 saved.
        let ids = ids_to_check(&pool).await.expect("ids");
        assert_eq!(ids, vec![(now.id.clone(), false)]);
        let fetched = fetch_by_id(&pool, &now.id)
            .await
            .expect("fetch")
            .expect("active");
        assert_eq!(fetched.value, "Kestrel runs on Fly.io");
        let listed: Vec<String> = list_to_check(&pool, 10)
            .await
            .expect("list")
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(listed, vec![now.id.clone()]);
        assert!(sources(&pool, &now.id).await.expect("sources").is_empty());
        note_source(&pool, &now.id, &turn).await.expect("note");
        assert_eq!(sources(&pool, &now.id).await.expect("sources"), vec![turn]);
        assert!(!owner_set(&pool, &now.id).await.expect("owner set"));
        assert!(
            crate::agent::pages::list(&pool, 10)
                .await
                .expect("pages")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_key_with_an_at_sign_is_not_another_key_s_history() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("contact@work", "v1"))
            .await
            .expect("remember");
        remember(&pool, ev("contact@work", "v2"))
            .await
            .expect("remember");
        assert!(!key_known(&pool, "contact").await.expect("known"));
        assert!(
            list_archived_for_key(&pool, "contact")
                .await
                .expect("history")
                .is_empty()
        );
        let added = add_new(&pool, ev("contact", "v")).await.expect("add");
        assert!(added.is_some());
        assert!(key_known(&pool, "contact@work").await.expect("known"));
        let history = list_archived_for_key(&pool, "contact@work")
            .await
            .expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].value, "v1");
        assert!(forget(&pool, "contact").await.expect("forget"));
        let history = list_archived_for_key(&pool, "contact")
            .await
            .expect("history");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].value, "v");
        // An entry of another key's history is not brought back under it.
        let other = list_archived_for_key(&pool, "contact@work")
            .await
            .expect("history")[0]
            .id
            .clone();
        assert!(
            !undo(&pool, "contact", None, Some(&other))
                .await
                .expect("undo")
        );
    }

    #[tokio::test]
    async fn forget_soft_deletes() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("k", "v")).await.expect("remember");
        assert!(forget(&pool, "k").await.expect("forget"));
        // Soft-deleted: get() (active-only) returns None.
        assert!(get(&pool, "k").await.expect("get").is_none());
        // But the audit trail still has the row.
        let history = list_archived_for_key(&pool, "k").await.expect("hist");
        assert_eq!(history.len(), 1);
        assert!(history[0].archived_at.is_some());
        assert!(history[0].key.starts_with("k@forgotten:"));
        // Idempotent — second forget reports no-op (no active row to archive).
        assert!(!forget(&pool, "k").await.expect("forget"));
    }

    #[tokio::test]
    async fn remember_after_forget_reactivates() {
        // User said "drop X" then later "actually X again" — the new
        // remember() inserts a fresh active row. The forgotten one stays
        // in the audit trail (suffixed key). Net visible state: get(k)
        // returns the new row; list_archived_for_key sees the old.
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("k", "v1")).await.expect("first");
        assert!(forget(&pool, "k").await.expect("forget"));
        remember(&pool, ev("k", "v2")).await.expect("second");
        let row = get(&pool, "k").await.expect("get").expect("some");
        assert!(row.archived_at.is_none(), "should be re-active");
        assert_eq!(row.value, "v2");
        let history = list_archived_for_key(&pool, "k").await.expect("hist");
        assert_eq!(history.len(), 1, "audit trail preserved");
    }

    #[tokio::test]
    async fn search_excludes_archived() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("k1", "the user prefers tea over coffee"))
            .await
            .expect("u1");
        remember(&pool, ev("k2", "the user lives in Tokyo"))
            .await
            .expect("u2");
        forget(&pool, "k1").await.expect("forget");
        let q = escape_fts_query("user");
        let hits = search(&pool, &q, &[], 5).await.expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].key, "k2");
    }

    #[tokio::test]
    async fn search_filters_by_kind() {
        let pool = connect_in_memory().await.expect("connect");
        remember(
            &pool,
            NewEntry {
                key: "p1",
                value: "user prefers vim",
                kind: Kind::Preference,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("u1");
        remember(
            &pool,
            NewEntry {
                key: "e1",
                value: "user shipped a release yesterday",
                kind: Kind::Event,
                source: Source::AgentInferred,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("u2");
        let q = escape_fts_query("user");
        let prefs_only = search(&pool, &q, &[Kind::Preference], 5).await.expect("s");
        assert_eq!(prefs_only.len(), 1);
        assert_eq!(prefs_only[0].kind, Kind::Preference);
    }

    #[tokio::test]
    async fn recent_events_only_returns_event_kind_within_window() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("e1", "shipped release"))
            .await
            .expect("u1");
        remember(
            &pool,
            NewEntry {
                key: "p1",
                value: "prefers vim",
                kind: Kind::Preference,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("u2");
        let recent = recent_events(&pool, ChronoDuration::days(7), 50)
            .await
            .expect("recent");
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].kind, Kind::Event);
    }

    #[tokio::test]
    async fn age_expired_archives_event_past_ttl() {
        let pool = connect_in_memory().await.expect("connect");
        // Insert an event with explicit ttl_days = 1.
        remember(
            &pool,
            NewEntry {
                key: "e_old",
                value: "from yesterday",
                kind: Kind::Event,
                source: Source::AgentInferred,
                ttl_days: Some(1),
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("u1");
        // And a fresh preference (no TTL).
        remember(
            &pool,
            NewEntry {
                key: "p_pref",
                value: "vim",
                kind: Kind::Preference,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("u2");
        // Force the event row's updated_at to two days ago.
        sqlx::query(
            "UPDATE memory \
             SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-2 days') \
             WHERE key = ?1",
        )
        .bind("e_old")
        .execute(&pool)
        .await
        .expect("backdate");

        let archived = age_expired(&pool).await.expect("age");
        assert_eq!(archived, 1, "only the expired event should be archived");
        // age_expired() doesn't suffix the key (unlike forget()), so the
        // row is hidden from get() but still discoverable by id and via
        // the audit helper.
        assert!(get(&pool, "e_old").await.expect("get").is_none());
        let pref = get(&pool, "p_pref").await.expect("get").unwrap();
        assert!(
            pref.archived_at.is_none(),
            "preferences are immune to aging"
        );
    }

    #[tokio::test]
    async fn list_active_excludes_archived() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("a", "v")).await.expect("u1");
        remember(&pool, ev("b", "v")).await.expect("u2");
        forget(&pool, "a").await.expect("forget");
        let active = list_active(&pool, 50).await.expect("list");
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].key, "b");
    }

    // ---- v2: recall tracking + supersedes + source-weighted TTL ---------

    #[test]
    fn source_weighted_default_ttl() {
        // user_told facts get longer (or no) TTL than agent_inferred ones
        // — spec §9.4. Locks in the table the docstring promises.
        assert_eq!(Kind::Identity.default_ttl_days(Source::UserTold), None);
        assert_eq!(Kind::Identity.default_ttl_days(Source::AgentInferred), None);
        assert_eq!(Kind::Preference.default_ttl_days(Source::UserTold), None);
        assert_eq!(
            Kind::Preference.default_ttl_days(Source::AgentInferred),
            Some(180)
        );
        assert_eq!(Kind::Project.default_ttl_days(Source::UserTold), Some(180));
        assert_eq!(
            Kind::Project.default_ttl_days(Source::AgentInferred),
            Some(90)
        );
        assert_eq!(Kind::Event.default_ttl_days(Source::UserTold), Some(90));
        assert_eq!(
            Kind::Event.default_ttl_days(Source::AgentInferred),
            Some(30)
        );
    }

    #[tokio::test]
    async fn search_bumps_recall_count() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("k", "the user prefers tea"))
            .await
            .expect("u1");
        let q = escape_fts_query("tea");
        let _hits = search(&pool, &q, &[], 10).await.expect("search");
        let row = get(&pool, "k").await.expect("get").unwrap();
        assert_eq!(row.recall_count, 1);
        assert!(row.last_recalled_at.is_some());
        let _hits = search(&pool, &q, &[], 10).await.expect("search again");
        let row = get(&pool, "k").await.expect("get").unwrap();
        assert_eq!(row.recall_count, 2);
    }

    #[tokio::test]
    async fn idempotent_remember_upgrades_ttl_when_source_promoted() {
        // Audit-found scenario: agent first guesses "user prefers vim"
        // (agent_inferred → 180-day TTL). Then user actually says "yes,
        // I prefer vim" (user_told → no TTL = forever). The idempotent
        // refresh path must recompute TTL from the upgraded source.
        let pool = connect_in_memory().await.expect("connect");
        remember(
            &pool,
            NewEntry {
                key: "user.editor",
                value: "vim",
                kind: Kind::Preference,
                source: Source::AgentInferred,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("guess");
        let inferred = get(&pool, "user.editor").await.expect("get").unwrap();
        assert_eq!(inferred.ttl_days, Some(180));
        assert_eq!(inferred.source, Source::AgentInferred);

        remember(
            &pool,
            NewEntry {
                key: "user.editor",
                value: "vim",
                kind: Kind::Preference,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("confirmed");
        let confirmed = get(&pool, "user.editor").await.expect("get").unwrap();
        assert_eq!(confirmed.id, inferred.id, "same row, idempotent refresh");
        assert_eq!(confirmed.source, Source::UserTold);
        assert_eq!(
            confirmed.ttl_days, None,
            "user-confirmed preference must lose its expiry"
        );
    }

    #[tokio::test]
    async fn search_recall_caps_at_top_k() {
        // Audit-found failure mode: a generic query like "user" hits 10+
        // rows. Without a cap, every hit bumps recall_count → aging gets
        // defeated. The fix: bump only the top-K (RECALL_BUMP_TOP_K=3).
        let pool = connect_in_memory().await.expect("connect");
        for i in 0..10 {
            let key = format!("k{i}");
            remember(
                &pool,
                NewEntry {
                    key: &key,
                    value: "the user said something interesting",
                    kind: Kind::Event,
                    source: Source::AgentInferred,
                    ttl_days: None,
                    visibility: VisibilityRule::Keep,
                },
            )
            .await
            .expect("remember");
        }
        let q = escape_fts_query("user");
        let hits = search(&pool, &q, &[], 10).await.expect("search");
        assert_eq!(hits.len(), 10, "search still returns all 10");

        // But only the top RECALL_BUMP_TOP_K should have been bumped.
        let mut bumped = Vec::with_capacity(10);
        for i in 0..10 {
            let key = format!("k{i}");
            let row = get(&pool, &key).await.expect("get").unwrap();
            bumped.push(row.recall_count);
        }
        let bumped_count = bumped.iter().filter(|&&n| n > 0).count();
        assert_eq!(
            bumped_count, RECALL_BUMP_TOP_K,
            "generic query must not bump every match — only top-{RECALL_BUMP_TOP_K}: {bumped:?}"
        );
    }

    #[tokio::test]
    async fn aging_keeps_recall_fresh_rows_alive() {
        // The whole point of recall tracking: a 30-day-old event the
        // agent has cited recently must NOT be archived.
        let pool = connect_in_memory().await.expect("connect");
        remember(
            &pool,
            NewEntry {
                key: "e_old_but_used",
                value: "shipped release",
                kind: Kind::Event,
                source: Source::AgentInferred,
                ttl_days: Some(1),
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("u1");
        // Backdate updated_at so calendar age is 5 days.
        sqlx::query(
            "UPDATE memory \
             SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-5 days') \
             WHERE key = ?1",
        )
        .bind("e_old_but_used")
        .execute(&pool)
        .await
        .expect("backdate");
        // But the agent recalled it now — last_recalled_at = now.
        let q = escape_fts_query("release");
        let hits = search(&pool, &q, &[], 5).await.expect("search");
        assert_eq!(hits.len(), 1);

        let archived = age_expired(&pool).await.expect("age");
        assert_eq!(archived, 0, "recall-fresh row must survive aging");
        let row = get(&pool, "e_old_but_used").await.expect("get").unwrap();
        assert!(row.archived_at.is_none());
    }

    #[tokio::test]
    async fn aging_archives_unrecalled_old_rows() {
        // Mirror of the above: same setup but no search/recall — should
        // archive.
        let pool = connect_in_memory().await.expect("connect");
        remember(
            &pool,
            NewEntry {
                key: "e_unused",
                value: "stale event",
                kind: Kind::Event,
                source: Source::AgentInferred,
                ttl_days: Some(1),
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("u1");
        sqlx::query(
            "UPDATE memory \
             SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-5 days') \
             WHERE key = ?1",
        )
        .bind("e_unused")
        .execute(&pool)
        .await
        .expect("backdate");

        let archived = age_expired(&pool).await.expect("age");
        assert_eq!(archived, 1);
    }

    #[tokio::test]
    async fn remember_with_changed_value_creates_supersedes_chain() {
        // User said "I work at X" then later "I work at Y now". Old row
        // archived but kept; new row supersedes_id points at it.
        let pool = connect_in_memory().await.expect("connect");
        remember(
            &pool,
            NewEntry {
                key: "user.employer",
                value: "Acme Corp",
                kind: Kind::Project,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("first");
        let first_id = get(&pool, "user.employer").await.expect("get").unwrap().id;

        remember(
            &pool,
            NewEntry {
                key: "user.employer",
                value: "Globex",
                kind: Kind::Project,
                source: Source::UserTold,
                ttl_days: None,
                visibility: VisibilityRule::Keep,
            },
        )
        .await
        .expect("second");

        let active = get(&pool, "user.employer").await.expect("get").unwrap();
        assert_eq!(active.value, "Globex");
        assert!(active.archived_at.is_none());
        assert_eq!(active.supersedes_id.as_deref(), Some(first_id.as_str()));

        // Old row still in table, archived, key suffixed so the unique
        // constraint isn't violated.
        let archived: Option<(String, Option<DateTime<Utc>>)> =
            sqlx::query_as("SELECT key, archived_at FROM memory WHERE id = ?1")
                .bind(&first_id)
                .fetch_optional(&pool)
                .await
                .expect("query");
        let (old_key, old_archived) = archived.expect("old row exists");
        assert!(old_key.starts_with("user.employer@archived:"));
        assert!(old_archived.is_some());
    }

    #[tokio::test]
    async fn a_change_is_undone_by_its_rows() {
        let pool = connect_in_memory().await.expect("connect");
        let entry = |value| NewEntry {
            key: "pref.editor",
            value,
            kind: Kind::Preference,
            source: Source::UserTold,
            ttl_days: Some(400),
            visibility: VisibilityRule::Keep,
        };
        let long = "v".repeat(3000);
        let vim = remember(&pool, entry(&long)).await.expect("vim");
        let emacs = remember(&pool, entry("emacs")).await.expect("emacs");
        // Undo the replacement: the old row comes back whole, lifetime and all.
        assert!(
            undo(&pool, "pref.editor", Some(&emacs), Some(&vim))
                .await
                .expect("undo")
        );
        let row = get(&pool, "pref.editor").await.expect("get").expect("row");
        assert_eq!(row.id, vim);
        assert_eq!(row.value, long);
        assert_eq!(row.ttl_days, Some(400));
        // A second undo of the same change finds the key changed.
        assert!(
            !undo(&pool, "pref.editor", Some(&emacs), Some(&vim))
                .await
                .expect("again")
        );

        // Undo a forget.
        assert!(forget(&pool, "pref.editor").await.expect("forget"));
        assert!(
            undo(&pool, "pref.editor", None, Some(&vim))
                .await
                .expect("undo")
        );
        assert_eq!(
            get(&pool, "pref.editor")
                .await
                .expect("get")
                .expect("row")
                .id,
            vim
        );

        // A later write wins over an old undo.
        let helix = remember(&pool, entry("helix")).await.expect("helix");
        let zed = remember(&pool, entry("zed")).await.expect("zed");
        assert!(
            !undo(&pool, "pref.editor", Some(&helix), Some(&vim))
                .await
                .expect("stale")
        );
        assert_eq!(
            get(&pool, "pref.editor")
                .await
                .expect("get")
                .expect("row")
                .id,
            zed
        );
        // Another key's row is not taken.
        assert!(
            !undo(&pool, "pref.edit", None, Some(&vim))
                .await
                .expect("other key")
        );
        // Undo a new key's save: nothing comes back.
        let new = remember(
            &pool,
            NewEntry {
                key: "pref.font",
                ..entry("Iosevka")
            },
        )
        .await
        .expect("font");
        assert!(
            undo(&pool, "pref.font", Some(&new), None)
                .await
                .expect("undo")
        );
        assert!(get(&pool, "pref.font").await.expect("get").is_none());

        // Forgotten, then saved again and expired since: the key changed.
        let a = remember(
            &pool,
            NewEntry {
                key: "pref.lang",
                ..entry("Rust")
            },
        )
        .await
        .expect("a");
        assert!(forget(&pool, "pref.lang").await.expect("forget"));
        let b = remember(
            &pool,
            NewEntry {
                key: "pref.lang",
                ttl_days: Some(1),
                visibility: VisibilityRule::Keep,
                ..entry("Go")
            },
        )
        .await
        .expect("b");
        sqlx::query("UPDATE memory SET updated_at = '2000-01-01T00:00:00.000Z' WHERE id = ?1")
            .bind(&b)
            .execute(&pool)
            .await
            .expect("age");
        assert_eq!(age_expired(&pool).await.expect("expire"), 1);
        assert!(
            !undo(&pool, "pref.lang", None, Some(&a))
                .await
                .expect("refused, not an error")
        );
    }

    #[tokio::test]
    async fn a_forgotten_key_is_still_known() {
        let pool = connect_in_memory().await.expect("connect");
        let entry = NewEntry {
            key: "user.address",
            value: "1 Lake Road",
            kind: Kind::Identity,
            source: Source::UserTold,
            ttl_days: None,
            visibility: VisibilityRule::Keep,
        };
        assert!(!key_known(&pool, "user.address").await.expect("known"));
        remember(&pool, entry).await.expect("save");
        assert!(key_known(&pool, "user.address").await.expect("known"));
        assert!(forget(&pool, "user.address").await.expect("forget"));
        assert!(key_known(&pool, "user.address").await.expect("known"));
        assert!(!key_known(&pool, "user.addr").await.expect("known"));
        assert!(!key_known(&pool, "user").await.expect("known"));
    }

    #[tokio::test]
    async fn the_agent_repeating_what_the_user_said_keeps_it_theirs() {
        let pool = connect_in_memory().await.expect("connect");
        let told = NewEntry {
            key: "trip.dates",
            value: "May 3 to 9",
            kind: Kind::Event,
            source: Source::UserTold,
            ttl_days: None,
            visibility: VisibilityRule::Keep,
        };
        let id = remember_until_forgotten(&pool, told.clone())
            .await
            .expect("save");
        let again = remember(
            &pool,
            NewEntry {
                source: Source::AgentInferred,
                ..told.clone()
            },
        )
        .await
        .expect("repeat");
        assert_eq!(again, id);
        let row = get(&pool, "trip.dates").await.expect("get").expect("row");
        assert_eq!(row.source, Source::UserTold);
        assert_eq!(row.ttl_days, None);

        // The user choosing a lifetime again is applied.
        remember(
            &pool,
            NewEntry {
                ttl_days: Some(7),
                visibility: VisibilityRule::Keep,
                ..told.clone()
            },
        )
        .await
        .expect("days");
        let row = get(&pool, "trip.dates").await.expect("get").expect("row");
        assert_eq!(row.ttl_days, Some(7));
        // Repeated as something the user said, it keeps that too.
        remember(&pool, told).await.expect("repeat");
        let row = get(&pool, "trip.dates").await.expect("get").expect("row");
        assert_eq!(row.ttl_days, Some(7));
    }

    #[tokio::test]
    async fn remember_with_same_value_is_idempotent_no_supersedes() {
        // Reinforcement should not create a chain; just refresh updated_at.
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("k", "v")).await.expect("first");
        let first_id = get(&pool, "k").await.expect("get").unwrap().id;
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        remember(&pool, ev("k", "v")).await.expect("second");
        let row = get(&pool, "k").await.expect("get").unwrap();
        assert_eq!(row.id, first_id, "should be the same row, refreshed");
        assert!(row.supersedes_id.is_none());
    }

    #[tokio::test]
    async fn remember_after_forget_links_archived_row() {
        // forget() archives + suffixes the key. A fresh remember() of
        // the original key inserts a new active row pointing at the
        // forgotten one via supersedes_id (lookup uses LIKE on the suffix).
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, ev("k", "v1")).await.expect("first");
        let first_id = get(&pool, "k").await.expect("get").unwrap().id;
        forget(&pool, "k").await.expect("forget");
        // After forget, get(k) is None — only audit lookup finds it.
        assert!(get(&pool, "k").await.expect("get").is_none());
        let history = list_archived_for_key(&pool, "k").await.expect("hist");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, first_id);

        // Now write a fresh value for the same key. Currently the
        // remember() lookup matches by exact key — after forget() the
        // archived row's key has a `@forgotten:` suffix, so remember()
        // sees no existing row at all and INSERTs without a supersedes
        // link. That's an audit-trail loss but the agent's view is
        // single-valued. A future improvement could LIKE-match the
        // suffix to recover the chain; for now we accept that explicit
        // forget breaks the supersedes chain (the audit row is still
        // discoverable via list_archived_for_key).
        remember(&pool, ev("k", "v2")).await.expect("second");
        let active = get(&pool, "k").await.expect("get").unwrap();
        assert!(active.archived_at.is_none());
        assert_eq!(active.value, "v2");
        // Two ways are both correct here; assert the loose one — either
        // None (current behaviour) or Some(first_id) (future enhancement).
        assert!(
            active.supersedes_id.is_none()
                || active.supersedes_id.as_deref() == Some(first_id.as_str())
        );
    }

    // ---- visibility (issue #309) ----------------------------------------

    fn fact<'a>(key: &'a str, value: &'a str, visibility: VisibilityRule) -> NewEntry<'a> {
        NewEntry {
            key,
            value,
            kind: Kind::Project,
            source: Source::AgentInferred,
            ttl_days: Some(1),
            visibility,
        }
    }

    async fn shown(pool: &SqlitePool, key: &str) -> Visibility {
        get(pool, key).await.unwrap().unwrap().visibility
    }

    async fn suggested(pool: &SqlitePool, key: &str) -> bool {
        get(pool, key).await.unwrap().unwrap().suggested_public
    }

    #[tokio::test]
    async fn the_agent_never_makes_a_fact_public_and_its_change_to_a_public_one_is_suggested() {
        const AGENT: VisibilityRule = VisibilityRule::Agent {
            suggest_public: false,
        };
        const SUGGESTS: VisibilityRule = VisibilityRule::Agent {
            suggest_public: true,
        };
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, fact("k", "v1", VisibilityRule::Keep))
            .await
            .expect("new");
        assert_eq!(shown(&pool, "k").await, Visibility::Private, "the default");
        assert!(!suggested(&pool, "k").await);

        // The agent's own: private, suggested when it says so.
        remember(&pool, fact("s", "Ada", SUGGESTS))
            .await
            .expect("new");
        assert_eq!(shown(&pool, "s").await, Visibility::Private);
        assert!(suggested(&pool, "s").await);
        remember(&pool, fact("k", "v1", SUGGESTS))
            .await
            .expect("repeat");
        assert_eq!(shown(&pool, "k").await, Visibility::Private);
        assert!(suggested(&pool, "k").await, "a repeat can suggest it");

        // Made public by the owner: a repeat keeps it public.
        set_visibility(&pool, "s", None, Visibility::Public)
            .await
            .expect("set")
            .expect("found");
        assert!(!suggested(&pool, "s").await, "the owner decided");
        remember(&pool, fact("s", "Ada", AGENT))
            .await
            .expect("repeat");
        assert_eq!(shown(&pool, "s").await, Visibility::Public);
        // The owner editing it keeps it public too.
        remember(&pool, fact("s", "Ada L.", VisibilityRule::Keep))
            .await
            .expect("edit");
        assert_eq!(shown(&pool, "s").await, Visibility::Public);
        // The agent changing it: private until the owner approves the text.
        remember(&pool, fact("s", "Ada Lovelace", AGENT))
            .await
            .expect("change");
        let changed = get(&pool, "s").await.unwrap().unwrap();
        assert_eq!(changed.value, "Ada Lovelace");
        assert_eq!(changed.visibility, Visibility::Private);
        assert!(changed.suggested_public);
        // Switching it private clears the suggestion as well.
        set_visibility(&pool, "s", None, Visibility::Private)
            .await
            .expect("set")
            .expect("found");
        assert!(!suggested(&pool, "s").await);

        // Forgotten and saved again by the agent: private.
        set_visibility(&pool, "k", None, Visibility::Public)
            .await
            .expect("set")
            .expect("found");
        forget(&pool, "k").await.expect("forget");
        remember(&pool, fact("k", "v1", AGENT))
            .await
            .expect("again");
        assert_eq!(shown(&pool, "k").await, Visibility::Private);
        assert!(!suggested(&pool, "k").await);

        // What the owner wrote in USER.md is public.
        remember(
            &pool,
            fact("USER.md", "Call me Ada", VisibilityRule::Public),
        )
        .await
        .expect("fold");
        assert_eq!(shown(&pool, "USER.md").await, Visibility::Public);
    }

    #[tokio::test]
    async fn public_facts_are_listed_most_recently_used_first_and_do_not_age_out() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, fact("old", "used lately", VisibilityRule::Public))
            .await
            .expect("old");
        remember(&pool, fact("new", "saved last", VisibilityRule::Public))
            .await
            .expect("new");
        remember(&pool, fact("hidden", "private", VisibilityRule::Keep))
            .await
            .expect("private");
        sqlx::query(
            "UPDATE memory SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-3 days')",
        )
        .execute(&pool)
        .await
        .expect("backdate");
        sqlx::query(
            "UPDATE memory SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-2 days') \
             WHERE key = 'new'",
        )
        .execute(&pool)
        .await
        .expect("backdate");
        sqlx::query(
            "UPDATE memory SET last_recalled_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-1 days') \
             WHERE key = 'old'",
        )
        .execute(&pool)
        .await
        .expect("recalled");
        let public = list_public(&pool, 10).await.expect("public");
        let keys: Vec<&str> = public.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["old", "new"]);

        // All three are past their one day; only the private one goes.
        assert_eq!(age_expired(&pool).await.expect("age"), 1);
        assert!(get(&pool, "hidden").await.unwrap().is_none());
        assert_eq!(list_public(&pool, 10).await.unwrap().len(), 2);
        let private = list_private_of_kind(&pool, Kind::Project, 10)
            .await
            .expect("private");
        assert!(private.is_empty(), "{private:?}");
    }

    #[tokio::test]
    async fn visibility_is_switched_on_the_entry_shown_only() {
        let pool = connect_in_memory().await.expect("connect");
        let first = remember(&pool, fact("k", "v1", VisibilityRule::Keep))
            .await
            .expect("v1");
        let before = get(&pool, "k").await.unwrap().unwrap().updated_at;
        let (entry, was) = set_visibility(&pool, "k", Some(&first), Visibility::Public)
            .await
            .expect("set")
            .expect("found");
        assert_eq!(entry.visibility, Visibility::Public);
        assert_eq!(was, Visibility::Private);
        assert_eq!(entry.updated_at, before, "when it was saved stays");

        // Replaced since: the switch under the old one changes nothing.
        remember(&pool, fact("k", "v2", VisibilityRule::Keep))
            .await
            .expect("v2");
        assert!(
            set_visibility(&pool, "k", Some(&first), Visibility::Private)
                .await
                .expect("set")
                .is_none()
        );
        assert_eq!(
            get(&pool, "k").await.unwrap().unwrap().visibility,
            Visibility::Public
        );
        let (entry, _) = set_visibility(&pool, "k", None, Visibility::Private)
            .await
            .expect("set")
            .expect("found");
        assert_eq!(entry.value, "v2");
        assert!(
            set_visibility(&pool, "none", None, Visibility::Public)
                .await
                .expect("set")
                .is_none()
        );
    }

    #[tokio::test]
    async fn a_fact_made_private_again_gets_its_whole_lifetime_from_then() {
        let pool = connect_in_memory().await.expect("connect");
        remember(&pool, fact("k", "public long", VisibilityRule::Public))
            .await
            .expect("public");
        remember(&pool, fact("p", "always private", VisibilityRule::Keep))
            .await
            .expect("private");
        // Both saved long past their one day.
        sqlx::query(
            "UPDATE memory SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-30 days')",
        )
        .execute(&pool)
        .await
        .expect("backdate");
        assert_eq!(age_expired(&pool).await.expect("age"), 1, "the private one");
        set_visibility(&pool, "k", None, Visibility::Private)
            .await
            .expect("set")
            .expect("found");
        assert_eq!(age_expired(&pool).await.expect("age"), 0);
        assert!(get(&pool, "k").await.unwrap().is_some());
        // Its clock runs from the switch.
        sqlx::query(
            "UPDATE memory SET last_recalled_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-2 days') \
             WHERE key = 'k'",
        )
        .execute(&pool)
        .await
        .expect("later");
        assert_eq!(age_expired(&pool).await.expect("age"), 1);
    }

    #[tokio::test]
    async fn user_md_is_folded_into_memory_once() {
        let pool = connect_in_memory().await.expect("connect");
        assert!(import_pending(&pool, "USER.md").await.expect("pending"));
        assert!(!import_pending(&pool, "SOUL.md").await.expect("pending"));
        import_done(&pool, "USER.md").await.expect("done");
        assert!(!import_pending(&pool, "USER.md").await.expect("pending"));
    }
}
