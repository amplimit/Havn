//! `skill_manage` tool — agent-driven skill creation / edit / removal
//! (spec §9.3, Phase 2).
//!
//! From the user's seat: when an agent figures out a non-trivial way to
//! do something — an effective git workflow, a code-review rubric the
//! user keeps reinforcing — it can package it as a skill so the *next*
//! time you ask, the workflow is already in the prompt instead of the
//! agent reinventing it. Skills are markdown files in
//! `workspace/skills/<name>/SKILL.md`; they round-trip through the
//! existing parser ([`crate::skills`]) so anything the agent creates is
//! also editable by hand.
//!
//! Gated by `policy.permissions.can_install_skills` at registry build
//! time, mirroring `can_use_shell` / `can_access_network`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use tokio::fs;
use tracing::{info, warn};

use crate::skills::{self, Found, LoadedSkill, MAX_BODY_BYTES, SkillSource, parse_skill, yaml};
use havn_db::agent::skills_index;

use super::{Tool, ToolCtx, ToolResult};

pub struct SkillManageTool;

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Action {
    /// Create a brand-new skill. Fails if `<name>` already exists.
    Create {
        name: String,
        description: String,
        /// Markdown body, ≤ 100 KB (spec §9.3).
        body: String,
        #[serde(default)]
        version: Option<String>,
        #[serde(default)]
        triggers: Vec<String>,
    },
    /// Replace an existing skill's content. Fails if `<name>` doesn't exist.
    Update {
        name: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        version: Option<String>,
        #[serde(default)]
        triggers: Option<Vec<String>>,
    },
    /// Remove a skill. Idempotent on missing names.
    Delete { name: String },
    /// List all workspace-created skills (name + description).
    List,
    /// Mark a skill as pinned. Pinned skills are immune to the
    /// curator (spec §9.5) — use when a skill is load-bearing and you
    /// don't want auto-archive or LLM consolidation to touch it.
    Pin { name: String },
    /// Reverse `pin`; the skill becomes curator-eligible again.
    Unpin { name: String },
}

#[async_trait]
impl Tool for SkillManageTool {
    fn name(&self) -> &'static str {
        "skill_manage"
    }

    fn description(&self) -> &'static str {
        "Create / update / delete / list workspace skills. Use when you've \
         worked out a non-trivial procedure that's likely to come up again \
         (a code-review checklist the user keeps reinforcing, a git workflow \
         that succeeded, a multi-step debugging method). Skills are markdown \
         files under workspace/skills/; the user can also edit them by hand. \
         Confirm with the user before creating or deleting unless the user \
         clearly asked you to."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["create", "update", "delete", "list", "pin", "unpin"],
                    "description": "Which action to perform. pin/unpin protect a skill from the curator (spec §9.5)."
                },
                "name": {
                    "type": "string",
                    "description": "kebab-case skill name (e.g. 'code-review'). Required for create/update/delete."
                },
                "description": {
                    "type": "string",
                    "description": "One-liner shown in the index. Required for create."
                },
                "body": {
                    "type": "string",
                    "description": "Markdown body, ≤ 100 KB. Required for create."
                },
                "version": { "type": "string" },
                "triggers": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Optional retrieval hints (keywords)."
                }
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, ctx: &ToolCtx, input: Value) -> ToolResult {
        let parsed: Action = match serde_json::from_value(input) {
            Ok(a) => a,
            Err(e) => return ToolResult::Error(format!("invalid skill_manage input: {e}")),
        };
        match parsed {
            Action::Create {
                name,
                description,
                body,
                version,
                triggers,
            } => {
                create(
                    ctx,
                    &name,
                    &description,
                    &body,
                    version.as_deref(),
                    &triggers,
                )
                .await
            }
            Action::Update {
                name,
                description,
                body,
                version,
                triggers,
            } => {
                update(
                    ctx,
                    &name,
                    description.as_deref(),
                    body.as_deref(),
                    version.as_deref(),
                    triggers.as_deref(),
                )
                .await
            }
            Action::Delete { name } => delete(ctx, &name).await,
            Action::List => list(ctx).await,
            Action::Pin { name } => set_pinned(ctx, &name, true).await,
            Action::Unpin { name } => set_pinned(ctx, &name, false).await,
        }
    }
}

async fn set_pinned(ctx: &ToolCtx, name: &str, pinned: bool) -> ToolResult {
    let skills = match skills::load_workspace(&ctx.workspace_dir).await {
        Ok(skills) => skills,
        Err(e) => return ToolResult::Error(format!("reading the skills: {e}")),
    };
    let (dir, skill) = match skills.find(name) {
        Found::In(dir, skill) => (dir, skill),
        Found::Other(other) => return ToolResult::Error(holds_another(name, other)),
        Found::Shared => return ToolResult::Error(given(name)),
        Found::Unusable(why) => {
            return ToolResult::Error(format!("`skills/{name}/` cannot be used: {why}"));
        }
        Found::Nowhere => return ToolResult::Error(format!("skill {name:?} not found")),
    };
    // One put there this turn is not indexed yet.
    if let Err(e) = skills.index(&ctx.agent_db, dir, skill).await {
        return ToolResult::Error(format!("indexing {name:?} failed: {e}"));
    }
    match skills_index::set_pinned(&ctx.agent_db, name, pinned).await {
        Ok(true) => ToolResult::Ok(format!(
            "{} skill {name:?}",
            if pinned { "pinned" } else { "unpinned" }
        )),
        Ok(false) => ToolResult::Error(format!("skill {name:?} not found in index")),
        Err(e) => ToolResult::Error(format!("set_pinned failed: {e}")),
    }
}

/// Reject any name that isn't safe to use as a directory component.
/// kebab-case lowercase + digits + hyphens + underscores only — same
/// shape the bundled skills use, also keeps the agent from constructing
/// path-traversal payloads via prompt injection.
fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("name must be non-empty".into());
    }
    if name.len() > 64 {
        return Err("name must be ≤ 64 characters".into());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err("name must be kebab-case: lowercase letters, digits, '-' or '_' only".into());
    }
    Ok(())
}

fn holds_another(dir: &str, name: &str) -> String {
    format!("`skills/{dir}/` holds the skill {name:?}; give that name")
}

fn given(name: &str) -> String {
    format!("skill {name:?} is the administrator's, for every agent, and cannot be changed")
}

fn skill_dir(workspace: &Path, name: &str) -> PathBuf {
    workspace.join("skills").join(name)
}

fn skill_path(workspace: &Path, name: &str) -> PathBuf {
    skill_dir(workspace, name).join("SKILL.md")
}

fn render_skill_md(
    name: &str,
    description: &str,
    body: &str,
    version: Option<&str>,
    triggers: &[String],
) -> String {
    let mut out = String::with_capacity(256 + body.len());
    out.push_str("---\n");
    out.push_str(&format!("name: {}\n", yaml(name)));
    out.push_str(&format!("description: {}\n", yaml(description)));
    if let Some(v) = version {
        // Quoted: `1.10` is not the number 1.1.
        out.push_str(&format!("version: {}\n", Value::from(v)));
    }
    if !triggers.is_empty() {
        out.push_str("triggers: [");
        for (i, t) in triggers.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push_str(&yaml(t));
        }
        out.push_str("]\n");
    }
    out.push_str("metadata:\n");
    out.push_str("  havn:\n");
    out.push_str("    source: agent_created\n");
    out.push_str("---\n\n");
    out.push_str(body.trim_end());
    out.push('\n');
    out
}

/// The skill `content` reads back as, when that is the one meant.
fn read_back(
    content: &str,
    name: &str,
    description: &str,
    version: Option<&str>,
    triggers: &[String],
) -> Result<LoadedSkill, String> {
    let read = parse_skill(content, SkillSource::Workspace)
        .map_err(|e| format!("the skill would not read back: {e}"))?;
    if read.name == name
        && read.description == description
        && read.version.as_deref() == version
        && read.triggers == triggers
    {
        Ok(read)
    } else {
        Err("the skill would not read back as given; use plainer text in its fields".into())
    }
}

async fn create(
    ctx: &ToolCtx,
    name: &str,
    description: &str,
    body: &str,
    version: Option<&str>,
    triggers: &[String],
) -> ToolResult {
    if let Err(e) = validate_name(name) {
        return ToolResult::Error(e);
    }
    if description.trim().is_empty() {
        return ToolResult::Error("description must be non-empty".into());
    }
    if body.trim().is_empty() {
        return ToolResult::Error("body must be non-empty".into());
    }
    if body.len() > MAX_BODY_BYTES {
        return ToolResult::Error(format!(
            "body exceeds {MAX_BODY_BYTES} byte cap (got {})",
            body.len()
        ));
    }

    let skills = match skills::load_workspace(&ctx.workspace_dir).await {
        Ok(skills) => skills,
        Err(e) => return ToolResult::Error(format!("reading the skills: {e}")),
    };
    match skills.find(name) {
        Found::Nowhere => {}
        Found::In(..) => {
            return ToolResult::Error(format!(
                "skill {name:?} already exists; use update to modify"
            ));
        }
        Found::Shared => {
            return ToolResult::Error(format!("{}; choose another name", given(name)));
        }
        Found::Other(other) => {
            return ToolResult::Error(format!(
                "`skills/{name}/` holds the skill {other:?} already; choose another name"
            ));
        }
        Found::Unusable(why) => {
            return ToolResult::Error(format!(
                "`skills/{name}/` already exists and cannot be used ({why}); fix its \
                 SKILL.md or delete it first"
            ));
        }
    }
    let content = render_skill_md(name, description, body, version, triggers);
    let skill = match read_back(&content, name, description, version, triggers) {
        Ok(skill) => skill,
        Err(e) => return ToolResult::Error(e),
    };
    if let Some(why) = skills.refuse(&skill) {
        return ToolResult::Error(format!("skill {name:?} would not be used: {why}"));
    }
    let dir = skill_dir(&ctx.workspace_dir, name);
    let path = skill_path(&ctx.workspace_dir, name);
    if let Err(e) = fs::create_dir_all(&dir).await {
        return ToolResult::Error(format!("creating skill dir: {e}"));
    }
    if let Err(e) = fs::write(&path, &content).await {
        return ToolResult::Error(format!("writing SKILL.md: {e}"));
    }
    if let Err(e) = skills.index(&ctx.agent_db, name, &skill).await {
        warn!(name, error = %e, "skill written but FTS index update failed");
    }
    info!(name, "skill created");
    ToolResult::Ok(format!(
        "created skill {name:?}. It will be retrievable on the next user turn."
    ))
}

async fn update(
    ctx: &ToolCtx,
    name: &str,
    description: Option<&str>,
    body: Option<&str>,
    version: Option<&str>,
    triggers: Option<&[String]>,
) -> ToolResult {
    if description.is_some_and(|d| d.trim().is_empty()) {
        return ToolResult::Error("description must be non-empty".into());
    }
    let skills = match skills::load_workspace(&ctx.workspace_dir).await {
        Ok(skills) => skills,
        Err(e) => return ToolResult::Error(format!("reading the skills: {e}")),
    };
    let (dir, parsed) = match skills.find(name) {
        Found::In(dir, skill) => (dir, skill.clone()),
        Found::Unusable(why) => {
            return ToolResult::Error(format!("existing SKILL.md is malformed: {why}"));
        }
        Found::Other(other) => return ToolResult::Error(holds_another(name, other)),
        Found::Shared => return ToolResult::Error(given(name)),
        Found::Nowhere => {
            return ToolResult::Error(format!("skill {name:?} does not exist"));
        }
    };
    let path = skill_path(&ctx.workspace_dir, dir);
    let new_description = description.unwrap_or(&parsed.description);
    let new_body = body.unwrap_or(&parsed.body);
    let new_version = version.map(str::to_string).or(parsed.version);
    let new_triggers: Vec<String> = triggers.map(<[String]>::to_vec).unwrap_or(parsed.triggers);
    if new_body.len() > MAX_BODY_BYTES {
        return ToolResult::Error(format!(
            "body exceeds {MAX_BODY_BYTES} byte cap (got {})",
            new_body.len()
        ));
    }
    let content = render_skill_md(
        name,
        new_description,
        new_body,
        new_version.as_deref(),
        &new_triggers,
    );
    let skill = match read_back(
        &content,
        name,
        new_description,
        new_version.as_deref(),
        &new_triggers,
    ) {
        Ok(skill) => skill,
        Err(e) => return ToolResult::Error(e),
    };
    if let Some(why) = skills.refuse(&skill) {
        return ToolResult::Error(format!("skill {name:?} would not be used: {why}"));
    }
    if let Err(e) = fs::write(&path, &content).await {
        return ToolResult::Error(format!("writing SKILL.md: {e}"));
    }
    if let Err(e) = skills.index(&ctx.agent_db, dir, &skill).await {
        warn!(name, error = %e, "skill updated but FTS index update failed");
    }
    info!(name, "skill updated");
    ToolResult::Ok(format!("updated skill {name:?}"))
}

async fn delete(ctx: &ToolCtx, name: &str) -> ToolResult {
    let skills = match skills::load_workspace(&ctx.workspace_dir).await {
        Ok(skills) => skills,
        Err(e) => return ToolResult::Error(format!("reading the skills: {e}")),
    };
    // By what the files say now: a directory may hold another skill than
    // the index last found there.
    let dir = match skills.find(name) {
        Found::In(dir, _) => Some(dir),
        Found::Unusable(_) => Some(name),
        // One of its own by this name, which that hides, may go.
        Found::Shared if skills.problems.iter().any(|p| p.dir == name) => Some(name),
        Found::Shared => return ToolResult::Error(given(name)),
        Found::Other(other) => return ToolResult::Error(holds_another(name, other)),
        Found::Nowhere => {
            // Broken since the index had it, in a directory of another name.
            if let Ok(Some(dir)) = skills_index::dir_of(&ctx.agent_db, name).await
                && let Found::Unusable(why) = skills.find(&dir)
            {
                return ToolResult::Error(format!(
                    "`skills/{dir}/`, where {name:?} was, cannot be used ({why}); to delete \
                     it, give the name {dir:?}"
                ));
            }
            None
        }
    };
    if let Some(dir) = dir
        && let Err(e) = fs::remove_dir_all(skill_dir(&ctx.workspace_dir, dir)).await
    {
        return ToolResult::Error(format!("removing skill dir: {e}"));
    }
    let removed = if matches!(skills.find(name), Found::Shared) {
        Ok(false)
    } else {
        skills_index::remove(&ctx.agent_db, name).await
    };
    let indexed = match removed {
        Ok(indexed) => indexed,
        Err(e) => {
            warn!(name, error = %e, "skill files removed but FTS index entry remains");
            false
        }
    };
    if dir.is_none() && !indexed {
        return ToolResult::Ok(format!("skill {name:?} did not exist (no-op)"));
    }
    info!(name, "skill deleted");
    ToolResult::Ok(format!("deleted skill {name:?}"))
}

async fn list(ctx: &ToolCtx) -> ToolResult {
    let skills = match skills::load_workspace(&ctx.workspace_dir).await {
        Ok(s) => s,
        Err(e) => return ToolResult::Error(format!("listing workspace skills: {e}")),
    };
    if skills.installed.is_empty() && skills.problems.is_empty() && skills.shared.is_empty() {
        return ToolResult::Ok("(no workspace skills installed)".into());
    }
    use std::fmt::Write as _;
    let mut out = String::from("# Workspace skills\n\n");
    for s in skills.installed.values() {
        let _ = writeln!(out, "- `{}`: {}", s.name, s.description);
    }
    for s in skills.shared.values() {
        let _ = writeln!(
            out,
            "- `{}` (the administrator's, for every agent): {}",
            s.name, s.description
        );
    }
    for p in &skills.problems {
        let _ = writeln!(out, "- `skills/{}/` cannot be used: {}", p.dir, p.error);
    }
    ToolResult::Ok(out)
}

/// Index the SKILL.md just written in `skills/<dir>/`, for the rest of the
/// turn; the next look at the workspace finds the same.
pub(crate) async fn reindex_one(
    pool: &SqlitePool,
    dir: &str,
    content: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let parsed = parse_skill(content, SkillSource::Workspace)?;
    skills_index::put(pool, parsed.installed(dir)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use havn_core::Policy;
    use havn_db::agent::connect_in_memory;
    use std::sync::Arc;
    use uuid::Uuid;

    async fn ctx() -> ToolCtx {
        let pool = connect_in_memory().await.expect("agent db");
        let workspace = std::env::temp_dir().join(format!("havn-skill-{}", Uuid::now_v7()));
        fs::create_dir_all(&workspace).await.expect("ws");
        ToolCtx {
            workspace_dir: workspace,
            agent_db: pool,
            policy: Arc::new(Policy::default()),
        }
    }

    #[test]
    fn validate_name_rejects_traversal() {
        assert!(validate_name("../etc").is_err());
        assert!(validate_name("a/b").is_err());
        assert!(validate_name("with space").is_err());
        assert!(validate_name("UPPER").is_err());
        assert!(validate_name("").is_err());
        assert!(validate_name("good-name").is_ok());
        assert!(validate_name("good_name_2").is_ok());
    }

    #[tokio::test]
    async fn create_then_list() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let r = tool
            .execute(
                &ctx,
                json!({
                    "action": "create",
                    "name": "my-flow",
                    "description": "a way of doing things",
                    "body": "# Title\n\nbody contents"
                }),
            )
            .await;
        assert!(!r.is_error(), "{}", r.text());

        let r = tool.execute(&ctx, json!({"action": "list"})).await;
        assert!(!r.is_error());
        assert!(r.text().contains("my-flow"), "{}", r.text());
    }

    #[tokio::test]
    async fn create_rejects_duplicate() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let payload = json!({
            "action": "create",
            "name": "dup",
            "description": "d",
            "body": "b"
        });
        let _r = tool.execute(&ctx, payload.clone()).await;
        let r = tool.execute(&ctx, payload).await;
        assert!(r.is_error());
        assert!(r.text().contains("already exists"));
    }

    #[tokio::test]
    async fn update_preserves_unchanged_fields() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        tool.execute(
            &ctx,
            json!({
                "action": "create",
                "name": "u",
                "description": "orig desc",
                "body": "orig body",
                "triggers": ["a", "b"]
            }),
        )
        .await;
        let r = tool
            .execute(
                &ctx,
                json!({"action": "update", "name": "u", "body": "new body"}),
            )
            .await;
        assert!(!r.is_error(), "{}", r.text());
        let path = ctx.workspace_dir.join("skills/u/SKILL.md");
        let after = fs::read_to_string(path).await.expect("read");
        assert!(after.contains("orig desc"), "description preserved");
        assert!(after.contains("new body"), "body updated");
        assert!(after.contains("triggers: [a, b]"), "triggers preserved");
    }

    #[tokio::test]
    async fn a_skill_in_a_directory_of_another_name_is_updated_and_deleted_there() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let dir = ctx.workspace_dir.join("skills/elsewhere");
        fs::create_dir_all(&dir).await.expect("dir");
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: tea\ndescription: brewing\n---\nBoil it.",
        )
        .await
        .expect("write");
        skills::Library::default()
            .refresh(&ctx.workspace_dir, &ctx.agent_db)
            .await
            .expect("refresh");
        let r = tool
            .execute(
                &ctx,
                json!({"action": "update", "name": "tea", "description": "Tea: how"}),
            )
            .await;
        assert!(!r.is_error(), "{}", r.text());
        let after = fs::read_to_string(dir.join("SKILL.md"))
            .await
            .expect("read");
        let after = parse_skill(&after, SkillSource::Workspace).expect("parse");
        assert_eq!(after.description, "Tea: how");
        let r = tool
            .execute(&ctx, json!({"action": "delete", "name": "tea"}))
            .await;
        assert!(!r.is_error(), "{}", r.text());
        assert!(!dir.exists());
        let left = skills_index::list_all_active(&ctx.agent_db, 9)
            .await
            .expect("list");
        assert!(left.is_empty());
    }

    #[tokio::test]
    async fn a_directory_that_holds_another_skill_now_is_left_alone() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let write = |dir: &str, name: &str| {
            let dir = ctx.workspace_dir.join("skills").join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            let text = format!("---\nname: {name}\ndescription: d\n---\nbody of {name}");
            std::fs::write(dir.join("SKILL.md"), text).unwrap();
            dir
        };
        let library = skills::Library::default();
        let brew = write("brew", "tea");
        library
            .refresh(&ctx.workspace_dir, &ctx.agent_db)
            .await
            .expect("refresh");
        write("brew", "puer");
        let cup = write("cup", "mug");
        for (action, name) in [
            ("delete", "tea"),
            ("update", "tea"),
            ("delete", "cup"),
            ("update", "cup"),
            ("create", "cup"),
            ("create", "puer"),
        ] {
            let input = json!({"action": action, "name": name, "description": "x", "body": "y"});
            let r = tool.execute(&ctx, input).await;
            assert!(
                (action, name) == ("delete", "tea") || r.is_error(),
                "{action} {name}"
            );
            let kept = |dir: &Path| std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
            assert!(kept(&brew).contains("body of puer"), "{action} {name}");
            assert!(kept(&cup).contains("body of mug"), "{action} {name}");
        }
        // One put there this turn can be pinned and deleted by its name.
        for action in ["pin", "delete"] {
            let r = tool
                .execute(&ctx, json!({"action": action, "name": "puer"}))
                .await;
            assert!(!r.is_error(), "{action}: {}", r.text());
        }
        assert!(!brew.exists());
    }

    #[tokio::test]
    async fn a_skill_of_any_name_is_managed_by_it_and_keeps_its_pin_when_renamed() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let dir = ctx.workspace_dir.join("skills/code-review");
        std::fs::create_dir_all(&dir).unwrap();
        let write = |text: &str| std::fs::write(dir.join("SKILL.md"), text).unwrap();
        write("---\nname: Code Review\ndescription: d\n---\nbody");
        let run = |input: Value| tool.execute(&ctx, input);
        for action in ["update", "delete", "pin"] {
            let r = run(json!({"action": action, "name": "code-review", "body": "x"})).await;
            assert!(r.is_error() && r.text().contains("Code Review"), "{action}");
        }
        let r = run(json!({"action": "pin", "name": "Code Review"})).await;
        assert!(!r.is_error(), "{}", r.text());
        let r = run(json!({"action": "update", "name": "Code Review", "body": "new"})).await;
        assert!(!r.is_error(), "{}", r.text());

        // Renamed and changed within one turn, before the next look.
        write("---\nname: review\ndescription: d\n---\nbody");
        let r = run(json!({"action": "update", "name": "review", "body": "newer"})).await;
        assert!(!r.is_error(), "{}", r.text());
        let rows = skills_index::list_all_active(&ctx.agent_db, 9)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].pinned && rows[0].name == "review", "{rows:?}");

        // Broken: not said to be deleted while its files stay.
        write("broken");
        let r = run(json!({"action": "delete", "name": "review"})).await;
        assert!(
            r.is_error() && r.text().contains("code-review"),
            "{}",
            r.text()
        );
        let r = run(json!({"action": "delete", "name": "code-review"})).await;
        assert!(!r.is_error(), "{}", r.text());
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn what_would_not_read_back_is_not_written() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let create = |name: &str, description: &str| json!({"action": "create", "name": name, "description": description, "body": "b"});
        for (name, description) in [("null", "Fix: it"), ("-", "odd \u{9b}"), ("1-0", "yes")] {
            let r = tool.execute(&ctx, create(name, description)).await;
            assert!(!r.is_error(), "{name}: {}", r.text());
        }
        let skills = skills::load_workspace(&ctx.workspace_dir).await.unwrap();
        assert_eq!(skills.installed.len(), 3, "{:?}", skills.problems);
        let r = tool
            .execute(
                &ctx,
                json!({"action": "update", "name": "null", "description": " "}),
            )
            .await;
        assert!(r.is_error());
        let skills = skills::load_workspace(&ctx.workspace_dir).await.unwrap();
        assert_eq!(skills.installed.len(), 3);
    }

    #[tokio::test]
    async fn delete_is_idempotent() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let r = tool
            .execute(&ctx, json!({"action": "delete", "name": "never-existed"}))
            .await;
        assert!(!r.is_error(), "{}", r.text());
        assert!(r.text().contains("no-op"));
    }

    #[tokio::test]
    async fn pin_then_unpin_round_trip() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        // Have to create the skill first so it's indexed.
        tool.execute(
            &ctx,
            json!({
                "action": "create",
                "name": "load-bearing",
                "description": "d",
                "body": "b"
            }),
        )
        .await;

        let r = tool
            .execute(&ctx, json!({"action": "pin", "name": "load-bearing"}))
            .await;
        assert!(!r.is_error(), "pin: {}", r.text());
        assert!(r.text().contains("pinned"));

        let r = tool
            .execute(&ctx, json!({"action": "unpin", "name": "load-bearing"}))
            .await;
        assert!(!r.is_error(), "unpin: {}", r.text());
        assert!(r.text().contains("unpinned"));
    }

    #[tokio::test]
    async fn pin_unknown_skill_errors() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let r = tool
            .execute(&ctx, json!({"action": "pin", "name": "nope"}))
            .await;
        assert!(r.is_error());
        assert!(r.text().contains("not found"));
    }

    #[tokio::test]
    async fn body_size_cap_enforced() {
        let ctx = ctx().await;
        let tool = SkillManageTool;
        let big = "x".repeat(MAX_BODY_BYTES + 1);
        let r = tool
            .execute(
                &ctx,
                json!({"action": "create", "name": "big", "description": "d", "body": big}),
            )
            .await;
        assert!(r.is_error());
        assert!(r.text().contains("byte cap"));
    }
}
