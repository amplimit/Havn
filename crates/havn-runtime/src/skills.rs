//! Skill loader, indexer, and retriever (spec §9.3).
//!
//! ## File format
//!
//! Each skill is a directory with at least `SKILL.md` — YAML frontmatter
//! followed by a markdown body. Required fields are `name` and
//! `description`; everything else is optional. Vendor-specific metadata
//! goes under `metadata.<vendor>` so files round-trip cleanly between
//! havn, `OpenClaw`, and Hermes.
//!
//! ```text
//! ---
//! name: code-review
//! description: Reviews diffs against a quality rubric.
//! version: 1.0.0
//! user-invocable: true
//! triggers: [review, PR, diff]
//! metadata:
//!   havn: { tags: [engineering] }
//!   openclaw: { requires: { bins: [git] } }
//!   hermes: { tags: [code, qa] }
//! ---
//!
//! # Body — markdown, ≤ 100 KB
//! ```
//!
//! ## Loading
//!
//! Two sources: `<workspace>/skills/<dir>/SKILL.md`, put there by hand or by
//! the agent, with [`crate::tools::skill_manage`] or without; and those the
//! gateway's operator gives every agent, in a directory of the gateway's
//! that agents only read ([`share`], issue #447), which come first where two
//! have one name. [`Library`] looks before each turn whether any changed,
//! and reads them again when one did, so a skill works from the next message
//! on (issue #440). Those the operator's [`Rules`] keep out are not used,
//! whoever put them there.
//!
//! Earlier drafts shipped a bundled set of demo skills compiled into
//! the runtime via `include_dir!`. Removed in v0.6 (spec §9.3): they
//! were placeholder content nobody used in production, and "what skills
//! should every agent have" turns out to be a deeply project-specific
//! question. Operators write their own SKILL.md or let the agent
//! create them via `skill_manage`.
//!
//! Loaded skills are written to the per-agent `skills_index` table
//! (spec §5.2 layer 3) which has FTS5 mirror `skills_fts` for retrieval.
//!
//! ## Retrieval
//!
//! At each user turn, [`relevant_for`] runs an FTS5 query over
//! name/description/body and returns the top-K matches. The runtime
//! prepends their bodies to the system prompt for *that* LLM call only —
//! the frozen-prompt invariant (spec §9.4) is unaffected.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use havn_db::agent::skills_index::{self, CuratableSkill, Installed, SkillProblem, Source};
use sqlx::SqlitePool;
use thiserror::Error;
use tracing::{debug, warn};

pub use havn_core::skill::{MAX_BODY_BYTES, yaml};
use havn_core::skill::{MAX_FILE_BYTES, MAX_RULES_BYTES, NotASkill, RULES_FILE, Rules};

/// Where the skills for every agent are; unset when the gateway gives none.
static SHARED: OnceLock<PathBuf> = OnceLock::new();

/// Use the skills in `dir`, and the rules there, from now on.
pub fn share(dir: PathBuf) {
    let _ = SHARED.set(dir);
}

fn shared() -> Option<&'static Path> {
    SHARED.get().map(PathBuf::as_path)
}

/// Top-K skills retrieved per user turn. Tuned tight so context overhead
/// stays bounded.
pub const RELEVANT_LIMIT: u32 = 3;

/// Skill source. v0.6 has only `Workspace` — bundled skills were cut.
/// `skills_index` has those for every agent as `'bundled'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillSource {
    Workspace,
    /// Given to every agent.
    Shared,
}

/// Parsed skill (one `SKILL.md`).
///
/// Several fields (`version`, `user_invocable`, `triggers`, `source`) round-trip
/// through the parser but are not yet plumbed into runtime behaviour — they
/// will drive the dashboard's skill manager and the Phase 2 `skill_manage`
/// tool. Allowing `dead_code` on the struct rather than dropping the fields
/// keeps the on-disk format stable.
#[allow(
    dead_code,
    reason = "fields surface to dashboard / skill_manage in the next vertical"
)]
#[derive(Debug, Clone)]
pub struct LoadedSkill {
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub user_invocable: bool,
    pub triggers: Vec<String>,
    pub source: SkillSource,
    pub body: String,
    /// What [`Rules`] tell it by.
    pub hash: String,
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SkillError {
    #[error(transparent)]
    NotASkill(#[from] NotASkill),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("db: {0}")]
    Db(#[from] havn_db::DbError),
    #[error("sqlx: {0}")]
    Sqlx(#[from] sqlx::Error),
}

/// Parse a SKILL.md into a `LoadedSkill`.
pub fn parse_skill(content: &str, source: SkillSource) -> Result<LoadedSkill, SkillError> {
    let skill = havn_core::skill::parse(content)?;
    Ok(LoadedSkill {
        name: skill.name,
        description: skill.description,
        version: skill.version,
        user_invocable: skill.user_invocable,
        triggers: skill.triggers,
        source,
        body: skill.body,
        hash: havn_core::skill::hash(content.as_bytes()),
    })
}

/// What tells a SKILL.md from the one read before, without reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    /// Its inode and change time, which a copy that keeps the
    /// modification time does not have.
    #[cfg(unix)]
    inode: (u64, i64, i64),
}

impl Stamp {
    fn of(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            inode: (meta.ino(), meta.ctime(), meta.ctime_nsec()),
        }
    }
}

/// The skills of a workspace, by directory, and those that cannot be used.
#[derive(Debug, Default)]
pub struct Skills {
    pub installed: BTreeMap<String, LoadedSkill>,
    /// Those given to every agent, by directory there.
    pub shared: BTreeMap<String, LoadedSkill>,
    pub problems: Vec<SkillProblem>,
    /// Directories whose file could not be read, though it may be the next
    /// time.
    unread: Vec<String>,
    shared_unread: Vec<String>,
    rules: RulesRead,
}

/// The operator's rules, or why they cannot be read: no skill of the
/// agent's own is used then.
#[derive(Debug, Default)]
enum RulesRead {
    #[default]
    None,
    Read(Rules),
    Unread {
        why: String,
        /// They may be read the next time though nothing changed.
        again: bool,
    },
}

/// Where skill `name` of a workspace is.
#[derive(Debug)]
pub enum Found<'a> {
    In(&'a str, &'a LoadedSkill),
    /// It is given to every agent, and not this one's to change.
    Shared,
    /// `skills/<name>/` holds one that cannot be used, for this reason.
    Unusable(&'a str),
    /// `skills/<name>/` holds the skill of this name instead.
    Other(&'a str),
    Nowhere,
}

impl Skills {
    /// Index `skill`, in directory `dir`, as one of these.
    pub async fn index(
        &self,
        pool: &SqlitePool,
        dir: &str,
        skill: &LoadedSkill,
    ) -> Result<(), havn_db::DbError> {
        let all: Vec<Installed<'_>> = self
            .installed
            .iter()
            .map(|(dir, skill)| skill.installed(dir))
            .collect();
        let mut db = pool.acquire().await?;
        skills_index::put_among(&mut db, skill.installed(dir), &all).await?;
        Ok(())
    }

    pub fn find(&self, name: &str) -> Found<'_> {
        if let Some((dir, skill)) = self.installed.iter().find(|(_, s)| s.name == name) {
            Found::In(dir, skill)
        } else if self.shared.values().any(|s| s.name == name) {
            Found::Shared
        } else if let Some(p) = self.problems.iter().find(|p| p.dir == name) {
            Found::Unusable(&p.error)
        } else if let Some(skill) = self.installed.get(name) {
            Found::Other(&skill.name)
        } else {
            Found::Nowhere
        }
    }

    /// Why the operator does not let `skill` be used.
    pub fn refuse(&self, skill: &LoadedSkill) -> Option<String> {
        let shared = skill.source == SkillSource::Shared;
        match &self.rules {
            RulesRead::None => None,
            RulesRead::Read(rules) => rules.refuse(&skill.name, &skill.hash, shared),
            RulesRead::Unread { why, .. } => (!shared).then(|| {
                format!(
                    "the administrator's list of skills cannot be read, so it is not used: {why}"
                )
            }),
        }
    }
}

/// Characters of a problem told: a parser may quote the whole file.
const MAX_PROBLEM_CHARS: usize = 300;

fn problem(dir: &str, error: impl std::fmt::Display) -> SkillProblem {
    let error = error.to_string();
    let error = match error.char_indices().nth(MAX_PROBLEM_CHARS) {
        Some((at, _)) => format!("{}…", &error[..at]),
        None => error,
    };
    SkillProblem {
        dir: dir.into(),
        error,
    }
}

/// What `skills/` holds, told without reading the skills.
#[derive(Debug, Default, PartialEq, Eq)]
struct Look {
    /// The directories with a SKILL.md.
    stamps: BTreeMap<String, Stamp>,
    /// Those whose SKILL.md cannot be got at.
    problems: Vec<SkillProblem>,
    /// The same of those for every agent, and of the rules.
    shared: BTreeMap<String, Stamp>,
    rules: RulesSeen,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum RulesSeen {
    #[default]
    None,
    There(Stamp),
    /// They are to be there, and cannot be got at.
    Unseen(String),
}

/// Look at `<workspace>/skills/`, and at what is `shared`: each by itself, so
/// that one that cannot be looked at (the agent can see to that for its own)
/// does not keep what changed in another from being seen.
fn look(workspace: &Path, shared: Option<&Path>) -> Look {
    let mut found = look_in(workspace).unwrap_or_else(|e| Look {
        problems: vec![problem("", format!("skills/ cannot be looked at: {e}"))],
        ..Look::default()
    });
    let Some(shared) = shared else {
        return found;
    };
    match look_in(shared) {
        Ok(given) => {
            for p in &given.problems {
                debug!(dir = %p.dir, error = %p.error, "a skill for every agent cannot be used");
            }
            found.shared = given.stamps;
        }
        Err(e) => warn!(error = %e, "the skills for every agent cannot be looked at"),
    }
    found.rules = match std::fs::symlink_metadata(shared.join(RULES_FILE)) {
        Ok(meta) if meta.is_file() => RulesSeen::There(Stamp::of(&meta)),
        Ok(_) => RulesSeen::Unseen(format!("{RULES_FILE} is not a file itself")),
        // None, where they would be.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && shared.is_dir() => RulesSeen::None,
        Err(e) => RulesSeen::Unseen(format!("{}: {e}", shared.display())),
    };
    found
}

/// Look at `<root>/skills/`; nothing when there is none.
fn look_in(root: &Path) -> std::io::Result<Look> {
    let mut found = Look::default();
    let entries = match std::fs::read_dir(root.join("skills")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(found),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        // A name that is not text cannot be told to the agent.
        let (Ok(kind), Ok(dir)) = (entry.file_type(), entry.file_name().into_string()) else {
            continue;
        };
        if !kind.is_dir() && !kind.is_symlink() {
            continue;
        }
        match std::fs::metadata(entry.path().join("SKILL.md")) {
            Ok(_) if kind.is_symlink() => found.problems.push(problem(
                &dir,
                "it is a link; put the skill's directory itself here",
            )),
            Ok(meta) => {
                found.stamps.insert(dir, Stamp::of(&meta));
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(e) => found.problems.push(problem(&dir, e)),
        }
    }
    found.problems.sort_by(|a, b| a.dir.cmp(&b.dir));
    Ok(found)
}

/// Why a SKILL.md is of no use.
enum Unusable {
    /// It could not be read now.
    Unread(std::io::Error),
    /// What it holds is not a skill.
    NotASkill(String),
}

impl From<std::io::Error> for Unusable {
    fn from(e: std::io::Error) -> Self {
        Self::Unread(e)
    }
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unread(e) => write!(f, "SKILL.md could not be read: {e}"),
            Self::NotASkill(why) => f.write_str(why),
        }
    }
}

/// The SKILL.md at `path`, parsed; or why it cannot be used. Never waits on
/// what is not a file (a FIFO the agent made).
fn read_skill(path: &Path, source: SkillSource) -> Result<LoadedSkill, Unusable> {
    let bytes = read_file(path, MAX_FILE_BYTES)?;
    let content = String::from_utf8(bytes)
        .map_err(|_| Unusable::NotASkill("SKILL.md is not UTF-8 text".into()))?;
    parse_skill(&content, source).map_err(|e| Unusable::NotASkill(e.to_string()))
}

fn read_file(path: &Path, most: u64) -> Result<Vec<u8>, Unusable> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Unusable::NotASkill(format!("{name} is not a file")));
    }
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(Unusable::NotASkill(format!("{name} is over {most} bytes")));
    }
    Ok(bytes)
}

/// The rules in `shared`.
fn read_rules(shared: &Path) -> RulesRead {
    let unread = |why: String, again: bool| {
        warn!(error = %why, "the list of skills kept out cannot be read");
        RulesRead::Unread {
            why: problem("", why).error,
            again,
        }
    };
    let bytes = match read_file(&shared.join(RULES_FILE), MAX_RULES_BYTES) {
        Ok(bytes) => bytes,
        Err(Unusable::Unread(e)) => return unread(format!("{RULES_FILE}: {e}"), true),
        Err(Unusable::NotASkill(why)) => return unread(why, false),
    };
    let read = String::from_utf8(bytes)
        .map_err(|e| e.to_string())
        .and_then(|text| Rules::parse(&text));
    match read {
        Ok(rules) => RulesRead::Read(rules),
        Err(why) => unread(why, false),
    }
}

/// Read the skills `look` found. Of two with one name, the one for every
/// agent is used, else the one in the directory of that name, else the
/// first.
fn read_all(workspace: &Path, shared: Option<&Path>, look: &Look) -> Skills {
    let mut skills = Skills {
        problems: look.problems.clone(),
        ..Skills::default()
    };
    skills.rules = match (&look.rules, shared) {
        (RulesSeen::There(_), Some(shared)) => read_rules(shared),
        (RulesSeen::Unseen(why), _) => RulesRead::Unread {
            why: why.clone(),
            again: false,
        },
        _ => RulesRead::None,
    };
    for dir in look.shared.keys() {
        // Only what is shared has any.
        let Some(root) = shared else { break };
        let path = root.join("skills").join(dir).join("SKILL.md");
        match read_skill(&path, SkillSource::Shared) {
            Ok(skill) => {
                if let Some(why) = skills.refuse(&skill) {
                    debug!(%dir, %why, "a skill for every agent is not used");
                } else if !skills.shared.values().any(|s| s.name == skill.name) {
                    skills.shared.insert(dir.clone(), skill);
                }
            }
            Err(why) => {
                warn!(%dir, error = %why, "a skill for every agent cannot be used");
                if matches!(why, Unusable::Unread(_)) {
                    skills.shared_unread.push(dir.clone());
                }
            }
        }
    }
    let mut by_name: BTreeMap<String, String> = BTreeMap::new();
    for dir in look.stamps.keys() {
        let path = workspace.join("skills").join(dir).join("SKILL.md");
        let skill = match read_skill(&path, SkillSource::Workspace) {
            Ok(skill) => skill,
            Err(why) => {
                if matches!(why, Unusable::Unread(_)) {
                    skills.unread.push(dir.clone());
                }
                skills.problems.push(problem(dir, why));
                continue;
            }
        };
        if let Some(why) = skills.refuse(&skill) {
            skills.problems.push(problem(dir, why));
            continue;
        }
        if skills.shared.values().any(|s| s.name == skill.name) {
            skills.problems.push(problem(
                dir,
                "the administrator gives every agent a skill of this name, which is used instead",
            ));
            continue;
        }
        let other = by_name.get(&skill.name).cloned();
        let (kept, left) = match other {
            Some(other) if *dir != skill.name => (other, dir.clone()),
            other => {
                by_name.insert(skill.name.clone(), dir.clone());
                skills.installed.insert(dir.clone(), skill);
                let Some(other) = other else { continue };
                skills.installed.remove(&other);
                (dir.clone(), other)
            }
        };
        skills.problems.push(problem(
            &left,
            format!("the skill in `skills/{kept}/` has the same name"),
        ));
    }
    skills
}

/// Every skill of `workspace`, and those for every agent, read now.
pub async fn load_workspace(workspace: &Path) -> Result<Skills, SkillError> {
    let workspace = workspace.to_path_buf();
    let read = tokio::task::spawn_blocking(move || {
        let found = look(&workspace, shared());
        read_all(&workspace, shared(), &found)
    });
    Ok(read.await.map_err(std::io::Error::other)?)
}

/// The skills of the agent's workspace as they were last read.
#[derive(Debug, Default)]
pub struct Library {
    read: tokio::sync::Mutex<Read>,
}

#[derive(Debug, Default)]
struct Read {
    /// What was there then; `None` until read once.
    look: Option<Arc<Look>>,
    problems: Vec<SkillProblem>,
}

impl Library {
    /// Have the index (its FTS mirror follows) say what `skills/` and the
    /// skills for every agent hold now, when anything there changed since
    /// the last look; the skills that cannot be used. A skill's uses and pin
    /// are kept, which is what makes the curator's "unused for 90 days" mean
    /// something.
    pub async fn refresh(
        &self,
        workspace: &Path,
        pool: &SqlitePool,
    ) -> Result<Vec<SkillProblem>, SkillError> {
        self.refresh_with(workspace, shared(), pool).await
    }

    async fn refresh_with(
        &self,
        workspace: &Path,
        shared: Option<&Path>,
        pool: &SqlitePool,
    ) -> Result<Vec<SkillProblem>, SkillError> {
        let mut last = self.read.lock().await;
        let root = workspace.to_path_buf();
        let shared = shared.map(Path::to_path_buf);
        let before = last.look.clone();
        let looked = tokio::task::spawn_blocking(move || {
            // Looked at before they are read: one changed in between
            // differs at the next look.
            let mut now = look(&root, shared.as_deref());
            if before.as_deref() == Some(&now) {
                return None;
            }
            let skills = read_all(&root, shared.as_deref(), &now);
            // One that could not be read differs too, and is read again.
            for dir in &skills.unread {
                now.stamps.remove(dir);
            }
            for dir in &skills.shared_unread {
                now.shared.remove(dir);
            }
            if matches!(skills.rules, RulesRead::Unread { again: true, .. }) {
                now.rules = RulesSeen::Unseen(String::new());
            }
            Some((now, skills))
        });
        let Some((now, skills)) = looked.await.map_err(std::io::Error::other)? else {
            return Ok(last.problems.clone());
        };
        let installed: Vec<Installed<'_>> = skills
            .shared
            .iter()
            .chain(&skills.installed)
            .map(|(dir, skill)| skill.installed(dir))
            .collect();
        skills_index::sync(pool, &installed, &skills.problems).await?;
        for p in &skills.problems {
            if !last.problems.contains(p) {
                warn!(dir = %p.dir, error = %p.error, "a skill cannot be used");
            }
        }
        debug!(
            skills = installed.len(),
            unusable = skills.problems.len(),
            "skills indexed"
        );
        last.look = Some(Arc::new(now));
        last.problems = skills.problems;
        Ok(last.problems.clone())
    }

    /// Retire `skill`: move its directory to
    /// `<workspace>/.archive/<dir>-<time>/`, and archive it in the index. Not
    /// while the skills are being read, which would take it for one put
    /// back; nor when what is in its directory is no longer what it was.
    pub async fn archive(
        &self,
        workspace: &Path,
        pool: &SqlitePool,
        skill: &CuratableSkill,
    ) -> Result<(), SkillError> {
        let _last = self.read.lock().await;
        let workspace = workspace.to_path_buf();
        let wanted = skill.clone();
        let moved = tokio::task::spawn_blocking(move || {
            let dir = wanted.dir.as_deref().unwrap_or(&wanted.name);
            let from = workspace.join("skills").join(dir);
            let now = match read_skill(&from.join("SKILL.md"), SkillSource::Workspace) {
                Ok(now) => now,
                Err(why) => return Err(std::io::Error::other(why.to_string())),
            };
            if (&now.name, &now.description, &now.body)
                != (&wanted.name, &wanted.description, &wanted.body)
            {
                return Err(std::io::Error::other("it was changed meanwhile"));
            }
            let archive = workspace.join(".archive");
            std::fs::create_dir_all(&archive)?;
            let time = chrono::Utc::now().format("%Y%m%dT%H%M%S");
            std::fs::rename(from, archive.join(format!("{dir}-{time}")))
        });
        moved.await.map_err(std::io::Error::other)??;
        skills_index::archive(pool, &skill.name).await?;
        Ok(())
    }
}

impl LoadedSkill {
    /// The skill as the index takes it, in directory `dir` of `skills/`.
    pub fn installed<'a>(&'a self, dir: &'a str) -> Installed<'a> {
        Installed {
            source: match self.source {
                SkillSource::Workspace => Source::Workspace,
                SkillSource::Shared => Source::Bundled,
            },
            dir,
            name: &self.name,
            description: &self.description,
            body: &self.body,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RetrievedSkill {
    pub name: String,
    pub description: String,
    pub body: String,
    /// Its directory under the workspace's `skills/`.
    pub dir: Option<String>,
    /// Where its files are when it is one for every agent.
    pub shared: Option<PathBuf>,
}

/// How many of the top-K returned rows get their `use_count` /
/// `last_used_at` bumped by [`relevant_for`]. Mirrors memory's
/// recall-tracking design — only the strongest hits count as "this
/// skill was actually load-bearing" so the curator's aging check
/// doesn't get confused by long-tail FTS noise.
const USE_BUMP_TOP_K: usize = 3;

/// Top-K skills relevant to `user_text`. Returns empty vec when no match
/// (or when the index is empty). Active rows only — archived skills are
/// invisible to retrieval so the agent can't unintentionally lean on
/// stale workflows.
///
/// As a side effect, the top [`USE_BUMP_TOP_K`] rows have `use_count`
/// incremented and `last_used_at` set to now. The curator (§9.5) reads
/// these columns to decide what's safe to archive.
pub async fn relevant_for(
    pool: &SqlitePool,
    user_text: &str,
    limit: u32,
) -> Result<Vec<RetrievedSkill>, SkillError> {
    if user_text.trim().is_empty() {
        return Ok(Vec::new());
    }

    let found = match havn_db::agent::skills_index::search(pool, user_text, limit).await {
        Ok(r) => r,
        Err(e) => {
            warn!(error = %e, "skills search failed");
            return Ok(Vec::new());
        }
    };
    let top: Vec<String> = found
        .iter()
        .take(USE_BUMP_TOP_K)
        .map(|s| s.id.clone())
        .collect();
    if let Err(e) = havn_db::agent::skills_index::bump_use_for(pool, &top).await {
        warn!(error = %e, "skills: bump_use_for failed");
    }
    Ok(found
        .into_iter()
        .map(|s| {
            let shared = (s.source == Source::Bundled)
                .then(|| Some(shared()?.join("skills").join(s.dir.as_deref()?)))
                .flatten();
            RetrievedSkill {
                name: s.name,
                description: s.description,
                body: s.body,
                dir: s.dir.filter(|_| s.source == Source::Workspace),
                shared,
            }
        })
        .collect())
}

/// Render top-K skills as a markdown section ready to append to a system
/// prompt. Returns `None` when no skills matched (caller should send the
/// system prompt unchanged).
pub fn render_for_prompt(skills: &[RetrievedSkill]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let mut out = String::from(
        crate::lang().pick("## Skills available right now\n\n", "## 现在可用的技能\n\n"),
    );
    for skill in skills {
        writeln!(out, "### {}\n\n_{}_\n", skill.name, skill.description).ok();
        if let Some(dir) = &skill.shared {
            let dir = dir.display();
            writeln!(
                out,
                "{}\n",
                crate::lang().pick(
                    format!(
                        "Its files are in `{dir}/`, for every agent to read and not to change."
                    ),
                    format!("它的文件在 `{dir}/` 里，供所有 agent 读取，不能改动。"),
                )
            )
            .ok();
        }
        // The files it names are there, wherever the agent's commands run.
        if let Some(dir) = &skill.dir {
            writeln!(
                out,
                "{}\n",
                crate::lang().pick(
                    format!("Its files are in `skills/{dir}/` of your workspace."),
                    format!("它的文件在你工作区的 `skills/{dir}/` 里。"),
                )
            )
            .ok();
        }
        writeln!(out, "{}\n", skill.body).ok();
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use havn_db::agent::connect_in_memory;

    fn skill(name: &str, description: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}")
    }

    async fn index_into(skills: &[LoadedSkill], pool: &SqlitePool) -> havn_db::Result<()> {
        for skill in skills {
            skills_index::put(pool, skill.installed(&skill.name)).await?;
        }
        Ok(())
    }

    fn write(workspace: &Path, dir: &str, content: &str) {
        let dir = workspace.join("skills").join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), content).unwrap();
    }

    async fn matching(pool: &SqlitePool, text: &str) -> Vec<String> {
        relevant_for(pool, text, 3)
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.body)
            .collect()
    }

    #[tokio::test]
    async fn a_skill_works_as_its_files_come_change_and_go() {
        let ws = tempfile::tempdir().unwrap();
        let pool = connect_in_memory().await.unwrap();
        let library = Library::default();
        let look = || library.refresh(ws.path(), &pool);
        assert!(look().await.unwrap().is_empty(), "no skills/ yet");

        write(
            ws.path(),
            "brew",
            &skill("tea", "brewing oolong", "Boil it."),
        );
        assert!(matching(&pool, "oolong").await.is_empty());
        look().await.unwrap();
        assert_eq!(matching(&pool, "oolong").await, ["Boil it."]);
        assert!(skills_index::set_pinned(&pool, "tea", true).await.unwrap());

        // Changed, then broken, then gone, then back: its uses and pin stay.
        write(
            ws.path(),
            "brew",
            &skill("tea", "brewing oolong", "Steep it."),
        );
        look().await.unwrap();
        assert_eq!(matching(&pool, "oolong").await, ["Steep it."]);
        write(ws.path(), "brew", "no front matter");
        let problems = look().await.unwrap();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].dir, "brew");
        assert!(problems[0].error.contains("frontmatter"), "{problems:?}");
        assert_eq!(look().await.unwrap(), problems, "still said");
        assert!(matching(&pool, "oolong").await.is_empty());
        std::fs::remove_dir_all(ws.path().join("skills")).unwrap();
        assert!(look().await.unwrap().is_empty());
        assert!(matching(&pool, "oolong").await.is_empty());
        assert!(
            skills_index::list_all_active(&pool, 9)
                .await
                .unwrap()
                .is_empty()
        );
        write(
            ws.path(),
            "brew",
            &skill("tea", "brewing oolong", "Pour it."),
        );
        look().await.unwrap();
        assert_eq!(matching(&pool, "oolong").await, ["Pour it."]);
        let rows = skills_index::list_all_active(&pool, 9).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].pinned);
        assert_eq!(rows[0].use_count, 3);
        assert_eq!(rows[0].dir.as_deref(), Some("brew"));
    }

    #[tokio::test]
    async fn a_skill_renamed_in_its_directory_keeps_its_uses_and_pin() {
        let ws = tempfile::tempdir().unwrap();
        let pool = connect_in_memory().await.unwrap();
        let library = Library::default();
        write(
            ws.path(),
            "brew",
            &skill("tea", "brewing oolong", "Boil it."),
        );
        write(ws.path(), "pour", &skill("cup", "pouring", "Pour it."));
        library.refresh(ws.path(), &pool).await.unwrap();
        skills_index::set_pinned(&pool, "tea", true).await.unwrap();
        write(
            ws.path(),
            "brew",
            &skill("puer", "brewing oolong", "Boil it."),
        );
        library.refresh(ws.path(), &pool).await.unwrap();
        let rows = skills_index::list_all_active(&pool, 9).await.unwrap();
        let told: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.pinned)).collect();
        assert_eq!(told, [("cup", false), ("puer", true)]);
        // Two that take each other's names are told apart by them.
        write(ws.path(), "brew", &skill("cup", "pouring", "Pour it."));
        write(
            ws.path(),
            "pour",
            &skill("puer", "brewing oolong", "Boil it."),
        );
        library.refresh(ws.path(), &pool).await.unwrap();
        let rows = skills_index::list_all_active(&pool, 9).await.unwrap();
        let told: Vec<_> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.pinned, r.dir.as_deref()))
            .collect();
        assert_eq!(
            told,
            [("cup", false, Some("brew")), ("puer", true, Some("pour"))]
        );
    }

    #[tokio::test]
    async fn a_skill_put_back_or_changed_counts_as_new_to_the_curator() {
        let ws = tempfile::tempdir().unwrap();
        let pool = connect_in_memory().await.unwrap();
        let library = Library::default();
        let age = || async {
            sqlx::query("UPDATE skills_index SET installed_at = '2020-01-01T00:00:00.000Z'")
                .execute(&pool)
                .await
                .unwrap();
        };
        let idle = || async {
            let rows = skills_index::list_all_active(&pool, 9).await.unwrap();
            (chrono::Utc::now() - rows[0].idle_since().unwrap()).num_days()
        };
        write(ws.path(), "tea", &skill("tea", "brewing", "Boil it."));
        library.refresh(ws.path(), &pool).await.unwrap();
        age().await;
        // Written again as it was: as old as it is.
        write(ws.path(), "tea", &skill("tea", "brewing", "Boil it."));
        library.refresh(ws.path(), &pool).await.unwrap();
        assert!(idle().await > 90);
        write(ws.path(), "tea", &skill("tea", "brewing", "Steep it."));
        library.refresh(ws.path(), &pool).await.unwrap();
        assert!(idle().await < 1);
        age().await;
        std::fs::remove_dir_all(ws.path().join("skills/tea")).unwrap();
        library.refresh(ws.path(), &pool).await.unwrap();
        write(ws.path(), "tea", &skill("tea", "brewing", "Steep it."));
        library.refresh(ws.path(), &pool).await.unwrap();
        assert!(idle().await < 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_skill_that_could_not_be_read_once_is_read_again() {
        use std::os::unix::fs::PermissionsExt as _;
        let ws = tempfile::tempdir().unwrap();
        let pool = connect_in_memory().await.unwrap();
        let library = Library::default();
        write(
            ws.path(),
            "tea",
            &skill("tea", "brewing oolong", "Boil it."),
        );
        let found = look(ws.path(), None);
        // As when the process is out of descriptors: it is there, and not
        // read.
        let file = ws.path().join("skills/tea/SKILL.md");
        let aside = ws.path().join("aside");
        std::fs::rename(&file, &aside).unwrap();
        let skills = read_all(ws.path(), None, &found);
        assert_eq!(skills.unread, ["tea"]);
        std::fs::rename(&aside, &file).unwrap();
        library.refresh(ws.path(), &pool).await.unwrap();
        assert_eq!(matching(&pool, "oolong").await, ["Boil it."]);

        // What cannot be got at is told, and a link is.
        let link = ws.path().join("skills/linked");
        std::os::unix::fs::symlink(ws.path().join("skills/tea"), link).unwrap();
        write(ws.path(), "shut", &skill("shut", "d", "b"));
        let shut = ws.path().join("skills/shut");
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
        let problems = library.refresh(ws.path(), &pool).await.unwrap();
        // Root enters it all the same.
        let root = std::fs::metadata(shut.join("SKILL.md")).is_ok();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
        let dirs: Vec<_> = problems.iter().map(|p| p.dir.as_str()).collect();
        if root {
            assert_eq!(dirs, ["linked"]);
        } else {
            assert_eq!(dirs, ["linked", "shut"]);
        }
        library.refresh(ws.path(), &pool).await.unwrap();
        assert_eq!(matching(&pool, "oolong").await, ["Boil it."]);
    }

    #[tokio::test]
    async fn a_long_error_is_told_in_short() {
        let ws = tempfile::tempdir().unwrap();
        let raw = format!(
            "---\nname: x\ndescription: y\ntriggers: {}\n---\nbody",
            "long".repeat(5_000)
        );
        write(ws.path(), "x", &raw);
        let skills = load_workspace(ws.path()).await.unwrap();
        assert_eq!(skills.problems.len(), 1);
        assert!(skills.problems[0].error.chars().count() <= MAX_PROBLEM_CHARS + 1);
    }

    #[tokio::test]
    async fn an_archived_skill_is_active_again_when_its_files_are_back() {
        let ws = tempfile::tempdir().unwrap();
        let pool = connect_in_memory().await.unwrap();
        let library = Library::default();
        write(
            ws.path(),
            "tea",
            &skill("tea", "brewing oolong", "Boil it."),
        );
        library.refresh(ws.path(), &pool).await.unwrap();
        std::fs::remove_dir_all(ws.path().join("skills/tea")).unwrap();
        skills_index::archive(&pool, "tea").await.unwrap();
        sqlx::query("UPDATE skills_index SET installed_at = '2020-01-01T00:00:00.000Z'")
            .execute(&pool)
            .await
            .unwrap();
        library.refresh(ws.path(), &pool).await.unwrap();
        assert_eq!(
            skills_index::list_archived(&pool, 9).await.unwrap().len(),
            1
        );

        write(
            ws.path(),
            "tea",
            &skill("tea", "brewing oolong", "Boil it."),
        );
        library.refresh(ws.path(), &pool).await.unwrap();
        assert_eq!(matching(&pool, "oolong").await, ["Boil it."]);
        let rows = skills_index::list_all_active(&pool, 9).await.unwrap();
        let idle = chrono::Utc::now() - rows[0].idle_since().unwrap();
        assert!(idle.num_days() < 1, "not archived again for its age");
    }

    #[tokio::test]
    async fn of_two_skills_with_one_name_the_one_in_its_directory_is_used() {
        let ws = tempfile::tempdir().unwrap();
        for (dir, body) in [("a", "A"), ("tea", "Tea"), ("z", "Z")] {
            write(ws.path(), dir, &skill("tea", "brewing", body));
        }
        let skills = load_workspace(ws.path()).await.unwrap();
        assert_eq!(skills.installed.keys().collect::<Vec<_>>(), ["tea"]);
        assert_eq!(skills.problems.len(), 2);
        assert!(
            skills
                .problems
                .iter()
                .all(|p| p.error.contains("`skills/tea/`"))
        );
        std::fs::remove_dir_all(ws.path().join("skills/tea")).unwrap();
        let skills = load_workspace(ws.path()).await.unwrap();
        assert_eq!(skills.installed.keys().collect::<Vec<_>>(), ["a"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn what_is_not_a_readable_file_is_a_problem_not_a_wait() {
        let ws = tempfile::tempdir().unwrap();
        let dir = ws.path().join("skills/pipe");
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::ffi::CString::new(dir.join("SKILL.md").as_os_str().as_encoded_bytes());
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(path.unwrap().as_ptr(), 0o600) }, 0);
        let huge = usize::try_from(MAX_FILE_BYTES).unwrap() + 1;
        write(ws.path(), "huge", &"x".repeat(huge));
        let skills = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            load_workspace(ws.path()),
        )
        .await
        .expect("no wait")
        .unwrap();
        assert!(skills.installed.is_empty());
        assert_eq!(skills.problems.len(), 2, "{:?}", skills.problems);
    }

    #[test]
    fn a_matched_skill_says_where_its_files_are() {
        let shown = render_for_prompt(&[RetrievedSkill {
            name: "tea".into(),
            description: "brewing".into(),
            body: "Run scripts/boil.sh.".into(),
            dir: Some("brew".into()),
            shared: None,
        }])
        .unwrap();
        assert!(shown.contains("`skills/brew/`"), "{shown}");
    }

    #[test]
    fn a_version_may_be_a_number() {
        let raw = "---\nname: x\ndescription: y\nversion: 1.5\n---\nbody";
        let read = parse_skill(raw, SkillSource::Workspace).expect("parse");
        assert_eq!(read.version.as_deref(), Some("1.5"));
    }

    #[test]
    fn any_description_is_read_back_as_it_was_written() {
        for text in [
            "plain words (v1.2)",
            "Fix: the build",
            "# not a comment",
            "say \"hi\" \\ there",
            "true",
            "1.0",
            "[a, b]",
            "两行\n文字",
            "ends with a space ",
            "odd \u{7f}\u{85}\u{9b} \u{2028} \u{feff}\u{fffe} ones",
            "-",
            "null",
        ] {
            let raw = format!("---\nname: x\ndescription: {}\n---\nbody", yaml(text));
            let read = parse_skill(&raw, SkillSource::Workspace).expect(text);
            assert_eq!(read.description, text);
        }
        assert_eq!(yaml("a plain one"), "a plain one");
    }

    #[test]
    fn parse_minimum_required_fields() {
        let s = skill("hello", "say hi", "hi.");
        let parsed = parse_skill(&s, SkillSource::Workspace).expect("parse");
        assert_eq!(parsed.name, "hello");
        assert_eq!(parsed.description, "say hi");
        assert_eq!(parsed.body, "hi.");
        assert!(!parsed.user_invocable);
        assert!(parsed.triggers.is_empty());
        assert_eq!(parsed.source, SkillSource::Workspace);
    }

    #[test]
    fn parse_full_frontmatter_round_trip() {
        let raw = "---
name: code-review
description: review code
version: 1.2.3
user-invocable: true
triggers:
  - review
  - PR
---

body content
";
        let parsed = parse_skill(raw, SkillSource::Workspace).expect("parse");
        assert_eq!(parsed.name, "code-review");
        assert_eq!(parsed.version.as_deref(), Some("1.2.3"));
        assert!(parsed.user_invocable);
        assert_eq!(parsed.triggers, vec!["review", "PR"]);
    }

    #[test]
    fn missing_frontmatter_rejected() {
        let err = parse_skill("no frontmatter here", SkillSource::Workspace).expect_err("bad");
        assert!(matches!(
            err,
            SkillError::NotASkill(NotASkill::MissingFrontmatter)
        ));
    }

    #[test]
    fn missing_close_marker_rejected() {
        let err = parse_skill(
            "---\nname: x\ndescription: y\nbody no close",
            SkillSource::Workspace,
        )
        .expect_err("bad");
        assert!(matches!(
            err,
            SkillError::NotASkill(NotASkill::UnterminatedFrontmatter)
        ));
    }

    #[test]
    fn missing_required_fields_rejected() {
        let err = parse_skill("---\nname: x\n---\nbody", SkillSource::Workspace).expect_err("bad");
        assert!(matches!(
            err,
            SkillError::NotASkill(NotASkill::MissingField("description"))
        ));
    }

    #[test]
    fn empty_required_fields_rejected() {
        let err = parse_skill(
            "---\nname: \"\"\ndescription: y\n---\n",
            SkillSource::Workspace,
        )
        .expect_err("bad");
        assert!(matches!(
            err,
            SkillError::NotASkill(NotASkill::MissingField("name"))
        ));
    }

    #[test]
    fn body_oversize_rejected() {
        let big = "x".repeat(MAX_BODY_BYTES + 1);
        let raw = skill("x", "y", &big);
        let err = parse_skill(&raw, SkillSource::Workspace).expect_err("bad");
        assert!(matches!(
            err,
            SkillError::NotASkill(NotASkill::BodyTooLarge(_))
        ));
    }

    #[test]
    fn vendor_metadata_round_trips_in_frontmatter() {
        let raw = "---
name: x
description: y
metadata:
  havn:
    tags: [tag1]
  openclaw:
    requires:
      bins: [git]
---
body
";
        // We don't currently surface metadata into LoadedSkill — but parse must
        // not fail on it (vendor-namespace fields are optional).
        let parsed = parse_skill(raw, SkillSource::Workspace).expect("parse");
        assert_eq!(parsed.name, "x");
    }

    #[tokio::test]
    async fn index_then_relevant_for_round_trip() {
        let pool = connect_in_memory().await.expect("db");
        let skills = vec![
            LoadedSkill {
                name: "code-review".into(),
                description: "review pull requests against a checklist".into(),
                version: None,
                user_invocable: false,
                triggers: vec![],
                source: SkillSource::Workspace,
                body: "Look at the diff. Check for tests.".into(),
                hash: String::new(),
            },
            LoadedSkill {
                name: "weather-fetcher".into(),
                description: "look up the current weather for a city".into(),
                version: None,
                user_invocable: false,
                triggers: vec![],
                source: SkillSource::Workspace,
                body: "Use web_fetch on the weather API.".into(),
                hash: String::new(),
            },
        ];
        index_into(&skills, &pool).await.expect("index");

        // Any of the words, the little ones ("the") left out: the row with
        // the keyword comes first.
        let hits = relevant_for(&pool, "review the PR", 3)
            .await
            .expect("search");
        assert!(!hits.is_empty(), "expected at least one match");
        assert_eq!(
            hits[0].name, "code-review",
            "rank must put code-review first"
        );

        // A query without stopwords narrows to the single best match.
        let only_weather = relevant_for(&pool, "weather city", 3)
            .await
            .expect("search");
        assert_eq!(only_weather.len(), 1);
        assert_eq!(only_weather[0].name, "weather-fetcher");
    }

    #[tokio::test]
    async fn relevant_for_handles_empty_query() {
        let pool = connect_in_memory().await.expect("db");
        let hits = relevant_for(&pool, "", 3).await.expect("search");
        assert!(hits.is_empty());
    }

    /// Load skills, search a query sharing words with one of them, and
    /// check that skill ranks first AND its `use_count` / `last_used_at`
    /// bump.
    #[tokio::test]
    async fn keyword_search_ranks_the_matching_skill_first_and_bumps_use_count() {
        let pool = connect_in_memory().await.expect("connect");

        let skills = vec![
            LoadedSkill {
                name: "code-review".into(),
                description: "review pull requests against a checklist".into(),
                version: None,
                user_invocable: false,
                triggers: vec![],
                source: SkillSource::Workspace,
                body: "Look at the diff. Check for tests.".into(),
                hash: String::new(),
            },
            LoadedSkill {
                name: "weather-fetcher".into(),
                description: "look up the current weather for a city".into(),
                version: None,
                user_invocable: false,
                triggers: vec![],
                source: SkillSource::Workspace,
                body: "Use web_fetch on the weather API.".into(),
                hash: String::new(),
            },
            LoadedSkill {
                name: "deploy".into(),
                description: "ship build artefacts to production".into(),
                version: None,
                user_invocable: false,
                triggers: vec![],
                source: SkillSource::Workspace,
                body: "Run the release script.".into(),
                hash: String::new(),
            },
        ];
        index_into(&skills, &pool).await.expect("index");

        // Query shares words with code-review (review + checklist).
        let hits = relevant_for(&pool, "please review my PR checklist", 3)
            .await
            .expect("search");
        assert!(!hits.is_empty(), "expected at least one match");
        assert_eq!(
            hits[0].name,
            "code-review",
            "code-review should rank first; got: {:?}",
            hits.iter().map(|s| s.name.as_str()).collect::<Vec<_>>()
        );

        // use_count should have bumped for the top hit.
        let curatable = havn_db::agent::skills_index::list_all_active(&pool, 50)
            .await
            .expect("list_all_active");
        let cr = curatable
            .iter()
            .find(|s| s.name == "code-review")
            .expect("code-review row");
        assert_eq!(cr.use_count, 1, "top hit should have use_count = 1");
        assert!(
            cr.last_used_at.is_some(),
            "top hit should have last_used_at set"
        );
    }

    #[test]
    fn render_for_prompt_emits_section_header_and_bodies() {
        let skills = vec![
            RetrievedSkill {
                name: "a".into(),
                description: "alpha".into(),
                body: "do A".into(),
                dir: None,
                shared: None,
            },
            RetrievedSkill {
                name: "b".into(),
                description: "beta".into(),
                body: "do B".into(),
                dir: Some("b".into()),
                shared: None,
            },
        ];
        let rendered = render_for_prompt(&skills).expect("some");
        assert!(rendered.contains("## Skills available right now"));
        assert!(rendered.contains("### a"));
        assert!(rendered.contains("### b"));
        assert!(rendered.contains("do A"));
        assert!(rendered.contains("do B"));
    }

    #[test]
    fn render_for_prompt_empty_returns_none() {
        assert!(render_for_prompt(&[]).is_none());
    }

    /// Real-world compatibility test: parse OC and Hermes SKILL.md files from
    /// `tests/fixtures/`. These are verbatim copies (see audit notes).
    /// All five MUST parse successfully — `name` and `description` are present
    /// in every one. Vendor metadata, `allowed-tools`, `homepage`, and inline
    /// JSON-flow YAML must all round-trip without erroring.
    #[test]
    fn parses_real_oc_and_hermes_skill_files() {
        const CASES: &[(&str, &str)] = &[
            ("oc_gh_issues.md", "gh-issues"),
            ("oc_discord.md", "discord"),
            ("oc_github.md", "github"),
            ("oc_apple_notes.md", "apple-notes"),
            ("hermes_dogfood.md", "dogfood"),
        ];

        let fixtures_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");

        for (file, expected_name) in CASES {
            let path = fixtures_dir.join(file);
            let content = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("could not read {}: {}", path.display(), e));
            let parsed = parse_skill(&content, SkillSource::Workspace)
                .unwrap_or_else(|e| panic!("parse failed for {file}: {e}"));
            assert_eq!(parsed.name, *expected_name, "{file}");
            assert!(!parsed.description.is_empty(), "{file}");
            assert!(!parsed.body.is_empty(), "{file}");
        }
    }

    #[tokio::test]
    async fn skills_for_every_agent_come_first_and_rules_hold_for_the_rest() {
        let (ws, all) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let pool = connect_in_memory().await.unwrap();
        let put = |root: &Path, dir: &str, text: &str| {
            let dir = root.join("skills").join(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), text).unwrap();
        };
        let rules = |text: &str| std::fs::write(all.path().join(RULES_FILE), text).unwrap();
        let library = Library::default();
        let active = || async {
            let problems = library
                .refresh_with(ws.path(), Some(all.path()), &pool)
                .await
                .unwrap();
            let active = skills_index::list_all_active(&pool, 10).await.unwrap();
            let active: Vec<_> = active
                .into_iter()
                .map(|s| (s.name, s.source, s.body))
                .collect();
            (active, problems)
        };
        let row = |name: &str, source, body: &str| (name.to_string(), source, body.to_string());

        put(ws.path(), "tea", &skill("tea", "d", "mine"));
        put(ws.path(), "cup", &skill("cup", "d", "cup"));
        let (now, _) = active().await;
        assert_eq!(now.len(), 2);

        // One for every agent is used in place of its own, until it is gone.
        put(all.path(), "tea", &skill("tea", "d", "for all"));
        let (now, problems) = active().await;
        assert_eq!(
            now,
            [
                row("tea", Source::Bundled, "for all"),
                row("cup", Source::Workspace, "cup"),
            ]
        );
        assert_eq!(problems[0].dir, "tea");
        assert!(problems[0].error.contains("used instead"));
        assert_eq!(
            skills_index::list_curatable(&pool, 9).await.unwrap().len(),
            1
        );
        std::fs::remove_dir_all(all.path().join("skills/tea")).unwrap();
        let (now, problems) = active().await;
        assert_eq!(now[1], row("tea", Source::Workspace, "mine"));
        assert!(problems.is_empty());

        // Blocked by name or by what it says, wherever it is.
        rules("[[blocked]]\nname = \"CUP\"\nreason = \"no cups\"\n");
        let (now, problems) = active().await;
        assert_eq!(now, [row("tea", Source::Workspace, "mine")]);
        assert!(problems[0].error.ends_with("no cups"), "{problems:?}");
        put(all.path(), "all", &skill("all", "d", "for all"));
        let hash = havn_core::skill::hash(skill("all", "d", "for all").as_bytes());
        rules(&format!("[[blocked]]\nsha256 = \"{hash}\"\n"));
        assert_eq!(active().await.0.len(), 2);
        // Only those allowed, and those for every agent.
        let hash = havn_core::skill::hash(skill("cup", "d", "cup").as_bytes());
        rules(&format!(
            "only_allowed = true\n[[allowed]]\nsha256 = \"{hash}\"\n"
        ));
        let (now, problems) = active().await;
        assert_eq!(
            now,
            [
                row("all", Source::Bundled, "for all"),
                row("cup", Source::Workspace, "cup"),
            ]
        );
        assert_eq!(problems.len(), 1);
        // Rules that cannot be read let none of its own in.
        rules("only_allowed = yes");
        let (now, problems) = active().await;
        assert_eq!(now, [row("all", Source::Bundled, "for all")]);
        assert_eq!(problems.len(), 2);
        std::fs::remove_file(all.path().join(RULES_FILE)).unwrap();
        assert_eq!(active().await.0.len(), 3);

        // A rule holds though the agent has its own skills out of sight, and
        // what was indexed is not used on.
        let (own, kept) = (ws.path().join("skills"), ws.path().join("kept"));
        std::fs::rename(&own, &kept).unwrap();
        std::fs::write(&own, "not a directory").unwrap();
        rules("[[blocked]]\nname = \"all\"\n");
        let (now, problems) = active().await;
        assert!(now.is_empty(), "{now:?}");
        assert!(problems[0].error.contains("cannot be looked at"));
        std::fs::remove_file(&own).unwrap();
        std::fs::rename(&kept, &own).unwrap();
        assert_eq!(active().await.0.len(), 2);
        // Nor is a link to the rules, or a directory that is gone, none.
        #[cfg(unix)]
        {
            std::fs::remove_file(all.path().join(RULES_FILE)).unwrap();
            std::os::unix::fs::symlink("/nowhere", all.path().join(RULES_FILE)).unwrap();
            let (now, _) = active().await;
            assert_eq!(now, [row("all", Source::Bundled, "for all")]);
            let gone = all.path().with_extension("gone");
            std::fs::rename(all.path(), &gone).unwrap();
            let (now, problems) = active().await;
            assert!(now.is_empty(), "{now:?}");
            assert_eq!(problems.len(), 2);
            std::fs::rename(&gone, all.path()).unwrap();
        }
    }
}
