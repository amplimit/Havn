//! Installing skills into an agent's workspace from the dashboard (issue
//! #442): from a file the person has, or an address they give. There is no
//! registry to browse.
//!
//! What comes is unpacked in memory and shown first ([`stage`]); installing
//! ([`install`]) writes what was shown, not a second download. Nothing in it
//! is run here: a repository is read as the archive its host makes of it,
//! without git.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::{Cursor, Read as _};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lanting_core::skill::{self, NotASkill};
use lanting_core::{AgentId, UserId};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use url::Url;

use crate::agent_files::WorkspaceDir;
use crate::shared_skills::Gate;

/// Largest file taken, sent or downloaded.
pub const MAX_PACKED_BYTES: usize = 25 * 1024 * 1024;
/// What it may unpack to.
const MAX_UNPACKED_BYTES: u64 = 50 * 1024 * 1024;
const MAX_FILES: usize = 3000;
/// Folders deep, and bytes of a name.
const MAX_DEPTH: usize = 12;
const MAX_NAME_BYTES: usize = 200;
/// Skills shown of one package.
const MAX_SKILLS: usize = 200;
/// What is shown waits this long to be installed, and takes this much in
/// all; a person has one waiting per agent.
pub const STAGED_FOR: Duration = Duration::from_secs(30 * 60);
const MAX_STAGED_BYTES: usize = 120 * 1024 * 1024;
/// Entries of `skills/` looked at, and how long that may take: the agent
/// writes them.
const MAX_INSTALLED: usize = 2000;
const LOOKING: Duration = Duration::from_secs(10);
/// Free space an install leaves on the filesystem at least.
const MIN_FREE_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone)]
struct File {
    bytes: Arc<[u8]>,
    executable: bool,
}

/// The files of a package by path, and how many entries were left out: links
/// and what is not a file.
#[derive(Debug, Default)]
struct Package {
    files: BTreeMap<String, File>,
    left_out: usize,
    bytes: u64,
}

/// `path` as names joined by `/`; `None` for what is not to be unpacked.
fn plain_path(path: &str) -> Result<Option<String>, String> {
    let mut names = Vec::new();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." => return Err(format!("{:?} leaves the package", shortened(path))),
            // Of the tools that packed it.
            "__MACOSX" | ".DS_Store" | ".git" => return Ok(None),
            name if name.len() > MAX_NAME_BYTES
                || name.contains('\\')
                || name.chars().any(|c| c.is_control() || c == '\u{feff}')
                // Shown, it would not be told from another, or pass for one.
                || skill::shown(name).1 > 0 =>
            {
                return Err(format!(
                    "{:?} is not a name a file can have here",
                    shortened(name)
                ));
            }
            name => names.push(name),
        }
    }
    if names.len() > MAX_DEPTH {
        return Err(format!(
            "{:?} is over {MAX_DEPTH} folders deep",
            shortened(path)
        ));
    }
    Ok((!names.is_empty()).then(|| names.join("/")))
}

/// How many entries a zip file says it holds, at its end: read before its
/// directory is, which takes memory for each.
fn zip_entries(bytes: &[u8]) -> Option<usize> {
    let tail = bytes.len().saturating_sub(22 + 65_535);
    let end = tail + bytes[tail..].windows(4).rposition(|w| w == b"PK\x05\x06")?;
    // The count of a zip64 file is elsewhere; only one of very many, or very
    // large, files needs to be one.
    if end >= 20 && bytes[end - 20..].starts_with(b"PK\x06\x07") {
        return Some(usize::MAX);
    }
    let count = bytes.get(end + 10..end + 12)?;
    Some(usize::from(u16::from_le_bytes([count[0], count[1]])))
}

impl Package {
    fn add(
        &mut self,
        path: &str,
        executable: bool,
        from: impl std::io::Read,
    ) -> Result<(), String> {
        let Some(path) = plain_path(path)? else {
            return Ok(());
        };
        if self.files.len() == MAX_FILES {
            return Err(format!("it holds over {MAX_FILES} files"));
        }
        let mut bytes = Vec::new();
        from.take(MAX_UNPACKED_BYTES - self.bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("{path} cannot be unpacked: {e}"))?;
        self.bytes += bytes.len() as u64;
        if self.bytes > MAX_UNPACKED_BYTES {
            return Err(format!(
                "it unpacks to over {} MB",
                MAX_UNPACKED_BYTES / (1024 * 1024)
            ));
        }
        let file = File {
            bytes: bytes.into(),
            executable,
        };
        if self.files.insert(path.clone(), file).is_some() {
            return Err(format!("it holds {path} twice"));
        }
        Ok(())
    }

    /// Unpack `bytes`, a file named `name`: told by what it holds.
    fn of(name: &str, bytes: &[u8]) -> Result<Self, String> {
        let mut package = Self::default();
        if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
            let many = |count: usize| {
                (count > MAX_FILES * 2).then(|| format!("it holds over {MAX_FILES} files"))
            };
            if let Some(why) = zip_entries(bytes).and_then(many) {
                return Err(why);
            }
            let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
                .map_err(|e| format!("the zip file cannot be read: {e}"))?;
            if let Some(why) = many(zip.len()) {
                return Err(why);
            }
            for at in 0..zip.len() {
                let entry = zip
                    .by_index(at)
                    .map_err(|e| format!("the zip file cannot be read: {e}"))?;
                if entry.is_dir() {
                    continue;
                }
                let mode = entry.unix_mode().unwrap_or(0o644);
                // A link's content is where it points.
                if mode & 0o170_000 != 0 && mode & 0o170_000 != 0o100_000 {
                    package.left_out += 1;
                    continue;
                }
                let path = entry
                    .name()
                    .map_err(|_| "a file's name is not text".to_string())?
                    .into_owned();
                package.add(&path, mode & 0o111 != 0, entry)?;
            }
        } else if bytes.starts_with(&[0x1f, 0x8b]) {
            let most = MAX_UNPACKED_BYTES * 2;
            let plain = flate2::read::MultiGzDecoder::new(bytes).take(most);
            let mut tar = tar::Archive::new(plain);
            let broken = |e: std::io::Error| format!("the .tar.gz file cannot be read: {e}");
            for entry in tar.entries().map_err(broken)? {
                let entry = entry.map_err(broken)?;
                let kind = entry.header().entry_type();
                if kind.is_dir() || kind.is_pax_global_extensions() {
                    continue;
                }
                if !kind.is_file() {
                    package.left_out += 1;
                    continue;
                }
                let path = entry.path().map_err(broken)?;
                let path = path
                    .to_str()
                    .ok_or("a file's name is not text")?
                    .to_string();
                let executable = entry.header().mode().is_ok_and(|mode| mode & 0o111 != 0);
                package.add(&path, executable, entry)?;
            }
        } else if bytes.starts_with(b"Rar!") {
            return Err("RAR files are not taken; pack it as a .zip or .tar.gz".into());
        } else if name.to_ascii_lowercase().ends_with(".md") && std::str::from_utf8(bytes).is_ok() {
            package.add("SKILL.md", false, bytes)?;
        } else {
            return Err("it is not a .md, .zip or .tar.gz file".into());
        }
        Ok(package)
    }
}

/// A skill found in a package: its files, by path under its folder.
#[derive(Debug, Clone)]
struct Found {
    /// The folder's name; empty at the top of the package.
    folder: String,
    /// Where it is in the package, or in the repository.
    path: String,
    files: BTreeMap<String, File>,
}

/// Where a path's file is named as the one of a skill.
fn is_skill_md(path: &str) -> bool {
    path.rsplit('/')
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
}

/// The skills of `package`: each folder with a SKILL.md, or the one Markdown
/// file there is. Under `within`, a folder of the repository the package is
/// of, when given.
fn skills_of(package: &Package, within: Option<&str>) -> Result<Vec<Found>, String> {
    let mut files: BTreeMap<&str, &File> =
        package.files.iter().map(|(p, f)| (p.as_str(), f)).collect();
    if let Some(within) = within {
        // A host packs a repository in a folder of its own.
        let inside = |path: &str| {
            let (_, path) = path.split_once('/')?;
            let path = path.strip_prefix(within)?;
            (within.is_empty() || path.starts_with('/')).then_some(())
        };
        files.retain(|path, _| inside(path).is_some());
        if files.is_empty() {
            return Err(format!("the repository has no folder {within:?}"));
        }
    }
    let mut marks: Vec<&str> = files.keys().copied().filter(|p| is_skill_md(p)).collect();
    if marks.is_empty() {
        marks = files
            .keys()
            .copied()
            .filter(|p| p.to_ascii_lowercase().ends_with(".md"))
            .collect();
        if marks.len() != 1 {
            return Err("there is no SKILL.md in it".into());
        }
    }
    if marks.len() > MAX_SKILLS {
        return Err(format!(
            "it holds over {MAX_SKILLS} skills; give the folder of those you want"
        ));
    }
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for mark in marks {
        let folder = mark.rsplit_once('/').map_or("", |(folder, _)| folder);
        // `skill.md` beside `SKILL.md`: the first.
        if !seen.insert(folder) {
            continue;
        }
        let mut own = BTreeMap::new();
        for (path, file) in &files {
            let Some(path) = (if folder.is_empty() {
                Some(*path)
            } else {
                path.strip_prefix(folder).and_then(|p| p.strip_prefix('/'))
            }) else {
                continue;
            };
            own.insert(path.to_string(), (*file).clone());
        }
        let name = mark.rsplit('/').next().unwrap_or(mark);
        if let Some(text) = own.remove(name) {
            own.insert("SKILL.md".into(), text);
        }
        let path = match within {
            Some(_) => folder.split_once('/').map_or("", |(_, path)| path),
            None => folder,
        };
        found.push(Found {
            folder: folder.rsplit('/').next().unwrap_or("").into(),
            path: path.into(),
            files: own,
        });
    }
    Ok(found)
}

/// The text of `found`'s SKILL.md.
fn text_of(found: &Found) -> Result<String, String> {
    let file = found.files.get("SKILL.md").ok_or("there is no SKILL.md")?;
    if file.bytes.len() as u64 > skill::MAX_FILE_BYTES {
        return Err(format!("SKILL.md is over {} bytes", skill::MAX_FILE_BYTES));
    }
    String::from_utf8(file.bytes.to_vec()).map_err(|_| "SKILL.md is not UTF-8 text".into())
}

/// The folder a skill of this name is put in.
fn folder_for(name: &str, or: &str) -> String {
    let slug = |text: &str| {
        let mut out = String::new();
        for c in text.to_lowercase().chars() {
            if c.is_alphanumeric() || c == '_' {
                out.push(c);
            } else if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
        }
        let mut end = out.len().min(64);
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out[..end].trim_matches('-').to_string()
    };
    [slug(name), slug(or)]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "skill".into())
}

/// A file of a skill shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileView {
    pub path: String,
    pub size: usize,
    pub executable: bool,
}

/// A skill as it is shown before it is installed.
#[derive(Debug, Clone, Serialize)]
pub struct SkillView {
    /// Its place in the package, to install it by.
    pub index: usize,
    /// Its folder in the package; empty at the top.
    pub path: String,
    pub name: Option<String>,
    pub description: Option<String>,
    /// Its SKILL.md, with the characters that do not show written out.
    pub text: String,
    /// The hash of that file as it is.
    pub sha256: Option<String>,
    /// How many of these there are in it.
    pub unseen: usize,
    /// Its other files.
    pub files: Vec<FileView>,
    /// What it has none of, the person gives.
    pub lacks_name: bool,
    pub lacks_description: bool,
    /// Why it cannot be installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The folder of `skills/` with a skill of its name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
}

/// What was sent or fetched, as it is shown.
#[derive(Debug, Serialize)]
pub struct StagedView {
    pub id: String,
    pub skills: Vec<SkillView>,
    /// Links and the like, which are not installed.
    pub left_out: usize,
}

struct Staged {
    id: String,
    user: UserId,
    /// `None` for the skills for every agent.
    agent: Option<AgentId>,
    skills: Vec<Found>,
    origin: Origin,
    bytes: usize,
    at: Instant,
}

/// Where skills came from, for the audit log.
#[derive(Debug, Clone)]
pub struct Origin {
    /// The file's name, or the address it was read from.
    pub from: String,
    /// The SHA-256 of the package.
    pub sha256: String,
}

static STAGED: Mutex<Vec<Staged>> = Mutex::new(Vec::new());

/// Forget what has waited for too long.
pub fn expire() {
    let mut staged = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
    staged.retain(|s| s.at.elapsed() < STAGED_FOR);
}

/// Unpack `bytes`, a file named `name` got `from` there, and keep its skills
/// for `user` to install in `agent`, whose workspace is at `workspace`
/// (`None`, and their directory, for the skills for every agent), as far as
/// `gate` lets them. Blocks.
///
/// # Errors
///
/// When there is no skill in it, or it is not to be unpacked: in words for
/// the person.
#[allow(
    clippy::too_many_arguments,
    reason = "who, where, what and whence of one request"
)]
pub fn stage(
    user: UserId,
    agent: Option<AgentId>,
    workspace: &Path,
    gate: &Gate,
    name: &str,
    from: &str,
    bytes: &[u8],
    within: Option<&str>,
) -> Result<StagedView, String> {
    let package = Package::of(name, bytes)?;
    let skills = skills_of(&package, within)?;
    let installed = installed(workspace)?;
    let views = skills
        .iter()
        .enumerate()
        .map(|(index, found)| view(index, found, &installed, gate))
        .collect();
    let id = uuid::Uuid::now_v7().to_string();
    let kept = Staged {
        id: id.clone(),
        user,
        agent,
        bytes: usize::try_from(package.bytes).unwrap_or(usize::MAX),
        skills,
        origin: Origin {
            from: shortened(from),
            sha256: Sha256::digest(bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        },
        at: Instant::now(),
    };
    let mut staged = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
    staged.retain(|s| s.at.elapsed() < STAGED_FOR && (s.user, s.agent) != (user, agent));
    staged.push(kept);
    // The oldest make room.
    while staged.len() > 1
        && staged
            .iter()
            .fold(0usize, |sum, s| sum.saturating_add(s.bytes))
            > MAX_STAGED_BYTES
    {
        staged.remove(0);
    }
    Ok(StagedView {
        id,
        skills: views,
        left_out: package.left_out,
    })
}

fn view(index: usize, found: &Found, installed: &[Installed], gate: &Gate) -> SkillView {
    let files = found
        .files
        .iter()
        .filter(|(path, _)| *path != "SKILL.md")
        .map(|(path, file)| FileView {
            path: path.clone(),
            size: file.bytes.len(),
            executable: file.executable,
        })
        .collect();
    let mut view = SkillView {
        index,
        path: found.path.clone(),
        name: None,
        description: None,
        text: String::new(),
        sha256: None,
        unseen: 0,
        files,
        lacks_name: false,
        lacks_description: false,
        problem: None,
        replaces: None,
    };
    match text_of(found) {
        Err(why) => view.problem = Some(why),
        Ok(text) => {
            (view.text, view.unseen) = skill::shown(&text);
            view.sha256 = Some(skill::hash(text.as_bytes()));
            match skill::parse(&text) {
                Ok(skill) => {
                    view.replaces = taken(&skill.name, &found.folder, installed);
                    view.problem = gate.refuse(&skill.name, text.as_bytes());
                    name_it(&mut view, &skill);
                }
                Err(NotASkill::MissingFrontmatter | NotASkill::MissingField(_)) => {
                    match skill::parse(&skill::complete(&text, "x", "x")) {
                        Ok(skill) => {
                            name_it(&mut view, &skill);
                            (view.lacks_name, view.lacks_description) =
                                skill::lacks(&text).unwrap_or((true, true));
                            let name = if view.lacks_name { "" } else { &skill.name };
                            view.problem = gate.refuse_lacking(name, text.as_bytes());
                            // Given what it lacks, it has another.
                            if view.problem.is_none() {
                                view.sha256 = None;
                            }
                        }
                        Err(_) => {
                            view.problem = Some(
                                "its SKILL.md lacks a name or a description, in a way that \
                                 cannot be mended here: write them in it"
                                    .into(),
                            );
                        }
                    }
                    if view.lacks_description {
                        view.description = None;
                    }
                    // Its folder's name, to start from.
                    if view.lacks_name {
                        view.name = (!found.folder.is_empty()).then(|| found.folder.clone());
                    }
                }
                Err(e) => view.problem = Some(shortened(&e.to_string())),
            }
        }
    }
    view
}

/// Show the name and the description of `skill`. Written with escapes, they
/// may hold what its text does not.
fn name_it(view: &mut SkillView, skill: &skill::Skill) {
    let (name, in_name) = skill::shown(&skill.name);
    let (description, in_description) = skill::shown(&skill.description);
    view.name = Some(name);
    view.description = Some(description);
    view.unseen = view.unseen.max(in_name + in_description);
}

fn shortened(text: &str) -> String {
    match text.char_indices().nth(300) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.into(),
    }
}

/// A folder of `skills/`, and the name of the skill in it when it can be
/// read.
#[derive(Debug)]
struct Installed {
    folder: String,
    name: Option<String>,
}

/// What is in `skills/`, by folder. An error when it takes too long: what
/// was not read is not to be held free.
fn installed(workspace: &Path) -> Result<Vec<Installed>, String> {
    let begun = Instant::now();
    let found = WorkspaceDir::open(workspace)
        .and_then(|ws| ws.subdir("skills"))
        .ok()
        .flatten();
    let Some(skills) = found else {
        return Ok(Vec::new());
    };
    let entries = skills.entries(MAX_INSTALLED).map_or(Vec::new(), |(e, _)| e);
    let mut folders: Vec<String> = entries.into_iter().map(|(folder, _)| folder).collect();
    folders.sort();
    folders
        .into_iter()
        .map(|folder| {
            if begun.elapsed() > LOOKING {
                return Err(format!(
                    "looking through the skills there are takes too long; see `skills/{folder}/` \
                     and those after it"
                ));
            }
            let name = skills
                .subdir(&folder)
                .ok()
                .flatten()
                .and_then(|dir| dir.read_bytes("SKILL.md", skill::MAX_FILE_BYTES).ok()?)
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|text| skill::parse(&text).ok())
                .map(|skill| skill.name);
            Ok(Installed { folder, name })
        })
        .collect()
}

/// The folder a skill `name` would replace: the one with a skill of that
/// name (of several, the one the agent uses: that is named as it is), else the one it would be put in when what is there cannot be used.
fn taken(name: &str, or: &str, installed: &[Installed]) -> Option<String> {
    let folder = folder_for(name, or);
    installed
        .iter()
        .filter(|i| i.name.as_deref() == Some(name))
        .min_by_key(|i| i.folder != name)
        .or_else(|| {
            installed
                .iter()
                .find(|i| i.folder == folder && i.name.is_none())
        })
        .map(|i| i.folder.clone())
}

/// One of the skills shown, to be installed.
#[derive(Debug, Clone, Deserialize)]
pub struct Chosen {
    pub index: usize,
    /// For one that has none.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// The folder of `skills/` it may take the place of, as it was told.
    #[serde(default)]
    pub replace: Option<String>,
}

/// What became of a skill chosen.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub index: usize,
    /// Its name and the folder of `skills/` it is in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed: Option<(String, String)>,
    /// The folder it took the place of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The folder with a skill of its name, which was not the one to be
    /// replaced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub taken: Option<String>,
}

/// Why a skill was not installed.
enum NotInstalled {
    Taken(String),
    Failed(String),
}

impl From<String> for NotInstalled {
    fn from(why: String) -> Self {
        Self::Failed(why)
    }
}

impl From<&str> for NotInstalled {
    fn from(why: &str) -> Self {
        Self::Failed(why.into())
    }
}

/// Install the skills `chosen` of package `id`, shown to `user` for `agent`,
/// in `workspace`: what became of each, and where they came from. Blocks.
/// `None` when the package is not waiting any more.
pub fn install(
    user: UserId,
    agent: Option<AgentId>,
    workspace: &Path,
    gate: &Gate,
    id: &str,
    chosen: &[Chosen],
) -> Option<Result<(Vec<Outcome>, Origin), String>> {
    let (skills, origin) = {
        let staged = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
        let found = staged.iter().find(|s| {
            s.id == id && (s.user, s.agent) == (user, agent) && s.at.elapsed() < STAGED_FOR
        })?;
        let skills: Vec<_> = chosen
            .iter()
            .map(|c| (c, found.skills.get(c.index).cloned()))
            .collect();
        (skills, found.origin.clone())
    };
    // A rule on it may be newer than the download.
    let refused = Url::parse(&origin.from)
        .ok()
        .filter(|from| from.scheme() == "https")
        .and_then(|from| gate.refuse_source(&from));
    if let Some(why) = refused {
        return Some(Err(why));
    }
    let mut there = match installed(workspace) {
        Ok(there) => there,
        Err(why) => return Some(Err(why)),
    };
    let mut names = HashSet::new();
    let mut done = Vec::new();
    for (chosen, found) in skills {
        let result = found
            .ok_or_else(|| "it is not one of those shown".into())
            .and_then(|found| put(workspace, gate, &mut there, &mut names, chosen, found));
        let mut outcome = Outcome {
            index: chosen.index,
            installed: None,
            replaced: None,
            error: None,
            taken: None,
        };
        match result {
            Ok((name, folder, replaced)) => {
                outcome.installed = Some((name, folder));
                outcome.replaced = replaced;
            }
            Err(NotInstalled::Taken(folder)) => {
                outcome.error = Some(format!(
                    "`skills/{folder}/` already has a skill of this name"
                ));
                outcome.taken = Some(folder);
            }
            Err(NotInstalled::Failed(why)) => outcome.error = Some(why),
        }
        done.push(outcome);
    }
    Some(Ok((done, origin)))
}

/// Forget package `id`.
pub fn dismiss(user: UserId, id: &str) {
    let mut staged = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
    staged.retain(|s| s.id != id || s.user != user);
}

/// Put `found` in `skills/`, beside those `there`; those installed with it
/// have `names`. Its name, its folder, and the one it took the place of.
fn put(
    workspace: &Path,
    gate: &Gate,
    there: &mut Vec<Installed>,
    names: &mut HashSet<String>,
    chosen: &Chosen,
    mut found: Found,
) -> Result<(String, String, Option<String>), NotInstalled> {
    let mut text = text_of(&found)?;
    if matches!(
        skill::parse(&text),
        Err(NotASkill::MissingFrontmatter | NotASkill::MissingField(_))
    ) {
        let given =
            |field: &Option<String>| field.as_deref().map(str::trim).unwrap_or("").to_string();
        // As it came, before it is another by its hash.
        if let Some(why) = gate.refuse_lacking(&given(&chosen.name), text.as_bytes()) {
            return Err(why.into());
        }
        text = skill::complete(&text, &given(&chosen.name), &given(&chosen.description));
        found.files.insert(
            "SKILL.md".into(),
            File {
                bytes: text.as_bytes().into(),
                executable: false,
            },
        );
    }
    let skill = skill::parse(&text).map_err(|e| shortened(&e.to_string()))?;
    if let Some(why) = gate.refuse(&skill.name, text.as_bytes()) {
        return Err(why.into());
    }
    if names.contains(&skill.name) {
        return Err("another of those chosen has this name".into());
    }
    let failed = |what: &str| {
        let what = what.to_string();
        move |e: std::io::Error| format!("{what}: {e}")
    };
    let ws = WorkspaceDir::open(workspace).map_err(failed("the workspace cannot be opened"))?;
    let bytes: usize = found.files.values().map(|f| f.bytes.len()).sum();
    ws.require_free(bytes as u64 + MIN_FREE_BYTES)
        .map_err(|_| "the host is running out of disk space".to_string())?;
    ws.create_subdir_if_missing("skills")
        .map_err(failed("skills/ cannot be made"))?;
    let skills = ws
        .subdir("skills")
        .map_err(failed("skills/ cannot be opened"))?
        .ok_or("skills/ is gone")?;

    let replaced = taken(&skill.name, &found.folder, there);
    if let Some(folder) = &replaced
        && chosen.replace.as_ref() != Some(folder)
    {
        return Err(NotInstalled::Taken(folder.clone()));
    }
    let wanted = folder_for(&skill.name, &found.folder);
    let free = |folder: &str| {
        replaced.as_deref() == Some(folder) || there.iter().all(|i| i.folder != folder)
    };
    let folder = std::iter::once(wanted.clone())
        .chain((2..100).map(|n| format!("{wanted}-{n}")))
        .find(|folder| free(folder))
        .ok_or("no folder of `skills/` is free for it")?;

    // Written aside, then put in place whole: the agent looks at `skills/`
    // at any moment.
    let part = format!(".part-{}", uuid::Uuid::now_v7().simple());
    let written = write_all(&ws, &part, &found.files);
    let placed = written.and_then(|()| {
        let kept = match &replaced {
            Some(old) => Some((old, retire(&ws, &skills, old)?)),
            None => None,
        };
        ws.move_dir(&part, &skills, &folder).inspect_err(|_| {
            // What it was to replace goes back.
            if let Some((old, (archive, name))) = &kept {
                let _ = archive.move_dir(name, &skills, old);
            }
        })
    });
    if let Err(e) = placed {
        let _ = ws.remove_tree(&part);
        return Err(format!("it could not be written: {e}").into());
    }
    there.retain(|i| Some(&i.folder) != replaced.as_ref());
    there.push(Installed {
        folder: folder.clone(),
        name: Some(skill.name.clone()),
    });
    names.insert(skill.name.clone());
    Ok((skill.name, folder, replaced))
}

fn write_all(ws: &WorkspaceDir, part: &str, files: &BTreeMap<String, File>) -> std::io::Result<()> {
    let gone = || std::io::Error::from(std::io::ErrorKind::NotFound);
    // Those for every agent are read by other users than the gateway's.
    let made = |of: &WorkspaceDir, name: &str| {
        of.create_subdir_if_missing(name)?;
        let dir = of.subdir(name)?.ok_or_else(gone)?;
        dir.set_mode(0o755)?;
        Ok::<_, std::io::Error>(dir)
    };
    made(ws, part)?;
    for (path, file) in files {
        let mut dir = ws.subdir(part)?.ok_or_else(gone)?;
        let mut names: Vec<&str> = path.split('/').collect();
        let name = names.pop().ok_or_else(gone)?;
        for folder in names {
            dir = made(&dir, folder)?;
        }
        dir.create_with_mode(
            name,
            &file.bytes,
            if file.executable { 0o755 } else { 0o644 },
        )?;
    }
    Ok(())
}

/// Move folder `name` of `skills` to the workspace's `.archive/`, where the
/// curator puts those it retires; where it is there.
fn retire(
    ws: &WorkspaceDir,
    skills: &WorkspaceDir,
    name: &str,
) -> std::io::Result<(WorkspaceDir, String)> {
    ws.create_subdir_if_missing(".archive")?;
    let archive = ws
        .subdir(".archive")?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    // One taken from every agent is not theirs to read on.
    archive.set_mode(0o700)?;
    let time = chrono::Utc::now().format("%Y%m%dT%H%M%S%3f");
    let to = format!("{name}-{time}");
    skills.move_dir(name, &archive, &to)?;
    Ok((archive, to))
}

/// Take folder `name` out of `skills/`, to `.archive/`. Blocks. Whether it
/// was there.
///
/// # Errors
///
/// When the workspace cannot be changed.
pub fn remove(workspace: &Path, name: &str) -> std::io::Result<bool> {
    let ws = WorkspaceDir::open(workspace)?;
    let Some(skills) = ws.subdir("skills")? else {
        return Ok(false);
    };
    if !skills.has(name)? {
        return Ok(false);
    }
    retire(&ws, &skills, name)?;
    Ok(true)
}

/// Where the files of an address are, and what to take of them.
#[derive(Debug, PartialEq, Eq)]
pub struct Source {
    pub url: Url,
    /// The name it is taken to have, for what it is.
    pub name: String,
    /// The folder of a repository; `None` for a file.
    pub within: Option<String>,
}

/// What address `given` stands for: a .md, .zip or .tar.gz file, or a
/// repository on GitHub, GitLab, Gitea or Forgejo, or a folder of one, as
/// its page is addressed.
///
/// # Errors
///
/// When it is not one of these, in words for the person.
pub fn source(given: &str) -> Result<Source, String> {
    let url = Url::parse(given.trim()).map_err(|_| "that is not an address".to_string())?;
    if url.scheme() != "https" {
        return Err("only https addresses are taken".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("an address with a user name or password is not taken".into());
    }
    let host = url.host_str().unwrap_or("").to_ascii_lowercase();
    let path: Vec<String> = url
        .path_segments()
        .map(|s| s.filter(|s| !s.is_empty()).map(skill::decoded).collect())
        .unwrap_or_default();
    let path: Vec<&str> = path.iter().map(String::as_str).collect();
    let archive = |base: &[&str], middle: &[&str], within: &[&str]| {
        let mut to = url.clone();
        to.set_query(None);
        to.set_fragment(None);
        if let Ok(mut segments) = to.path_segments_mut() {
            segments.clear().extend(base).extend(middle);
        }
        // The page of a SKILL.md: the folder it is in.
        let within = match within.split_last() {
            Some((last, folder)) if is_skill_md(last) => folder,
            _ => within,
        };
        Source {
            url: to,
            name: "repository.tar.gz".into(),
            within: Some(within.join("/")),
        }
    };

    // The page of a file that is a package itself: the file.
    let file_at = |base: &[&str], within: &[&str]| {
        let name = within
            .last()
            .filter(|name| !is_skill_md(name) && is_package(name))?;
        let mut to = url.clone();
        to.set_query(None);
        to.set_fragment(None);
        to.path_segments_mut()
            .ok()?
            .clear()
            .extend(base)
            .extend(within);
        Some(Source {
            url: to,
            name: (*name).into(),
            within: None,
        })
    };

    if host == "github.com" || host == "www.github.com" {
        let [owner, repo, rest @ ..] = path.as_slice() else {
            return Err("give the address of a repository, or of a folder in one".into());
        };
        let repo = repo.strip_suffix(".git").unwrap_or(repo);
        let (at, within) = match rest {
            [] => ("HEAD", &[][..]),
            ["blob", at, within @ ..] => {
                if let Some(file) = file_at(&[owner, repo, "raw", at], within) {
                    return Ok(file);
                }
                (*at, within)
            }
            ["tree", at, within @ ..] => (*at, within),
            ["archive" | "releases" | "raw", ..] => ("", &[][..]),
            _ => return Err("give the address of a repository, or of a folder in one".into()),
        };
        if !at.is_empty() {
            let mut found = archive(&[owner, repo], &["tar.gz", at], within);
            found
                .url
                .set_host(Some("codeload.github.com"))
                .map_err(|e| e.to_string())?;
            return Ok(found);
        }
    } else if let Some(dash) = path.iter().position(|s| *s == "-") {
        // GitLab's pages of a repository.
        if let [kind @ ("tree" | "blob"), at, within @ ..] = &path[dash + 1..] {
            let base = [&path[..dash], &["-", "raw", at][..]].concat();
            if *kind == "blob"
                && let Some(file) = file_at(&base, within)
            {
                return Ok(file);
            }
            let repo = path[..dash].last().unwrap_or(&"repository");
            let file = format!("{repo}.tar.gz");
            return Ok(archive(&path[..dash], &["-", "archive", at, &file], within));
        }
    } else if let [
        owner,
        repo,
        "src",
        kind @ ("branch" | "tag" | "commit"),
        at,
        within @ ..,
    ] = path.as_slice()
    {
        // Gitea's and Forgejo's.
        if let Some(file) = file_at(&[owner, repo, "raw", kind, at], within) {
            return Ok(file);
        }
        let file = format!("{at}.tar.gz");
        return Ok(archive(&[owner, repo], &["archive", &file], within));
    }

    let last = path.last().copied().unwrap_or("");
    if is_package(last) {
        return Ok(Source {
            url: url.clone(),
            name: last.into(),
            within: None,
        });
    }
    if path.len() < 2 {
        return Err("give the address of a repository, of a folder in one, or of a .md, .zip or .tar.gz file".into());
    }
    let mut base = path.clone();
    let repo = base.pop().unwrap_or("");
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    base.push(repo);
    Ok(if host == "gitlab.com" || host.starts_with("gitlab.") {
        let file = format!("{repo}.tar.gz");
        archive(&base, &["-", "archive", "HEAD", &file], &[])
    } else {
        archive(&base, &["archive", "HEAD.tar.gz"], &[])
    })
}

/// Whether a file of this name is one to install from.
fn is_package(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".md", ".zip", ".tar.gz", ".tgz"]
        .iter()
        .any(|end| name.ends_with(end))
}

/// Hops a download follows.
const MAX_HOPS: usize = 5;
/// How long it may take in all.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(90);

/// Download `url`, over https from public addresses only, and from where
/// `gate` lets, through each redirect too.
///
/// # Errors
///
/// In words for the person.
pub async fn download(url: Url, gate: &Gate) -> Result<Vec<u8>, String> {
    tokio::time::timeout(DOWNLOAD_TIMEOUT, read_all(url, gate))
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "it took longer than {} seconds",
                DOWNLOAD_TIMEOUT.as_secs()
            ))
        })
        // The words of what reads pages for agents.
        .map_err(|why| why.replace(", which web_fetch does not read", ""))
}

async fn read_all(url: Url, gate: &Gate) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .dns_resolver(Arc::new(crate::web_fetch::PublicResolver))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("Lanting/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let mut at = url;
    for _ in 0..=MAX_HOPS {
        crate::web_fetch::refuse_private_literal(&at)?;
        if let Some(why) = gate.refuse_source(&at) {
            return Err(why);
        }
        if at.scheme() != "https" {
            return Err("it leads to an address that is not https".into());
        }
        let host = at.host_str().unwrap_or("").to_string();
        let mut answer = client
            .get(at.clone())
            .send()
            .await
            .map_err(|e| format!("{host} could not be read: {}", root_cause(&e)))?;
        let status = answer.status();
        if status.is_redirection() {
            let to = answer
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|to| to.to_str().ok())
                .and_then(|to| at.join(to).ok())
                .ok_or_else(|| format!("{host} leads nowhere"))?;
            at = to;
            continue;
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(format!(
                "{host} has nothing there, or it is not public; check the address, and the branch \
                 in it"
            ));
        }
        if !status.is_success() {
            return Err(format!("{host} answered {status}"));
        }
        let mut bytes = Vec::new();
        while let Some(piece) = answer
            .chunk()
            .await
            .map_err(|e| format!("{host} broke off: {}", root_cause(&e)))?
        {
            if bytes.len() + piece.len() > MAX_PACKED_BYTES {
                return Err(format!(
                    "it is over {} MB; give the folder's own archive, or install from a file",
                    MAX_PACKED_BYTES / (1024 * 1024)
                ));
            }
            bytes.extend_from_slice(&piece);
        }
        return Ok(bytes);
    }
    Err(format!("it leads on more than {MAX_HOPS} times"))
}

fn root_cause(e: &dyn std::error::Error) -> String {
    let mut at = e;
    while let Some(source) = at.source() {
        at = source;
    }
    at.to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt as _;

    const TEA: &str = "---\nname: Tea time\ndescription: brewing\n---\nRun scripts/boil.sh.";

    fn zipped(files: &[(&str, &str, u32)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (path, text, mode) in files {
            let options = zip::write::SimpleFileOptions::default().unix_permissions(*mode);
            zip.start_file(*path, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn tarred(files: &[(&str, &str, u32)], link: Option<&str>) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (path, text, mode) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(*mode);
            // As written, `..` and all.
            header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_cksum();
            tar.append(&header, text.as_bytes()).unwrap();
        }
        if let Some(path) = link {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            tar.append_link(&mut header, path, "/etc/passwd").unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    struct Case {
        root: tempfile::TempDir,
        user: UserId,
        agent: AgentId,
    }

    impl Case {
        fn new() -> Self {
            Self {
                root: tempfile::tempdir().unwrap(),
                user: UserId::new(),
                agent: AgentId::new(),
            }
        }

        fn stage(&self, name: &str, bytes: &[u8]) -> Result<StagedView, String> {
            let root = self.root.path();
            let gate = Gate::of(&root.join("shared"), false);
            stage(
                self.user,
                Some(self.agent),
                root,
                &gate,
                name,
                name,
                bytes,
                None,
            )
        }

        fn install(&self, id: &str, chosen: Chosen) -> Outcome {
            let gate = Gate::of(&self.root.path().join("shared"), false);
            let root = self.root.path();
            install(self.user, Some(self.agent), root, &gate, id, &[chosen])
                .unwrap()
                .unwrap()
                .0
                .remove(0)
        }

        fn text(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(self.root.path().join(path)).ok()
        }
    }

    fn choose(index: usize) -> Chosen {
        Chosen {
            index,
            name: None,
            description: None,
            replace: None,
        }
    }

    #[test]
    fn a_package_is_shown_then_installed_as_it_was_shown() {
        let files = [
            ("repo/tea/SKILL.md", TEA, 0o644),
            ("repo/tea/scripts/boil.sh", "boil", 0o755),
            ("repo/cup/skill.md", "# Cups\n\nTake one.", 0o644),
            ("repo/README.md", "read", 0o644),
        ];
        for bytes in [zipped(&files), tarred(&files, Some("repo/tea/link"))] {
            let case = Case::new();
            let shown = case.stage("x.bin", &bytes).unwrap();
            assert_eq!(shown.skills.len(), 2);
            let [cup, tea] = shown.skills.as_slice() else {
                panic!("{shown:?}");
            };
            assert_eq!(tea.name.as_deref(), Some("Tea time"));
            assert_eq!(tea.files.len(), 1);
            assert!(tea.files[0].executable && tea.files[0].path == "scripts/boil.sh");
            assert!(cup.lacks_name && cup.lacks_description && !tea.lacks_name);
            assert_eq!(
                (tea.path.as_str(), cup.path.as_str()),
                ("repo/tea", "repo/cup")
            );
            assert_eq!(cup.name.as_deref(), Some("cup"));
            assert!(!case.root.path().join("skills").exists(), "shown only");

            let done = case.install(&shown.id, choose(tea.index));
            assert_eq!(
                done.installed.unwrap(),
                ("Tea time".into(), "tea-time".into())
            );
            assert_eq!(case.text("skills/tea-time/SKILL.md").unwrap(), TEA);
            let script = case.root.path().join("skills/tea-time/scripts/boil.sh");
            let mode = std::fs::metadata(script).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
            assert!(!case.root.path().join("skills/tea-time/link").exists());

            // One without a description is not installed until it has one.
            let refused = case.install(&shown.id, choose(cup.index));
            assert!(refused.error.unwrap().contains("missing"));
            let done = case.install(
                &shown.id,
                Chosen {
                    name: Some("cup".into()),
                    description: Some("which: cup".into()),
                    ..choose(cup.index)
                },
            );
            assert!(done.error.is_none(), "{done:?}");
            let text = case.text("skills/cup/SKILL.md").unwrap();
            assert_eq!(skill::parse(&text).unwrap().description, "which: cup");
            // Nothing is left aside.
            let left: Vec<_> = std::fs::read_dir(case.root.path())
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            assert_eq!(left, ["skills"]);
        }
    }

    #[test]
    fn one_of_the_same_name_is_replaced_only_when_asked_and_kept_aside() {
        let case = Case::new();
        let old = case.root.path().join("skills/brew");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("SKILL.md"), TEA).unwrap();
        // Another skill is where this one would go.
        let other = case.root.path().join("skills/tea-time");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("SKILL.md"), TEA.replace("Tea time", "Other")).unwrap();
        let newer = TEA.replace("boil", "steep");
        let shown = case.stage("tea.md", newer.as_bytes()).unwrap();
        assert_eq!(shown.skills[0].replaces.as_deref(), Some("brew"));
        let refused = case.install(&shown.id, choose(0));
        assert_eq!(refused.taken.as_deref(), Some("brew"));
        assert_eq!(case.text("skills/brew/SKILL.md").unwrap(), TEA);

        // Only the one it was said to replace.
        let replace = |folder: &str| Chosen {
            replace: Some(folder.into()),
            ..choose(0)
        };
        let refused = case.install(&shown.id, replace("tea-time"));
        assert_eq!(refused.taken.as_deref(), Some("brew"));
        let done = case.install(&shown.id, replace("brew"));
        assert_eq!(done.installed.unwrap().1, "tea-time-2");
        assert_eq!(done.replaced.as_deref(), Some("brew"));
        assert!(case.text("skills/brew/SKILL.md").is_none());
        assert!(
            case.text("skills/tea-time/SKILL.md")
                .unwrap()
                .contains("Other")
        );
        let kept: Vec<_> = std::fs::read_dir(case.root.path().join(".archive"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            std::fs::read_to_string(kept[0].join("SKILL.md")).unwrap(),
            TEA
        );
        assert!(remove(case.root.path(), "tea-time-2").unwrap());
        assert!(!remove(case.root.path(), "tea-time-2").unwrap());
        assert!(remove(case.root.path(), "../x").is_err());
    }

    #[test]
    fn what_is_not_to_be_unpacked_is_refused() {
        let case = Case::new();
        for path in ["../SKILL.md", "a/../../SKILL.md", "a\\b/SKILL.md"] {
            for bytes in [
                zipped(&[(path, TEA, 0o644)]),
                tarred(&[(path, TEA, 0o644)], None),
            ] {
                assert!(case.stage("x.zip", &bytes).is_err(), "{path}");
            }
        }
        // Taken as under the package, as unpackers do.
        let rooted = tarred(&[("/SKILL.md", TEA, 0o644)], None);
        assert_eq!(case.stage("x", &rooted).unwrap().skills.len(), 1);
        for (name, bytes) in [
            ("x.rar", &b"Rar!\x1a\x07\x01\x00"[..]),
            ("x.exe", b"MZ"),
            ("x.zip", b"PK\x03\x04nothing"),
            ("x.gz", b"\x1f\x8bnothing"),
            ("x.md", b"\xff\xfe"),
        ] {
            assert!(case.stage(name, bytes).is_err(), "{name}");
        }
        let none = zipped(&[("a.md", "a", 0o644), ("b.md", "b", 0o644)]);
        assert!(case.stage("x.zip", &none).unwrap_err().contains("SKILL.md"));
        let only = zipped(&[("notes/tea.md", TEA, 0o644), ("notes/a.txt", "a", 0o644)]);
        assert_eq!(case.stage("x.zip", &only).unwrap().skills.len(), 1);

        // A bomb stops at the cap, whatever it says of itself.
        let zeros = "\0".repeat(1024 * 1024);
        let names: Vec<String> = (0..60).map(|n| format!("z{n}")).collect();
        let mut files: Vec<(&str, &str, u32)> = names
            .iter()
            .map(|n| (n.as_str(), zeros.as_str(), 0o644))
            .collect();
        files.push(("SKILL.md", TEA, 0o644));
        for bytes in [zipped(&files), tarred(&files, None)] {
            assert!(bytes.len() < 1024 * 1024);
            let why = case.stage("x", &bytes).unwrap_err();
            assert!(why.contains("over 50 MB"), "{why}");
        }
    }

    #[test]
    fn nothing_is_written_through_the_agents_links_nor_for_another() {
        let case = Case::new();
        let outside = tempfile::tempdir().unwrap();
        let shown = case.stage("tea.md", TEA.as_bytes()).unwrap();
        for (user, agent) in [(UserId::new(), case.agent), (case.user, AgentId::new())] {
            let chosen = [choose(0)];
            let gate = Gate::of(Path::new("/nowhere"), false);
            let root = case.root.path();
            for agent in [Some(agent), None] {
                assert!(install(user, agent, root, &gate, &shown.id, &chosen).is_none());
            }
        }
        let link = case.root.path().join("skills");
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        assert!(case.install(&shown.id, choose(0)).error.is_some());
        std::fs::remove_file(&link).unwrap();
        let archive = case.root.path().join(".archive");
        std::os::unix::fs::symlink(outside.path(), archive).unwrap();
        assert!(case.install(&shown.id, choose(0)).error.is_none());
        assert!(remove(case.root.path(), "tea-time").is_err());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
        assert!(case.text("skills/tea-time/SKILL.md").is_some());

        dismiss(UserId::new(), &shown.id);
        dismiss(case.user, &shown.id);
        let gate = Gate::of(Path::new("/nowhere"), false);
        let root = case.root.path();
        let gone = install(case.user, Some(case.agent), root, &gate, &shown.id, &[]);
        assert!(gone.is_none());
    }

    #[test]
    fn a_folder_of_a_repository_is_taken_alone() {
        let files = [
            ("r-HEAD/skills/tea/SKILL.md", TEA, 0o644),
            ("r-HEAD/skills/teapot/SKILL.md", TEA, 0o644),
            ("r-HEAD/SKILL.md", TEA, 0o644),
        ];
        let package = Package::of("r", &tarred(&files, None)).unwrap();
        let count = |within| skills_of(&package, within).map(|found| found.len());
        let found = skills_of(&package, Some("skills")).unwrap();
        assert_eq!(found[0].path, "skills/tea");
        assert_eq!(count(Some("skills/tea")), Ok(1));
        assert_eq!(count(Some("skills")), Ok(2));
        assert_eq!(count(Some("")), Ok(3));
        assert!(count(Some("none")).is_err());
    }

    #[test]
    fn an_address_is_told_from_how_its_page_is_addressed() {
        let repo = |url: &str, within: &str| Source {
            url: url.parse().unwrap(),
            name: "repository.tar.gz".into(),
            within: Some(within.into()),
        };
        for (given, wanted) in [
            (
                "https://github.com/anthropics/skills",
                repo(
                    "https://codeload.github.com/anthropics/skills/tar.gz/HEAD",
                    "",
                ),
            ),
            (
                " https://github.com/o/r.git ",
                repo("https://codeload.github.com/o/r/tar.gz/HEAD", ""),
            ),
            (
                "https://github.com/o/r/tree/main/skills/a%20b",
                repo("https://codeload.github.com/o/r/tar.gz/main", "skills/a b"),
            ),
            (
                "https://github.com/o/r/blob/v1/tea/SKILL.md?plain=1#L3",
                repo("https://codeload.github.com/o/r/tar.gz/v1", "tea"),
            ),
            (
                "https://gitlab.com/g/sub/r",
                repo("https://gitlab.com/g/sub/r/-/archive/HEAD/r.tar.gz", ""),
            ),
            (
                "https://git.example.org/g/r/-/tree/main/tea",
                repo("https://git.example.org/g/r/-/archive/main/r.tar.gz", "tea"),
            ),
            (
                "https://codeberg.org/o/r",
                repo("https://codeberg.org/o/r/archive/HEAD.tar.gz", ""),
            ),
            (
                "https://codeberg.org/o/r/src/branch/main/tea",
                repo("https://codeberg.org/o/r/archive/main.tar.gz", "tea"),
            ),
        ] {
            assert_eq!(source(given).as_ref(), Ok(&wanted), "{given}");
        }
        for file in [
            "https://example.org/tea.md",
            "https://github.com/o/r/releases/download/v1/tea.zip",
            "https://github.com/o/r/archive/refs/heads/main.zip",
            "https://example.org/a/b/tea.tar.gz?x=1",
        ] {
            let found = source(file).unwrap();
            assert_eq!(found.url.as_str(), file);
            assert!(found.within.is_none());
        }
        for (page, file) in [
            (
                "https://github.com/o/r/blob/main/notes/tea.md?plain=1",
                "https://github.com/o/r/raw/main/notes/tea.md",
            ),
            (
                "https://gitlab.com/g/s/r/-/blob/main/pack.zip",
                "https://gitlab.com/g/s/r/-/raw/main/pack.zip",
            ),
            (
                "https://codeberg.org/o/r/src/branch/main/tea.md",
                "https://codeberg.org/o/r/raw/branch/main/tea.md",
            ),
        ] {
            let found = source(page).unwrap();
            assert_eq!((found.url.as_str(), found.within), (file, None));
        }
        for bad in [
            "tea",
            "http://github.com/o/r",
            "https://user:pw@github.com/o/r",
            "https://github.com/o",
            "https://github.com/o/r/issues",
            "https://example.org/",
            "file:///etc/passwd",
        ] {
            assert!(source(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_does_not_show_is_told_and_no_name_has_it() {
        let case = Case::new();
        let hidden = TEA.replace("boil.sh.", "boil.sh.\u{e0069}\u{e0067}\u{202e}");
        let shown = case.stage("tea.md", hidden.as_bytes()).unwrap();
        let tea = &shown.skills[0];
        assert_eq!(tea.unseen, 3);
        assert!(tea.text.ends_with("boil.sh.<U+E0069><U+E0067><U+202E>"));
        // Installed as it came, not as it was shown.
        case.install(&shown.id, choose(0));
        assert_eq!(case.text("skills/tea-time/SKILL.md").unwrap(), hidden);
        let escaped = TEA.replace("brewing", "\"brew\\u202eing\"");
        let shown = case.stage("tea.md", escaped.as_bytes()).unwrap();
        assert_eq!(shown.skills[0].unseen, 1);
        assert_eq!(
            shown.skills[0].description.as_deref(),
            Some("brew<U+202E>ing")
        );
        for name in [
            "run\u{202e}txt.sh",
            "a\u{200b}",
            "\u{feff}a",
            "a\nb",
            "a\tb",
            "a\rb",
        ] {
            let bytes = zipped(&[("SKILL.md", TEA, 0o644), (name, "", 0o644)]);
            assert!(case.stage("x.zip", &bytes).is_err(), "{name:?}");
        }
    }

    #[test]
    fn one_blocked_by_its_hash_is_not_let_in_by_what_it_lacked() {
        let case = Case::new();
        let shared = case.root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        let bare = "# Tea\n\nBoil it.";
        let rules = |text: &str| std::fs::write(shared.join("rules.toml"), text).unwrap();
        let complete = Chosen {
            name: Some("tea".into()),
            description: Some("d".into()),
            ..choose(0)
        };
        // Blocked after it was shown.
        let before = case.stage("tea.md", bare.as_bytes()).unwrap();
        assert!(before.skills[0].problem.is_none() && before.skills[0].sha256.is_none());
        rules(&format!(
            "[[blocked]]\nsha256 = \"{}\"",
            skill::hash(bare.as_bytes())
        ));
        let refused = case.install(&before.id, complete.clone());
        assert!(refused.error.unwrap().contains("blocked"));
        let shown = case.stage("tea.md", bare.as_bytes()).unwrap();
        assert!(shown.skills[0].problem.is_some());
        rules("[[blocked]]\nname = \"tea\"");
        let refused = case.install(&shown.id, complete.clone());
        assert!(refused.error.unwrap().contains("blocked"));
        rules("");
        let shown = case.stage("tea.md", bare.as_bytes()).unwrap();
        assert!(case.install(&shown.id, complete).installed.is_some());
        let archive = case.root.path().join(".archive");
        assert!(remove(case.root.path(), "tea").unwrap());
        let mode = std::fs::metadata(archive).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn two_of_one_name_are_not_installed_over_each_other() {
        let case = Case::new();
        let bytes = zipped(&[("a/SKILL.md", TEA, 0o644), ("b/SKILL.md", TEA, 0o644)]);
        let shown = case.stage("x.zip", &bytes).unwrap();
        let both = [
            choose(0),
            Chosen {
                replace: Some("tea-time".into()),
                ..choose(1)
            },
        ];
        let gate = Gate::of(Path::new("/nowhere"), false);
        let root = case.root.path();
        let (done, origin) = install(case.user, Some(case.agent), root, &gate, &shown.id, &both)
            .unwrap()
            .unwrap();
        assert!(done[0].installed.is_some());
        assert!(done[1].error.as_ref().unwrap().contains("another"));
        assert_eq!((origin.from.as_str(), origin.sha256.len()), ("x.zip", 64));
        assert!(!case.root.path().join(".archive").exists());
    }

    #[test]
    fn a_zip_of_very_many_is_refused_before_it_is_read() {
        let count = MAX_FILES * 2 + 1;
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for n in 0..count {
            let options = zip::write::SimpleFileOptions::default();
            zip.add_directory(format!("{n}/"), options).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        assert_eq!(zip_entries(&bytes), Some(count));
        // One that says where its count is instead.
        let end = bytes.len() - 22;
        let mut other = bytes[..end].to_vec();
        other.extend(b"PK\x06\x07");
        other.extend([0; 16]);
        other.extend(&bytes[end..]);
        assert_eq!(zip_entries(&other), Some(usize::MAX));
        assert!(Package::of("x.zip", &bytes).unwrap_err().contains("over"));
    }

    #[tokio::test]
    async fn nothing_private_is_downloaded() {
        for url in [
            "https://127.0.0.1/x.zip",
            "https://[::1]/x.zip",
            "https://169.254.169.254/latest",
            "https://localhost/x.zip",
        ] {
            let gate = Gate::of(Path::new("/nowhere"), false);
            assert!(
                download(url.parse().unwrap(), &gate).await.is_err(),
                "{url}"
            );
        }
    }
}
