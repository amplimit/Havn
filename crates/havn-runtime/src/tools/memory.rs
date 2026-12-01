//! Typed memory tools (spec §9.4): `memory_remember`, `memory_search`,
//! `memory_forget`. Backed by the agent-side SQLite `memory` table with
//! `kind` + `source` + `ttl_days` + `archived_at`. And
//! `conversation_search` over the past chats of the person talking
//! (issue #105).
//!
//! From the user's seat: the agent saves facts about you in four
//! categories so the dashboard can show them grouped, and so the daily
//! aging pass knows which facts to expire (events / projects) versus
//! which to keep forever (identity / preferences). Old "memory_store"
//! wrote untyped key/value blobs; this surface replaces it.

use std::fmt::Write as _;

use async_trait::async_trait;
use havn_db::agent::conversations::{self, ChatTurn};
use havn_db::agent::memory::{self, Kind, NewEntry, Source, Visibility, VisibilityRule};
use havn_db::agent::pages;
use serde_json::{Value, json};

use super::{Tool, ToolCtx, ToolResult};

tokio::task_local! {
    /// What the memory tools change in a reply's turn, for the dashboard
    /// to show under the reply (issue #105). Set around a user turn.
    pub static MEMORY_CHANGES: std::sync::Arc<std::sync::Mutex<Vec<Noted>>>;
    /// The conversation turn a reply answers, set around its tool loop: a
    /// fact saved there was saved in reply to it (issue #336). It may have
    /// been said earlier in the chat, or found by a tool or a subagent of
    /// the reply: what checks it reads the branch up to this turn and the
    /// replies to it. Not set for a chat's summary, the dashboard, a
    /// heartbeat or a scheduled run, whose facts no one turn said.
    pub static SOURCE_TURN: String;
}

/// A turn's net change to one key: the entry before its first change
/// and the one after its last.
#[derive(Debug, Clone)]
pub struct Noted {
    key: String,
    before: Option<Row>,
    after: Option<Row>,
}

/// Row id, value, kind, visibility, and whether it is suggested public.
type Row = (String, String, Kind, Visibility, bool);

/// Note a change to `key` from `before` to `after`.
fn note_change(key: &str, before: Option<Row>, after: Option<Row>) {
    let _ = MEMORY_CHANGES.try_with(|changes| {
        let mut changes = changes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(noted) = changes.iter_mut().find(|n| n.key == key) {
            noted.after = after;
        } else if changes.len() < havn_proto::MAX_MEMORY_CHANGES {
            changes.push(Noted {
                key: key.to_string(),
                before,
                after,
            });
        }
    });
}

/// What `noted` changed, as the dashboard shows it: a key left as it was
/// (an entry repeated, or saved then forgotten) is not shown.
pub fn changes(noted: Vec<Noted>) -> Vec<havn_proto::MemoryChange> {
    noted
        .into_iter()
        .filter_map(|n| {
            let same = match (&n.before, &n.after) {
                (Some(b), Some(a)) => b.0 == a.0,
                (None, None) => true,
                _ => false,
            };
            if same {
                return None;
            }
            let (action, value, kind) = match (&n.after, &n.before) {
                (Some((_, value, kind, _, _)), _) => (havn_proto::MemoryAction::Saved, value, kind),
                (None, Some((_, value, kind, _, _))) => {
                    (havn_proto::MemoryAction::Forgot, value, kind)
                }
                (None, None) => return None,
            };
            Some(havn_proto::MemoryChange {
                action,
                key: n.key.clone(),
                value: value
                    .chars()
                    .take(havn_proto::MAX_MEMORY_CHANGE_CHARS)
                    .collect(),
                value_cut: value.chars().count() > havn_proto::MAX_MEMORY_CHANGE_CHARS,
                kind: kind.as_str().to_string(),
                before: n.before.as_ref().map(|b| b.0.clone()),
                after: n.after.as_ref().map(|a| a.0.clone()),
                visibility: n.after.as_ref().map(|a| a.3.as_str().to_string()),
                suggested_public: n.after.as_ref().is_some_and(|a| a.4),
            })
        })
        .collect()
}

const SEARCH_LIMIT: u32 = 10;

/// Cap on `value` length per row. 4 KB is generous for a single fact and
/// keeps any one row from dominating the FTS5 token budget.
const MAX_VALUE_BYTES: usize = havn_proto::MAX_MEMORY_VALUE_BYTES;

pub struct MemoryRememberTool;

/// Whether this turn may change the agent's memory (issue #218): one
/// answering its owner, the heartbeat, or a task the owner scheduled.
/// Anything else (someone else's chat, their scheduled task, another
/// agent's question) may not.
fn may_change_memory() -> bool {
    super::gateway::FROM_OWNER
        .try_with(|owner| *owner)
        .unwrap_or(false)
}

/// Whether the turn answers the owner in a private chat of theirs (issue
/// #309): only there does a fact the agent saves carry its suggestion to
/// make it public. [`super::gateway::IN_GROUP`] is set around chat turns
/// only, so heartbeats and scheduled tasks are not.
fn in_owner_private_chat() -> bool {
    may_change_memory()
        && super::gateway::IN_GROUP
            .try_with(|group| !*group)
            .unwrap_or(false)
}

const NOT_THE_OWNER: [&str; 2] = [
    "only your owner's conversations change your memory, and this one is with someone else: \
     nothing was saved or forgotten",
    "只有和所有者的对话才能改动你的记忆，而这个对话是和别人的：什么都没有保存或删除",
];

#[async_trait]
impl Tool for MemoryRememberTool {
    fn name(&self) -> &'static str {
        "memory_remember"
    }

    fn description(&self) -> &'static str {
        "Save a typed fact to long-term memory. Pick `kind` carefully: \
         'identity' for stable facts about the user (name, role); \
         'preference' for durable preferences and corrections; \
         'project' for facts about current work that may go stale; \
         'event' for time-stamped incidents (default 30-day expiry). \
         Set `source: 'user_told'` when the user said it directly, \
         'agent_inferred' when you guessed it. Everything you save is \
         private: in your owner's own private chats only. Set \
         `suggest_public: true` when it is something anyone talking to \
         you may know about your owner (their name, how to address them, \
         their language, the work they do in public); when unsure, don't. \
         That only suggests it: your owner makes it public on the \
         dashboard, and then it is put in front of everyone you talk to. \
         The suggestion counts only in your owner's own private chats. A \
         public fact you repeat as it is stays public; one you change goes \
         back to private until your owner approves it again. Replaces any \
         existing entry with the same key. The dashboard shows users \
         exactly what you've remembered — keep entries short and \
         specific."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "key": {
                    "type": "string",
                    "description": "Short stable identifier (e.g., 'user.name', 'project.repo', 'event.2026-05-03.shipped-1.4')."
                },
                "value": {
                    "type": "string",
                    "description": "The fact itself, plain text, ≤ 4 KB."
                },
                "kind": {
                    "type": "string",
                    "enum": ["identity", "preference", "project", "event"],
                    "description": "Category — drives lifetime + dashboard grouping."
                },
                "source": {
                    "type": "string",
                    "enum": ["user_told", "agent_inferred"],
                    "default": "agent_inferred"
                },
                "ttl_days": {
                    "type": "integer",
                    "description": "Override default TTL. Omit to use the kind's default (identity/preference: never expire; project: 90; event: 30)."
                },
                "suggest_public": {
                    "type": "boolean",
                    "description": "Suggest to your owner that anyone talking to you may be told this. Only your owner makes a fact public. When unsure, false."
                }
            },
            "required": ["key", "value", "kind"]
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        if !may_change_memory() {
            return ToolResult::Error(crate::lang().of(NOT_THE_OWNER).into());
        }
        let Some(key) = input.get("key").and_then(Value::as_str) else {
            return ToolResult::Error("missing required field: key".into());
        };
        let Some(value) = input.get("value").and_then(Value::as_str) else {
            return ToolResult::Error("missing required field: value".into());
        };
        let Some(kind_raw) = input.get("kind").and_then(Value::as_str) else {
            return ToolResult::Error(
                "missing required field: kind (identity|preference|project|event)".into(),
            );
        };
        let Some(kind) = Kind::parse(kind_raw) else {
            return ToolResult::Error(format!(
                "invalid kind {kind_raw:?}; expected one of identity|preference|project|event"
            ));
        };
        let source = input
            .get("source")
            .and_then(Value::as_str)
            .map_or(Source::AgentInferred, |s| {
                Source::parse(s).unwrap_or(Source::AgentInferred)
            });
        let ttl_days = input.get("ttl_days").and_then(Value::as_i64);
        let suggest = input
            .get("suggest_public")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if let Err(why) = havn_proto::check_memory_key(key) {
            return ToolResult::Error(why);
        }

        // Only the owner makes a fact public (issue #309); the agent may
        // suggest it, in the owner's own private chats.
        let owner_chat = in_owner_private_chat();
        let visibility = VisibilityRule::Agent {
            suggest_public: suggest && owner_chat,
        };

        let (_, truncated, (saved_as, suggested)) = match save(
            false,
            ctx,
            NewEntry {
                key,
                value,
                kind,
                source,
                ttl_days,
                visibility,
            },
        )
        .await
        {
            Ok(saved) => saved,
            Err(e) => return ToolResult::Error(format!("memory_remember failed: {e}")),
        };

        let suffix = if truncated {
            " (value was truncated to the memory entry size cap)"
        } else {
            ""
        };
        let shown = match (saved_as, suggested) {
            (Visibility::Public, _) => "public",
            (Visibility::Private, true) => {
                "private, suggested public: your owner decides on the dashboard"
            }
            (Visibility::Private, false) if suggest => {
                "private; a fact can be suggested public only in your owner's own private chats"
            }
            (Visibility::Private, false) => "private",
        };
        ToolResult::Ok(format!(
            "remembered {key:?} as {}, {shown}{suffix}",
            kind.as_str()
        ))
    }
}

/// `value`, cut to [`MAX_VALUE_BYTES`] with a marker when over it, and
/// whether it was cut.
pub fn within_cap(value: &str) -> (String, bool) {
    // Truncate-with-marker rather than reject: the agent can still write
    // the important prefix and sees in the result that it was cut.
    if value.len() <= MAX_VALUE_BYTES {
        return (value.to_string(), false);
    }
    const MARKER: &str = "\n…(truncated to fit memory entry size cap)";
    let room = MAX_VALUE_BYTES - MARKER.len();
    let end = value
        .char_indices()
        .map(|(i, c)| i + c.len_utf8())
        .take_while(|&end| end <= room)
        .last()
        .unwrap_or(0);
    (format!("{}{MARKER}", &value[..end]), true)
}

/// Save `new` as the active entry for its key, cutting a value over
/// [`MAX_VALUE_BYTES`] with a marker, and embed it when an embedder is
/// wired: the row's id, whether the value was cut, and its visibility and
/// whether it is suggested public.
/// With `until_forgotten` it never expires (`new.ttl_days` is ignored).
/// What the `memory_remember` tool and the dashboard save go through.
pub async fn save(
    until_forgotten: bool,
    ctx: &ToolCtx,
    new: NewEntry<'_>,
) -> havn_db::Result<(String, bool, (Visibility, bool))> {
    let (stored_value, truncated) = within_cap(new.value);
    let key = new.key;
    // The entry it replaces, if any, for the chat's note of the change.
    let before = memory::get(&ctx.agent_db, key)
        .await
        .ok()
        .flatten()
        .map(|e| (e.id, e.value, e.kind, e.visibility, e.suggested_public));
    let entry = NewEntry {
        key,
        value: &stored_value,
        kind: new.kind,
        source: new.source,
        ttl_days: new.ttl_days,
        visibility: new.visibility,
    };
    let row_id = if until_forgotten {
        memory::remember_until_forgotten(&ctx.agent_db, entry).await?
    } else {
        memory::remember(&ctx.agent_db, entry).await?
    };
    // The turn it was saved in reply to, to check it against later; a
    // fact whose turn cannot be noted (its chat deleted meanwhile) is
    // kept all the same.
    if let Ok(turn) = SOURCE_TURN.try_with(Clone::clone)
        && let Err(e) = memory::note_source(&ctx.agent_db, &row_id, &turn).await
    {
        tracing::warn!(key, error = %e, "could not note where a fact was said");
    }
    // As the write decided it.
    let (visibility, suggested) = memory::fetch_by_id(&ctx.agent_db, &row_id)
        .await?
        .map_or((Visibility::Private, false), |e| {
            (e.visibility, e.suggested_public)
        });
    // Noted as soon as it is written: a turn stopped while it embeds
    // keeps the entry, and shows it.
    note_change(
        key,
        before,
        Some((
            row_id.clone(),
            stored_value.clone(),
            new.kind,
            visibility,
            suggested,
        )),
    );

    embed_entry(&ctx.agent_db, &ctx.embedder, &row_id, key, &stored_value).await;
    Ok((row_id, truncated, (visibility, suggested)))
}

/// Hybrid retrieval (spec §9.4 v0.7): embed `"<key>: <value>"` of entry
/// `id`, pinned to the row id so a concurrent write to the same key cannot
/// get this vector. A failure leaves the row BM25-only until the startup
/// backfill heals it.
pub async fn embed_entry(
    pool: &sqlx::SqlitePool,
    embedder: &crate::embedding::EmbedderHandle,
    id: &str,
    key: &str,
    value: &str,
) {
    let Some(emb) = embedder else {
        return;
    };
    if id.is_empty() {
        return;
    }
    match emb.embed(&format!("{key}: {value}")).await {
        Ok(vec) => {
            if let Err(e) = memory::set_embedding_by_id(pool, id, &vec).await {
                tracing::warn!(key, error = %e, "set_embedding_by_id failed; row stored without vector");
            }
        }
        Err(e) => {
            tracing::warn!(key, error = %e, "embedder failed; row stored without vector");
        }
    }
}

pub struct MemorySearchTool;

#[async_trait]
impl Tool for MemorySearchTool {
    fn name(&self) -> &'static str {
        "memory_search"
    }

    fn description(&self) -> &'static str {
        "Search active memory entries, and in your owner's own chats your topic pages. \
         Returns up to 10 facts ranked by relevance, and up to 5 pages. Pass `kinds: [...]` \
         to restrict to specific memory categories (e.g. only 'event' for 'what happened \
         recently'); pages are left out then. For what was said in earlier chats, use \
         conversation_search."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Search terms." },
                "kinds": {
                    "type": "array",
                    "items": { "type": "string", "enum": ["identity", "preference", "project", "event"] },
                    "description": "Optional — restrict results to these memory kinds."
                }
            },
            "required": ["query"]
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        let Some(raw_query) = input.get("query").and_then(Value::as_str) else {
            return ToolResult::Error("missing required field: query".into());
        };
        if raw_query.trim().is_empty() {
            return ToolResult::Error("query must be non-empty".into());
        }
        let kinds: Vec<Kind> = input
            .get("kinds")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().and_then(Kind::parse))
                    .collect()
            })
            .unwrap_or_default();
        // Hybrid search (spec §9.4 v0.7): combines BM25 + cosine
        // when an embedder is wired, falls back to FTS5-only when
        // not. Hybrid takes the RAW query (it escapes for FTS
        // internally; embedding uses natural language).
        let mem_source = crate::embedding::hybrid::MemorySource::new(&ctx.agent_db);
        let memory_hits = match crate::embedding::hybrid::search(
            &mem_source,
            &ctx.embedder,
            raw_query,
            &kinds,
            SEARCH_LIMIT,
            crate::embedding::hybrid::HybridParams::default(),
        )
        .await
        {
            Ok(hits) => hits,
            Err(e) => return ToolResult::Error(format!("memory search failed: {e}")),
        };
        // Topic pages too (issue #337), unless only some kinds of facts
        // are asked for.
        // Pages only in the owner's own private chats: elsewhere page_read,
        // which the owner reviews, reads them; an "always allow" of
        // memory_search given for facts does not reach pages.
        let page_hits = if kinds.is_empty() && in_owner_private_chat() {
            match pages::search(&ctx.agent_db, raw_query, PAGE_SEARCH_LIMIT).await {
                Ok(hits) => hits,
                Err(e) => return ToolResult::Error(format!("memory search failed: {e}")),
            }
        } else {
            Vec::new()
        };
        if memory_hits.is_empty() && page_hits.is_empty() {
            return ToolResult::Ok("(no matches)".into());
        }

        // In someone else's conversation, the owner sees this before the
        // model does (issue #255).
        let mut out = String::new();
        if !page_hits.is_empty() {
            out.push_str("# Topic pages (read one with page_read)\n\n");
            for page in &page_hits {
                writeln!(
                    out,
                    "- [[{}]] {}: {}",
                    page.slug,
                    pages::one_line(&page.title),
                    pages::one_line(&page.summary)
                )
                .ok();
            }
            out.push('\n');
        }
        if !memory_hits.is_empty() {
            out.push_str("# Memory entries\n\n");
            for entry in memory_hits {
                writeln!(
                    out,
                    "- [{}] `{}`: {}",
                    entry.kind.as_str(),
                    entry.key,
                    entry.value
                )
                .ok();
            }
            out.push('\n');
        }
        ToolResult::Ok(out)
    }
}

/// Topic pages `memory_search` gives, at most.
const PAGE_SEARCH_LIMIT: u32 = 5;

const PAGE_DESCRIPTION: &str = "Topic pages hold what needs more room than a fact: \
     a project's state, how a setup works, what was decided and why. One page a topic, \
     named by a slug (lower-case letters, digits and -), with a title, a one-line summary \
     (the index shows it) and an optional domain that groups pages in the index.";

pub struct PageWriteTool;

/// The slug given, without the `[[ ]]` of a link around it.
fn slug_of(input: &Value) -> &str {
    input
        .get("slug")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .trim_start_matches("[[")
        .trim_end_matches("]]")
        .trim()
}

#[async_trait]
impl Tool for PageWriteTool {
    fn name(&self) -> &'static str {
        "page_write"
    }

    fn description(&self) -> &'static str {
        "Write a topic page: create it, or replace the whole page under the slug, the \
         version it replaces kept. To change a page there is, read it first with page_read, \
         keep what still holds, and pass the `version` page_read gave: a page changed since \
         is not overwritten. Link other pages with [[slug]]. Quote what matters as your owner \
         said it (commands, values, names, what was decided), with its date; when a value \
         changes, keep the old one as history (\"was X until 2026-11-20\"). Pages are \
         private, for your owner's own chats. Never write passwords, keys or other secrets."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "slug": { "type": "string", "description": "The page's name, such as kestrel-hosting." },
                "title": { "type": "string", "description": "One line." },
                "summary": { "type": "string", "description": "One sentence on what the page covers, for the index." },
                "domain": { "type": "string", "description": "Optional: a group for the index, such as projects or infrastructure." },
                "body": { "type": "string", "description": "The whole page, Markdown." },
                "version": { "type": "string", "description": "The version page_read gave, to change a page there is; leave it out for a new page." }
            },
            "required": ["slug", "title", "summary", "body"]
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        if !may_change_memory() {
            return ToolResult::Error(crate::lang().of(NOT_THE_OWNER).into());
        }
        let text = |name: &str| input.get(name).and_then(Value::as_str).unwrap_or_default();
        let page = pages::NewPage {
            slug: slug_of(&input),
            title: text("title").trim(),
            summary: text("summary").trim(),
            domain: text("domain").trim(),
            body: text("body"),
        };
        if let Err(why) = pages::check(&page) {
            return ToolResult::Error(format!("{why}. {PAGE_DESCRIPTION}"));
        }
        if [page.title, page.summary, page.domain, page.body]
            .iter()
            .any(|t| crate::secrets::redact(t) != *t)
        {
            return ToolResult::Error(
                "the page has a secret's value in it: write [secret:<name>] instead, or leave it out"
                    .into(),
            );
        }
        let version = input
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty());
        let written =
            match pages::write(&ctx.agent_db, page, false, pages::Over::Read(version)).await {
                Ok(written) => written,
                Err(e) => return ToolResult::Error(format!("page_write failed: {e}")),
            };
        let (id, mut out) = match written {
            pages::Written::Stale { now: Some(_) } => {
                return ToolResult::Error(format!(
                    "[[{slug}]] is not the version you read{none}: read it again with page_read, \
                     keep what still holds, and write it with the version it gives",
                    slug = page.slug,
                    none = if version.is_none() {
                        " (you gave none: it is there already)"
                    } else {
                        ""
                    },
                ));
            }
            pages::Written::Stale { now: None } => {
                return ToolResult::Error(format!(
                    "there is no page [[{}]] now: leave `version` out to write it as a new page",
                    page.slug
                ));
            }
            pages::Written::Created { id } => (
                id,
                format!(
                    "Created [[{}]] ({} characters).",
                    page.slug,
                    page.body.chars().count()
                ),
            ),
            pages::Written::Replaced { id, was_chars } => (
                id,
                format!(
                    "Replaced [[{}]]: it was {was_chars} characters, it is {} now.",
                    page.slug,
                    page.body.chars().count()
                ),
            ),
            pages::Written::Unchanged { id } => {
                (id, format!("[[{}]] is as you wrote it already.", page.slug))
            }
        };
        if let Ok(turn) = SOURCE_TURN.try_with(Clone::clone)
            && let Err(e) = pages::note_source(&ctx.agent_db, &id, &turn).await
        {
            tracing::warn!(slug = page.slug, error = %e, "could not note where a page was written");
        }
        let missing = pages::missing(&ctx.agent_db, &pages::links(page.body))
            .await
            .unwrap_or_default();
        if !missing.is_empty() {
            let names: Vec<String> = missing.iter().map(|s| format!("[[{s}]]")).collect();
            write!(
                out,
                " It links to pages there are none of yet: {}.",
                names.join(", ")
            )
            .ok();
        }
        ToolResult::Ok(out)
    }
}

pub struct PageReadTool;

#[async_trait]
impl Tool for PageReadTool {
    fn name(&self) -> &'static str {
        "page_read"
    }

    fn description(&self) -> &'static str {
        "Read a topic page by its slug: its text, its version (which page_write takes to \
         change it), the pages it links to and those that link to it. The index of pages is \
         in your prompt in your owner's chats; memory_search finds pages there too."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "slug": { "type": "string", "description": "The page's slug, as in [[slug]]." }
            },
            "required": ["slug"]
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        let slug = slug_of(&input);
        let page = match pages::get(&ctx.agent_db, slug).await {
            Ok(Some(page)) => page,
            Ok(None) => {
                return ToolResult::Error(format!(
                    "there is no page [[{slug}]]; memory_search finds pages by their words"
                ));
            }
            Err(e) => return ToolResult::Error(format!("page_read failed: {e}")),
        };
        let links = pages::links(&page.body);
        let missing = pages::missing(&ctx.agent_db, &links)
            .await
            .unwrap_or_default();
        let from = pages::linked_from(&ctx.agent_db, &page.slug)
            .await
            .unwrap_or_default();
        let mut out = format!(
            "# {} [[{}]]\n\n{}\n\nDomain: {}. Version: {} (last written {}{}).\n\n{}\n",
            page.title,
            page.slug,
            page.summary,
            if page.domain.is_empty() {
                "none"
            } else {
                &page.domain
            },
            page.version(),
            page.updated_at.format("%Y-%m-%d"),
            if page.set_by_owner {
                ", by your owner on the dashboard"
            } else {
                ""
            },
            page.body,
        );
        if !links.is_empty() {
            let shown: Vec<String> = links
                .iter()
                .map(|s| {
                    if missing.contains(s) {
                        format!("[[{s}]] (no page yet)")
                    } else {
                        format!("[[{s}]]")
                    }
                })
                .collect();
            write!(out, "\nLinks to: {}.", shown.join(", ")).ok();
        }
        if !from.is_empty() {
            let shown: Vec<String> = from.iter().map(|s| format!("[[{s}]]")).collect();
            write!(out, "\nLinked from: {}.", shown.join(", ")).ok();
        }
        ToolResult::Ok(out)
    }
}

pub struct PageForgetTool;

#[async_trait]
impl Tool for PageForgetTool {
    fn name(&self) -> &'static str {
        "page_forget"
    }

    fn description(&self) -> &'static str {
        "Forget a topic page that is wrong or no longer of use, by its slug; its last \
         version is kept in its history. To change a page, write it with page_write instead."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "slug": { "type": "string", "description": "The page's slug." }
            },
            "required": ["slug"]
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        if !may_change_memory() {
            return ToolResult::Error(crate::lang().of(NOT_THE_OWNER).into());
        }
        let slug = slug_of(&input);
        match pages::forget(&ctx.agent_db, slug).await {
            Ok(true) => ToolResult::Ok(format!("Forgot [[{slug}]].")),
            Ok(false) => ToolResult::Error(format!("there is no page [[{slug}]]")),
            Err(e) => ToolResult::Error(format!("page_forget failed: {e}")),
        }
    }
}

/// Turns `conversation_search` shows before and after the one asked for.
const CONTEXT_TURNS: u32 = 3;
/// Characters of a found turn shown, around the first term it matched.
const EXCERPT_CHARS: usize = 300;
/// Characters of each turn shown around a found one.
const AROUND_CHARS: usize = 1200;

pub struct ConversationSearchTool;

#[async_trait]
impl Tool for ConversationSearchTool {
    fn name(&self) -> &'static str {
        "conversation_search"
    }

    fn description(&self) -> &'static str {
        "Search the earlier chats of the person you are talking to, \
         including turns no longer in the conversation you see, and their \
         titles. A turn is found when it has any word of `query`, those with \
         more of them and rarer ones first, so give the names and distinctive \
         words of what you look for: words such as \"the\", \"where\" or \"在\" and \
         Latin words under three letters (\"IP\", not numbers) are left out when it has others, \
         and a query of nothing else needs every word. A title must have every \
         word. Words of three or more characters match \
         anywhere inside text, so for Chinese or Japanese give a few words \
         rather than a whole sentence. Returns up \
         to 10 turns with their chat title, date and turn id. Pass `turn` \
         (an id from a result) instead to read the turns around it."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Words to look for." },
                "turn": {
                    "type": "string",
                    "description": "A turn id from an earlier result, to read the turns around it."
                }
            }
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        // The chats of the scope the message came from (a dashboard user,
        // a channel sender): other people's chats with this agent stay
        // out of reach.
        let Ok(scope) = super::gateway::CONVERSATION.try_with(Clone::clone) else {
            return ToolResult::Error(
                "conversation_search works only while answering a chat message".into(),
            );
        };
        let current = super::gateway::CHAT.try_with(Clone::clone).ok();
        // In a group, what it finds is read by everyone there: the owner's
        // other chats stay out of it (issue #291).
        let in_group = super::gateway::IN_GROUP
            .try_with(|group| *group)
            .unwrap_or(false);
        let owner = !in_group
            && super::gateway::FROM_OWNER
                .try_with(|owner| *owner)
                .unwrap_or(false);
        if let Some(turn) = input.get("turn").and_then(Value::as_str) {
            return match conversations::around(&ctx.agent_db, &scope, owner, turn, CONTEXT_TURNS)
                .await
            {
                Ok(Some(turns)) => ToolResult::Ok(show_around(&turns, turn, current.as_deref())),
                Ok(None) => ToolResult::Error(format!("no turn {turn:?} in these chats")),
                Err(e) => ToolResult::Error(format!("conversation_search failed: {e}")),
            };
        }
        let query = input
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default();
        // The words looked for: an excerpt is cut around them, not around
        // the little words of the question.
        let (words, _) = conversations::query_terms(query, conversations::Terms::Any);
        let terms: Vec<&str> = words.iter().map(String::as_str).collect();
        if terms.is_empty() {
            return ToolResult::Error("give `query` (words to look for) or `turn`".into());
        }
        let hits = match conversations::search_chats(
            &ctx.agent_db,
            &scope,
            owner,
            query,
            conversations::Terms::Any,
            SEARCH_LIMIT,
        )
        .await
        {
            Ok(hits) => hits,
            Err(e) => return ToolResult::Error(format!("conversation_search failed: {e}")),
        };
        let titled =
            match conversations::chats_titled(&ctx.agent_db, &scope, owner, query, SEARCH_LIMIT)
                .await
            {
                Ok(chats) => chats,
                Err(e) => return ToolResult::Error(format!("conversation_search failed: {e}")),
            };
        if hits.is_empty() && titled.is_empty() {
            return ToolResult::Ok("(no matches)".into());
        }
        let mut out = String::new();
        if !titled.is_empty() {
            out.push_str("Chats titled so:\n");
            for chat in &titled {
                let here = if current.as_deref() == Some(chat.id.as_str()) {
                    " (this chat)"
                } else {
                    ""
                };
                match &chat.first_turn {
                    Some(turn) => writeln!(
                        out,
                        "- chat {:?}{here}, last used {}: it starts at turn {turn}",
                        chat.title,
                        chat.updated_at.get(..10).unwrap_or(&chat.updated_at),
                    ),
                    None => writeln!(out, "- chat {:?}{here}: no messages yet", chat.title),
                }
                .ok();
            }
            if !hits.is_empty() {
                out.push_str("Turns:\n");
            }
        }
        for hit in &hits {
            writeln!(
                out,
                "- [{}] {} in {}{} (turn {}): {}",
                hit.created_at.format("%Y-%m-%d %H:%M"),
                hit.role.as_str(),
                chat_name(hit),
                if current.as_deref() == Some(hit.chat.as_str()) {
                    " (this chat)"
                } else {
                    ""
                },
                hit.id,
                excerpt(&hit.content, &terms, EXCERPT_CHARS),
            )
            .ok();
        }
        ToolResult::Ok(out)
    }
}

fn chat_name(turn: &ChatTurn) -> String {
    if turn.title.is_empty() {
        "an untitled chat".into()
    } else {
        format!("chat {:?}", turn.title)
    }
}

fn show_around(turns: &[ChatTurn], asked: &str, current: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(first) = turns.first() {
        let here = if current == Some(first.chat.as_str()) {
            " (this chat)"
        } else {
            ""
        };
        writeln!(out, "From {}{here}:", chat_name(first)).ok();
    }
    for turn in turns {
        writeln!(
            out,
            "{} [{}] {}: {}",
            if turn.id == asked { ">" } else { "-" },
            turn.created_at.format("%Y-%m-%d %H:%M"),
            turn.role.as_str(),
            truncate(&turn.content, AROUND_CHARS),
        )
        .ok();
    }
    out
}

/// At most `max` characters of `content`, around the first of `terms` it
/// contains (ignoring case).
pub(crate) fn excerpt(content: &str, terms: &[&str], max: usize) -> String {
    let chars: Vec<char> = content.chars().collect();
    if chars.len() <= max {
        return content.to_string();
    }
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let lower: Vec<char> = chars.iter().copied().map(fold).collect();
    let at = terms
        .iter()
        .filter_map(|term| {
            let term: Vec<char> = term.chars().map(fold).collect();
            if term.is_empty() {
                return None;
            }
            lower.windows(term.len()).position(|w| w == term.as_slice())
        })
        .min()
        .unwrap_or(0);
    let start = at.saturating_sub(max / 3).min(chars.len() - max);
    let mut out = String::new();
    if start > 0 {
        out.push('\u{2026}');
    }
    out.extend(&chars[start..start + max]);
    if start + max < chars.len() {
        out.push('\u{2026}');
    }
    out
}

pub struct MemoryForgetTool;

#[async_trait]
impl Tool for MemoryForgetTool {
    fn name(&self) -> &'static str {
        "memory_forget"
    }

    fn description(&self) -> &'static str {
        "Soft-delete a memory entry by key. The row stays in the table \
         (the dashboard still shows it as archived) so the user has an \
         audit trail. Use when the user says 'forget X' or when a fact \
         is clearly stale and contradicted."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "key": { "type": "string" }
            },
            "required": ["key"]
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        if !may_change_memory() {
            return ToolResult::Error(crate::lang().of(NOT_THE_OWNER).into());
        }
        let Some(key) = input.get("key").and_then(Value::as_str) else {
            return ToolResult::Error("missing required field: key".into());
        };
        // What it said, for the dashboard to offer it back.
        let before = memory::get(&ctx.agent_db, key).await.ok().flatten();
        match memory::forget(&ctx.agent_db, key).await {
            Ok(true) => {
                if let Some(entry) = before {
                    note_change(
                        key,
                        Some((
                            entry.id,
                            entry.value,
                            entry.kind,
                            entry.visibility,
                            entry.suggested_public,
                        )),
                        None,
                    );
                }
                ToolResult::Ok(format!("forgot {key:?}"))
            }
            Ok(false) => ToolResult::Ok(format!(
                "no active entry for {key:?} (already archived or never existed)"
            )),
            Err(e) => ToolResult::Error(format!("memory_forget failed: {e}")),
        }
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn only_the_owner_s_turns_change_memory() {
        assert!(!may_change_memory(), "unless the owner's, it may not");
        let refused = super::super::gateway::FROM_OWNER
            .scope(false, async { may_change_memory() })
            .await;
        assert!(!refused);
        let owner = super::super::gateway::FROM_OWNER
            .scope(true, async { may_change_memory() })
            .await;
        assert!(owner);
    }
    use havn_core::Policy;
    use havn_db::agent::connect_in_memory;
    use std::sync::Arc;

    async fn ctx() -> ToolCtx {
        let pool = connect_in_memory().await.expect("agent db");
        let workspace = std::env::temp_dir().join(format!("havn-tools-{}", uuid::Uuid::now_v7()));
        tokio::fs::create_dir_all(&workspace).await.expect("ws");
        ToolCtx {
            workspace_dir: workspace,
            agent_db: pool,
            policy: Arc::new(Policy::default()),
            embedder: None,
        }
    }

    #[tokio::test]
    async fn remember_then_search_roundtrip() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
        let ctx = ctx().await;
        let store = MemoryRememberTool;
        let r = store
            .execute(
                &ctx,
                json!({"key": "user.name", "value": "Ada Lovelace", "kind": "identity", "source": "user_told"}),
            )
            .await;
        assert!(!r.is_error(), "remember: {}", r.text());

        let search = MemorySearchTool;
        let r = search.execute(&ctx, json!({"query": "Ada"})).await;
        assert!(!r.is_error(), "search: {}", r.text());
        let body = r.text();
        assert!(body.contains("user.name"), "{body}");
        assert!(body.contains("Ada Lovelace"), "{body}");
        assert!(body.contains("[identity]"), "kind tag missing: {body}");
                })
            .await;
    }

    #[tokio::test]
    async fn topic_pages_are_written_read_found_and_forgotten() {
        let ctx = ctx().await;
        let kestrel = json!({
            "slug": "kestrel",
            "title": "Kestrel",
            "summary": "Tidewater's shipment API.",
            "domain": "projects",
            "body": "A Go API. Hosting: [[kestrel-hosting]]. Database: [[neon]]."
        });
        // Someone else's conversation: no write.
        let refused = super::super::gateway::FROM_OWNER
            .scope(false, PageWriteTool.execute(&ctx, kestrel.clone()))
            .await;
        assert!(refused.is_error(), "{}", refused.text());
        // The owner, in a private chat of theirs.
        let owner = |tool: &'static dyn Tool, input: Value| {
            let ctx = ctx.clone();
            async move {
                super::super::gateway::FROM_OWNER
                    .scope(
                        true,
                        super::super::gateway::IN_GROUP
                            .scope(false, async move { tool.execute(&ctx, input).await }),
                    )
                    .await
            }
        };
        let saved = owner(&PageWriteTool, kestrel.clone()).await;
        assert!(
            saved.text().starts_with("Created [[kestrel]]"),
            "{}",
            saved.text()
        );
        assert!(
            saved.text().contains("[[kestrel-hosting]], [[neon]]"),
            "{}",
            saved.text()
        );
        // Written again without reading: refused, nothing lost.
        let blind = owner(&PageWriteTool, kestrel.clone()).await;
        assert!(
            blind.is_error() && blind.text().contains("page_read"),
            "{}",
            blind.text()
        );
        let bad = owner(
            &PageWriteTool,
            json!({"slug": "Kestrel Hosting", "title": "t", "summary": "s", "body": "b"}),
        )
        .await;
        assert!(
            bad.is_error() && bad.text().contains("slug"),
            "{}",
            bad.text()
        );
        let hosting = owner(
            &PageWriteTool,
            json!({
                "slug": "kestrel-hosting",
                "title": "Kestrel hosting",
                "summary": "Where Kestrel runs.",
                "body": "Fly.io, Amsterdam. Was Hetzner until 2026-11-20. Part of [[kestrel]]."
            }),
        )
        .await;
        assert!(!hosting.is_error(), "{}", hosting.text());

        let read = PageReadTool
            .execute(&ctx, json!({"slug": "[[kestrel]]"}))
            .await;
        let text = read.text();
        assert!(text.contains("A Go API"), "{text}");
        assert!(text.contains("[[neon]] (no page yet)"), "{text}");
        assert!(text.contains("Linked from: [[kestrel-hosting]]"), "{text}");
        let version = text
            .split("Version: ")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .expect("a version")
            .to_string();
        let mut changed = kestrel.clone();
        changed["body"] = json!("A Go API on Neon. Hosting: [[kestrel-hosting]].");
        changed["version"] = json!(version);
        let replaced = owner(&PageWriteTool, changed.clone()).await;
        assert!(
            replaced.text().starts_with("Replaced [[kestrel]]"),
            "{}",
            replaced.text()
        );
        let late = owner(&PageWriteTool, changed).await;
        assert!(late.is_error(), "the version read is gone: {}", late.text());
        assert!(
            PageReadTool
                .execute(&ctx, json!({"slug": "nowhere"}))
                .await
                .is_error()
        );

        let search = |input: Value| owner(&MemorySearchTool, input);
        let found = search(json!({"query": "where does Kestrel run, Hetzner?"})).await;
        assert!(
            found.text().contains("[[kestrel-hosting]]"),
            "{}",
            found.text()
        );
        let facts_only = search(json!({"query": "Hetzner", "kinds": ["project"]})).await;
        assert!(
            !facts_only.text().contains("[[kestrel-hosting]]"),
            "{}",
            facts_only.text()
        );
        // Not the owner's private chat: no pages through memory_search.
        let elsewhere = MemorySearchTool
            .execute(&ctx, json!({"query": "Hetzner"}))
            .await;
        assert!(
            !elsewhere.text().contains("[[kestrel-hosting]]"),
            "{}",
            elsewhere.text()
        );

        let forgot = owner(&PageForgetTool, json!({"slug": "[[kestrel-hosting]]"})).await;
        assert!(!forgot.is_error(), "{}", forgot.text());
        assert!(
            PageReadTool
                .execute(&ctx, json!({"slug": "kestrel-hosting"}))
                .await
                .is_error()
        );
    }

    #[tokio::test]
    async fn a_fact_saved_in_a_turn_notes_the_turn() {
        use havn_db::agent::conversations::Role;
        let ctx = ctx().await;
        let chat = conversations::heartbeat_chat(&ctx.agent_db, "webchat:1", "notes")
            .await
            .expect("chat");
        let turn = conversations::record_in_chat(&ctx.agent_db, &chat, Role::User, "I'm Ada")
            .await
            .expect("record")
            .expect("turn");
        let remember = |key: &'static str| {
            MemoryRememberTool.execute(
                &ctx,
                json!({"key": key, "value": "Ada", "kind": "identity", "source": "user_told"}),
            )
        };
        let said = super::super::gateway::FROM_OWNER
            .scope(true, SOURCE_TURN.scope(turn.clone(), remember("user.name")))
            .await;
        assert!(!said.is_error(), "{}", said.text());
        let id = memory::get(&ctx.agent_db, "user.name")
            .await
            .expect("get")
            .expect("saved")
            .id;
        assert_eq!(
            memory::sources(&ctx.agent_db, &id).await.expect("sources"),
            [turn]
        );
        // Outside a turn (a summary, the dashboard): no source.
        let unsaid = super::super::gateway::FROM_OWNER
            .scope(true, remember("user.alias"))
            .await;
        assert!(!unsaid.is_error(), "{}", unsaid.text());
        let id = memory::get(&ctx.agent_db, "user.alias")
            .await
            .expect("get")
            .expect("saved")
            .id;
        assert!(
            memory::sources(&ctx.agent_db, &id)
                .await
                .expect("sources")
                .is_empty()
        );
        // A turn gone meanwhile (its chat deleted): the fact is kept.
        let gone = super::super::gateway::FROM_OWNER
            .scope(
                true,
                SOURCE_TURN.scope("no-such-turn".to_string(), remember("user.nick")),
            )
            .await;
        assert!(!gone.is_error(), "{}", gone.text());
        let id = memory::get(&ctx.agent_db, "user.nick")
            .await
            .expect("get")
            .expect("kept")
            .id;
        assert!(
            memory::sources(&ctx.agent_db, &id)
                .await
                .expect("sources")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn remember_rejects_missing_kind() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                let ctx = ctx().await;
                let store = MemoryRememberTool;
                let r = store.execute(&ctx, json!({"key": "k", "value": "v"})).await;
                assert!(r.is_error(), "{}", r.text());
                assert!(r.text().contains("kind"));
            })
            .await;
    }

    #[tokio::test]
    async fn remember_truncates_oversize_value_with_marker() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                // Audit-found: rejecting an oversize value forces the agent to
                // re-call with a smaller value, wasting a turn. Truncation +
                // explicit marker is gentler — the important prefix gets
                // stored, and the LLM is told it happened.
                let ctx = ctx().await;
                let store = MemoryRememberTool;
                let big = "x".repeat(8192);
                let r = store
                    .execute(
                        &ctx,
                        json!({"key": "k", "value": big, "kind": "preference"}),
                    )
                    .await;
                assert!(!r.is_error(), "should accept oversized: {}", r.text());
                assert!(
                    r.text().contains("truncated"),
                    "result should mention truncation: {}",
                    r.text()
                );
                // The stored value should be capped and end with the sentinel.
                let pool = &ctx.agent_db;
                let row = havn_db::agent::memory::get(pool, "k")
                    .await
                    .expect("get")
                    .expect("some");
                assert!(row.value.len() <= 4096);
                assert!(
                    row.value
                        .ends_with("(truncated to fit memory entry size cap)")
                );
            })
            .await;
    }

    #[tokio::test]
    async fn search_filters_by_kind() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                let ctx = ctx().await;
                let store = MemoryRememberTool;
                store
                    .execute(
                        &ctx,
                        json!({"key": "p", "value": "user prefers vim", "kind": "preference"}),
                    )
                    .await;
                store
                    .execute(
                        &ctx,
                        json!({"key": "e", "value": "user shipped a release", "kind": "event"}),
                    )
                    .await;
                let search = MemorySearchTool;
                let r = search
                    .execute(&ctx, json!({"query": "user", "kinds": ["preference"]}))
                    .await;
                assert!(!r.is_error());
                let body = r.text();
                assert!(body.contains("[preference]"), "{body}");
                assert!(!body.contains("[event]"), "{body}");
            })
            .await;
    }

    #[tokio::test]
    async fn forget_soft_deletes_then_search_excludes() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                let ctx = ctx().await;
                let store = MemoryRememberTool;
                store
                    .execute(
                        &ctx,
                        json!({"key": "k1", "value": "secret", "kind": "preference"}),
                    )
                    .await;
                let forget = MemoryForgetTool;
                let r = forget.execute(&ctx, json!({"key": "k1"})).await;
                assert!(!r.is_error(), "{}", r.text());

                let search = MemorySearchTool;
                let r = search.execute(&ctx, json!({"query": "secret"})).await;
                assert_eq!(r.text(), "(no matches)");
            })
            .await;
    }

    #[tokio::test]
    async fn forget_idempotent_on_unknown_key() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                let ctx = ctx().await;
                let forget = MemoryForgetTool;
                let r = forget.execute(&ctx, json!({"key": "never-existed"})).await;
                assert!(!r.is_error());
                assert!(r.text().contains("no active entry"));
            })
            .await;
    }

    #[tokio::test]
    async fn search_no_matches_returns_friendly_message() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                let ctx = ctx().await;
                let search = MemorySearchTool;
                let r = search
                    .execute(&ctx, json!({"query": "nothing matches this"}))
                    .await;
                assert!(!r.is_error());
                assert_eq!(r.text(), "(no matches)");
            })
            .await;
    }

    const CHAT_A: &str = "00000000-0000-4000-8000-00000000000a";
    const CHAT_B: &str = "00000000-0000-4000-8000-00000000000b";

    async fn chat_turn(
        ctx: &ToolCtx,
        scope: &str,
        chat: &str,
        role: conversations::Role,
        text: &str,
    ) -> String {
        conversations::chat_for(&ctx.agent_db, scope, Some(chat), text)
            .await
            .expect("chat");
        conversations::record_in_chat(&ctx.agent_db, chat, role, text)
            .await
            .expect("record")
            .expect("chat")
    }

    async fn search_as(ctx: &ToolCtx, scope: &str, chat: &str, input: Value) -> ToolResult {
        crate::tools::gateway::CONVERSATION
            .scope(
                scope.to_string(),
                crate::tools::gateway::CHAT
                    .scope(chat.to_string(), ConversationSearchTool.execute(ctx, input)),
            )
            .await
    }

    #[tokio::test]
    async fn conversation_search_finds_this_persons_earlier_chats_only() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                use conversations::Role;
                let ctx = ctx().await;
                let asked =
                    chat_turn(&ctx, "alice", CHAT_A, Role::User, "我们下周去京都旅行").await;
                chat_turn(
                    &ctx,
                    "alice",
                    CHAT_A,
                    Role::Assistant,
                    "好的，京都的红叶季很美",
                )
                .await;
                chat_turn(&ctx, "bob", CHAT_B, Role::User, "京都的预算是多少").await;

                let r = search_as(&ctx, "alice", "elsewhere", json!({"query": "京都"})).await;
                assert!(!r.is_error(), "{}", r.text());
                assert!(r.text().contains("下周去京都旅行"), "{}", r.text());
                assert!(r.text().contains("红叶季"), "{}", r.text());
                assert!(
                    !r.text().contains("预算"),
                    "another person's chat: {}",
                    r.text()
                );
                assert!(
                    r.text().contains(&format!("(turn {asked})")),
                    "{}",
                    r.text()
                );

                let r = search_as(&ctx, "alice", CHAT_A, json!({"turn": asked})).await;
                assert!(r.text().contains("(this chat)"), "{}", r.text());
                assert!(r.text().contains("> ["), "{}", r.text());
                assert!(r.text().contains("红叶季"), "{}", r.text());
                let r = search_as(&ctx, "bob", CHAT_B, json!({"turn": asked})).await;
                assert!(r.is_error(), "{}", r.text());

                let r = ConversationSearchTool
                    .execute(&ctx, json!({"query": "京都"}))
                    .await;
                assert!(r.is_error(), "outside a chat: {}", r.text());
            })
            .await;
    }

    #[tokio::test]
    async fn the_owner_s_search_in_a_group_keeps_to_that_group() {
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                use conversations::Role;
                let ctx = ctx().await;
                let private =
                    chat_turn(&ctx, "dm", CHAT_A, Role::User, "我的体检报告在抽屉里").await;
                conversations::note_owner_scope(&ctx.agent_db, "dm")
                    .await
                    .expect("note");
                conversations::note_owner_scope(&ctx.agent_db, "web")
                    .await
                    .expect("note");
                chat_turn(&ctx, "group", CHAT_B, Role::User, "体检报告什么时候出").await;

                // From another chat of theirs, the owner finds their own.
                let r = search_as(&ctx, "web", "elsewhere", json!({"query": "体检报告"})).await;
                assert!(r.text().contains("抽屉"), "{}", r.text());

                let in_group = |input: Value| {
                    super::super::gateway::IN_GROUP
                        .scope(true, search_as(&ctx, "group", CHAT_B, input))
                };
                let r = in_group(json!({"query": "体检报告"})).await;
                assert!(
                    r.text().contains("什么时候出"),
                    "the group's own: {}",
                    r.text()
                );
                assert!(
                    !r.text().contains("抽屉"),
                    "a private chat, in a group: {}",
                    r.text()
                );
                let r = in_group(json!({"turn": private})).await;
                assert!(r.is_error(), "{}", r.text());
            })
            .await;
    }

    #[tokio::test]
    async fn a_value_over_the_cap_is_cut_by_bytes() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                let ctx = ctx().await;
                let new = |value| NewEntry {
                    key: "k",
                    value,
                    kind: Kind::Preference,
                    source: Source::UserTold,
                    ttl_days: None,
                    visibility: havn_db::agent::memory::VisibilityRule::Keep,
                };
                // 1500 three-byte characters: 4500 bytes, over the cap.
                let long = "字".repeat(1500);
                let (_, cut, _) = save(false, &ctx, new(&long)).await.expect("save");
                assert!(cut);
                let row = memory::get(&ctx.agent_db, "k")
                    .await
                    .expect("get")
                    .expect("row");
                assert!(row.value.len() <= MAX_VALUE_BYTES, "{}", row.value.len());
                assert!(row.value.ends_with("size cap)"));
                // 1300 of them fit: kept whole, without a marker.
                let fits = "字".repeat(1300);
                let (_, cut, _) = save(true, &ctx, new(&fits)).await.expect("save");
                assert!(!cut);
                let row = memory::get(&ctx.agent_db, "k")
                    .await
                    .expect("get")
                    .expect("row");
                assert_eq!(row.value, fits);
                assert_eq!(row.ttl_days, None);
            })
            .await;
    }

    #[tokio::test]
    async fn a_turn_notes_its_net_change_to_each_key() {
        // Writes are the owner's turns' (issue #218).
        super::super::gateway::FROM_OWNER
            .scope(true, async {
                let ctx = ctx().await;
                let noted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let remember = |key: &'static str, value: &'static str| {
                    let ctx = &ctx;
                    async move {
                        MemoryRememberTool
                            .execute(
                                ctx,
                                json!({"key": key, "value": value, "kind": "preference"}),
                            )
                            .await
                    }
                };
                // Before the turn: an entry the turn repeats, and one it replaces.
                remember("user.name", "Ana").await;
                remember("pref.editor", "vim").await;
                let vim = memory::get(&ctx.agent_db, "pref.editor")
                    .await
                    .unwrap()
                    .unwrap()
                    .id;
                MEMORY_CHANGES
                    .scope(std::sync::Arc::clone(&noted), async {
                        remember("user.name", "Ana").await;
                        remember("pref.editor", "emacs").await;
                        remember("pref.editor", "helix").await;
                        remember("pref.font", "Iosevka").await;
                        MemoryForgetTool
                            .execute(&ctx, json!({"key": "pref.font"}))
                            .await;
                        remember("pref.theme", "dark").await;
                        MemoryForgetTool
                            .execute(&ctx, json!({"key": "pref.theme"}))
                            .await;
                        MemoryForgetTool
                            .execute(&ctx, json!({"key": "user.name"}))
                            .await;
                    })
                    .await;
                let shown = changes(std::mem::take(&mut *noted.lock().unwrap()));
                let by_key = |k: &str| shown.iter().find(|c| c.key == k).cloned();
                let editor = by_key("pref.editor").expect("editor");
                assert_eq!(editor.action, havn_proto::MemoryAction::Saved);
                assert_eq!(editor.value, "helix");
                assert_eq!(editor.before.as_deref(), Some(vim.as_str()));
                let name = by_key("user.name").expect("name");
                assert_eq!(name.action, havn_proto::MemoryAction::Forgot);
                assert_eq!(name.value, "Ana");
                assert!(name.after.is_none());
                assert!(
                    by_key("pref.font").is_none(),
                    "saved then forgotten: {shown:?}"
                );
                assert!(
                    by_key("pref.theme").is_none(),
                    "saved then forgotten: {shown:?}"
                );
                assert_eq!(shown.len(), 2, "{shown:?}");
                assert!(remember("..", "x").await.is_error());
            })
            .await;
    }

    /// Run `run` as the owner: in a private chat of theirs (`Some(false)`),
    /// in a group (`Some(true)`), or outside a chat turn (`None`: the
    /// heartbeat, a scheduled task).
    async fn as_owner<T>(group: Option<bool>, run: impl std::future::Future<Output = T>) -> T {
        match group {
            Some(group) => {
                super::super::gateway::FROM_OWNER
                    .scope(true, super::super::gateway::IN_GROUP.scope(group, run))
                    .await
            }
            None => super::super::gateway::FROM_OWNER.scope(true, run).await,
        }
    }

    async fn suggest(ctx: &ToolCtx, key: &str, value: &str) -> ToolResult {
        MemoryRememberTool
            .execute(
                ctx,
                json!({"key": key, "value": value, "kind": "identity", "suggest_public": true}),
            )
            .await
    }

    async fn entry_of(ctx: &ToolCtx, key: &str) -> memory::Entry {
        memory::get(&ctx.agent_db, key)
            .await
            .expect("get")
            .expect("row")
    }

    #[tokio::test]
    async fn the_agent_only_suggests_a_fact_be_public_and_only_in_the_owner_s_own_private_chat() {
        let ctx = ctx().await;
        let noted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let r = as_owner(
            Some(false),
            MEMORY_CHANGES.scope(
                std::sync::Arc::clone(&noted),
                suggest(&ctx, "user.name", "Ada"),
            ),
        )
        .await;
        assert!(
            r.text().contains("private, suggested public"),
            "{}",
            r.text()
        );
        let name = entry_of(&ctx, "user.name").await;
        assert_eq!(name.visibility, Visibility::Private);
        assert!(name.suggested_public);
        let shown = changes(std::mem::take(&mut *noted.lock().unwrap()));
        assert_eq!(shown[0].visibility.as_deref(), Some("private"));
        assert!(shown[0].suggested_public);

        // Elsewhere the suggestion is not taken.
        for (key, group) in [("user.city", Some(true)), ("user.team", None)] {
            let r = as_owner(group, suggest(&ctx, key, "x")).await;
            assert!(
                r.text().contains("only in your owner's own private chats"),
                "{}",
                r.text()
            );
            let entry = entry_of(&ctx, key).await;
            assert_eq!(entry.visibility, Visibility::Private);
            assert!(!entry.suggested_public);
        }
    }

    #[tokio::test]
    async fn a_public_fact_the_agent_changes_goes_back_to_private_until_approved() {
        let ctx = ctx().await;
        as_owner(Some(false), suggest(&ctx, "user.name", "Ada")).await;
        // The owner approves it.
        memory::set_visibility(&ctx.agent_db, "user.name", None, Visibility::Public)
            .await
            .expect("set")
            .expect("found");
        assert!(!entry_of(&ctx, "user.name").await.suggested_public);

        // Repeated as it is, anywhere: still public.
        let r = as_owner(Some(true), suggest(&ctx, "user.name", "Ada")).await;
        assert!(r.text().ends_with("as identity, public"), "{}", r.text());
        assert_eq!(
            entry_of(&ctx, "user.name").await.visibility,
            Visibility::Public
        );

        // Changed by the agent, even without a suggestion: private, and
        // suggested so the owner sees the new text to approve.
        as_owner(
            None,
            MemoryRememberTool.execute(
                &ctx,
                json!({"key": "user.name", "value": "Ada Lovelace", "kind": "identity"}),
            ),
        )
        .await;
        let changed = entry_of(&ctx, "user.name").await;
        assert_eq!(changed.value, "Ada Lovelace");
        assert_eq!(changed.visibility, Visibility::Private);
        assert!(changed.suggested_public);
    }

    #[test]
    fn a_long_value_is_noted_cut_and_said_to_be() {
        let noted = |value: String| Noted {
            key: "k".into(),
            before: None,
            after: Some((
                "row".into(),
                value,
                Kind::Identity,
                Visibility::Private,
                true,
            )),
        };
        let long = "字".repeat(havn_proto::MAX_MEMORY_CHANGE_CHARS + 1);
        let shown = changes(vec![noted(long), noted("short".into())]);
        assert!(shown[0].value_cut);
        assert_eq!(
            shown[0].value.chars().count(),
            havn_proto::MAX_MEMORY_CHANGE_CHARS
        );
        assert!(!shown[1].value_cut);
    }

    #[test]
    fn an_excerpt_is_cut_around_the_first_match() {
        let text = format!("{}Needle here{}", "a".repeat(500), "b".repeat(500));
        let cut = excerpt(&text, &["needle"], 30);
        assert!(
            cut.starts_with('\u{2026}') && cut.ends_with('\u{2026}'),
            "{cut}"
        );
        assert!(cut.contains("Needle here"), "{cut}");
        assert_eq!(excerpt("short", &["x"], 30), "short");
    }
}
