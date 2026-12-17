//! Skills for every agent, and the rules on which skills agents may use
//! (issue #447): a directory of the gateway's that each agent has read-only,
//! with the skills' folders in `skills/`, as in a workspace, and the rules in
//! `rules.toml`. Agents look at it before each turn, so a change holds from
//! the next message on.
//!
//! The operator's: from the dashboard, or, with `trust_header`, where no one
//! there is above a team, by hand on the host. So the files are what counts,
//! and are read anew each time.

use std::path::{Path, PathBuf};

use lanting_core::skill::{self, MAX_RULES_BYTES, RULES_FILE, Rules, SHARED_DIR};
use serde::Serialize;
use tracing::warn;
use url::Url;

use crate::agent_files::WorkspaceDir;

/// Entries of `skills/` read.
const MAX_SKILLS: usize = 500;
/// One change of the rules at a time.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Where it is for a gateway with its database at `db_path`.
#[must_use]
pub fn dir_for(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(SHARED_DIR)
}

/// Make [`dir_for`] `db_path`, for agents of any user id to read, unless it
/// is there: the directory itself, where a link leads to it. One the operator
/// keeps may not be the gateway's to change; then it is only said what is
/// wrong with it.
///
/// # Errors
///
/// When there is none, and it cannot be made.
pub fn prepare(db_path: &Path) -> std::io::Result<PathBuf> {
    let dir = dir_for(db_path);
    std::fs::create_dir_all(&dir)?;
    let dir = std::fs::canonicalize(dir)?;
    let made = WorkspaceDir::open(&dir).and_then(|shared| {
        shared.open_up()?;
        shared.create_subdir_if_missing("skills")?;
        match shared.subdir("skills")? {
            Some(skills) => skills.open_up(),
            None => Ok(()),
        }
    });
    if let Err(e) = made {
        warn!(
            dir = %dir.display(),
            error = %e,
            "the skills for every agent may not be there for agents to read"
        );
    }
    Ok(dir)
}

/// The rules in `dir`, and the version of their file; none when there is
/// none.
///
/// # Errors
///
/// When they cannot be read, in words for the operator.
pub fn rules(dir: &Path) -> Result<(Rules, String), String> {
    let failed = |e: std::io::Error| format!("{RULES_FILE} cannot be read: {e}");
    let shared = match WorkspaceDir::open(dir) {
        Ok(shared) => shared,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(failed(e)),
    };
    let Some(bytes) = shared
        .read_bytes(RULES_FILE, MAX_RULES_BYTES)
        .map_err(failed)?
    else {
        return Ok(Default::default());
    };
    let version = skill::hash(&bytes);
    let text = String::from_utf8(bytes).map_err(|_| format!("{RULES_FILE} is not UTF-8 text"))?;
    let rules = Rules::parse(&text).map_err(|e| format!("{RULES_FILE} cannot be read: {e}"))?;
    Ok((rules, version))
}

/// Write `rules` in `dir` when their file is still `version`; whether it
/// was.
///
/// # Errors
///
/// When they are none, or cannot be written.
pub fn set_rules(dir: &Path, version: &str, mut rules: Rules) -> Result<bool, String> {
    rules.tidy()?;
    let now = chrono::Utc::now().format("%Y-%m-%d").to_string();
    for entry in rules.blocked.iter_mut().chain(&mut rules.allowed) {
        entry.at.get_or_insert_with(|| now.clone());
    }
    let text = rules.text()?;
    if text.len() as u64 > MAX_RULES_BYTES {
        return Err("the list is too long".into());
    }
    // Not one that would not read back, and let nothing in.
    if Rules::parse(&text).as_ref() != Ok(&rules) {
        return Err("one of the entries cannot be written as it is".into());
    }
    let _writing = WRITING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // What is there and cannot be read is the operator's to mend by hand.
    if self::rules(dir)?.1 != version {
        return Ok(false);
    }
    let failed = |e: std::io::Error| format!("{RULES_FILE} cannot be written: {e}");
    let shared = WorkspaceDir::open(dir).map_err(failed)?;
    let part = format!(".rules-{}", uuid::Uuid::now_v7().simple());
    shared
        .create_with_mode(&part, text.as_bytes(), 0o644)
        .map_err(failed)?;
    std::fs::rename(dir.join(&part), dir.join(RULES_FILE)).map_err(|e| {
        let _ = std::fs::remove_file(dir.join(&part));
        failed(e)
    })?;
    Ok(true)
}

/// What is let into an agent, or among the skills for every agent.
#[derive(Debug)]
pub struct Gate {
    rules: Result<Rules, String>,
    /// The names of the skills for every agent, when it is one agent's.
    given: Vec<String>,
    for_all: bool,
}

impl Gate {
    /// That of the rules in `dir`; `for_all` for the skills there.
    #[must_use]
    pub fn of(dir: &Path, for_all: bool) -> Self {
        Self {
            rules: rules(dir).map(|(rules, _)| rules),
            given: if for_all {
                Vec::new()
            } else {
                list(dir).into_iter().filter_map(|s| s.name).collect()
            },
            for_all,
        }
    }

    /// Why a skill `name`, with this SKILL.md, is not to be installed.
    #[must_use]
    pub fn refuse(&self, name: &str, skill_md: &[u8]) -> Option<String> {
        let rules = match &self.rules {
            Ok(rules) => rules,
            Err(why) => return Some(format!("nothing is installed until it can be: {why}")),
        };
        if let Some(why) = rules.refuse(name, &skill::hash(skill_md), self.for_all) {
            return Some(why);
        }
        self.given.iter().any(|n| n == name).then(|| {
            "the administrator gives every agent a skill of this name, which is used instead".into()
        })
    }

    /// Why a skill whose SKILL.md is `lacking` a name or a description is not
    /// to be installed, given them: what comes of it has another hash, which
    /// the rules do not know.
    #[must_use]
    pub fn refuse_lacking(&self, name: &str, lacking: &[u8]) -> Option<String> {
        self.refuse(name, lacking).or_else(|| {
            let only = self.rules.as_ref().is_ok_and(|rules| rules.only_allowed);
            (only && !self.for_all).then(|| {
                "the administrator lets only certain skills be used, and this one, given what it \
                 lacks, is another than the one allowed"
                    .into()
            })
        })
    }

    /// Why nothing is to be installed from `address`.
    #[must_use]
    pub fn refuse_source(&self, address: &Url) -> Option<String> {
        match &self.rules {
            Ok(rules) => rules.refuse_source(address),
            Err(why) => Some(why.clone()),
        }
    }
}

/// A folder of the skills for every agent.
#[derive(Debug, Serialize)]
pub struct SharedSkill {
    pub dir: String,
    /// `None` when it is not a skill.
    pub name: Option<String>,
    pub description: Option<String>,
    pub sha256: Option<String>,
    /// Why no agent uses it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The skills for every agent in `dir`, by folder.
#[must_use]
pub fn list(dir: &Path) -> Vec<SharedSkill> {
    let rules = rules(dir).map(|(rules, _)| rules).unwrap_or_default();
    let found = WorkspaceDir::open(dir)
        .and_then(|shared| shared.subdir("skills"))
        .ok()
        .flatten();
    let Some(skills) = found else {
        return Vec::new();
    };
    let entries = skills.entries(MAX_SKILLS).map_or(Vec::new(), |(e, _)| e);
    let mut folders: Vec<String> = entries.into_iter().map(|(folder, _)| folder).collect();
    folders.sort();
    let mut names = std::collections::HashSet::new();
    folders
        .into_iter()
        .map(|folder| {
            let mut told = SharedSkill {
                dir: folder,
                name: None,
                description: None,
                sha256: None,
                problem: None,
            };
            match skill_in(&skills, &told.dir) {
                Err(why) => told.problem = Some(why),
                Ok((skill, sha256)) => {
                    told.problem = rules
                        .refuse(&skill.name, &sha256, true)
                        .or_else(|| unreadable(&dir.join("skills").join(&told.dir)));
                    if told.problem.is_none() && !names.insert(skill.name.clone()) {
                        told.problem = Some("another folder has a skill of this name".into());
                    }
                    told.name = Some(skill.name);
                    told.description = Some(skill.description);
                    told.sha256 = Some(sha256);
                }
            }
            told
        })
        .collect()
}

/// Why agents, which run as other users, cannot read the skill in `dir`.
fn unreadable(dir: &Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt as _;
    let lacks = |path: &Path, bits: u32| {
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & bits != bits)
    };
    (lacks(dir, 0o005) || lacks(&dir.join("SKILL.md"), 0o004)).then(|| {
        format!(
            "agents that run as other users cannot read it: chmod -R a+rX {}",
            dir.display()
        )
    })
}

/// What in `dir` agents that run as other users than the gateway's cannot
/// read, as those of a gateway run as root do.
#[must_use]
pub fn closed(dir: &Path) -> Option<String> {
    use std::os::unix::fs::PermissionsExt as _;
    [
        (dir.to_path_buf(), 0o005),
        (dir.join("skills"), 0o005),
        (dir.join(RULES_FILE), 0o004),
    ]
    .into_iter()
    .find(|(path, bits)| {
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & bits != *bits)
    })
    .map(|(path, _)| path.display().to_string())
}

/// The skill in folder `dir` of `skills`, and its hash.
fn skill_in(skills: &WorkspaceDir, dir: &str) -> Result<(skill::Skill, String), String> {
    let bytes = skills
        .subdir(dir)
        .and_then(|dir| match dir {
            Some(dir) => dir.read_bytes("SKILL.md", skill::MAX_FILE_BYTES),
            None => Ok(None),
        })
        .map_err(|e| format!("SKILL.md cannot be read: {e}"))?
        .ok_or("there is no SKILL.md in it")?;
    let hash = skill::hash(&bytes);
    let text = String::from_utf8(bytes).map_err(|_| "SKILL.md is not UTF-8 text")?;
    let skill = skill::parse(&text).map_err(|e| e.to_string())?;
    Ok((skill, hash))
}

/// The hashes of the skills in `dirs` of `workspace`, an agent's: `None` for
/// one that cannot be read.
#[must_use]
pub fn hashes(workspace: &Path, dirs: &[Option<String>]) -> Vec<Option<String>> {
    let skills = WorkspaceDir::open(workspace)
        .and_then(|ws| ws.subdir("skills"))
        .ok()
        .flatten();
    dirs.iter()
        .map(|dir| Some(skill_in(skills.as_ref()?, dir.as_deref()?).ok()?.1))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use lanting_core::skill::{Entry, Mark};

    fn entry(mark: Mark) -> Entry {
        Entry {
            mark,
            reason: String::new(),
            at: None,
        }
    }

    #[test]
    fn rules_are_written_over_what_was_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("lanting.db");
        let dir = dir_for(&db);
        assert_eq!(rules(&dir).unwrap(), (Rules::default(), String::new()));
        let mode = |of: &Path| std::fs::metadata(of).unwrap().permissions().mode() & 0o7777;
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o2770)).unwrap();
        let dir = prepare(&db).unwrap();
        // What is missing is given, and no more taken.
        assert_eq!(mode(&dir), 0o2775);
        assert!(dir.join("skills").is_dir());
        let blocked = Rules {
            blocked: vec![entry(Mark::Name(" Tea ".into()))],
            ..Rules::default()
        };
        assert!(set_rules(&dir, "", blocked.clone()).unwrap());
        let (read, version) = rules(&dir).unwrap();
        assert_eq!(read.blocked[0].mark, Mark::Name("Tea".into()));
        assert!(read.blocked[0].at.is_some());
        assert!(
            !set_rules(&dir, "", blocked.clone()).unwrap(),
            "changed since"
        );
        assert!(set_rules(&dir, &version, Rules::default()).unwrap());
        // What was written by hand and cannot be read stays, and lets
        // nothing in.
        std::fs::write(dir.join(RULES_FILE), "only_allowed = maybe").unwrap();
        assert!(set_rules(&dir, "", blocked).is_err());
        let gate = Gate::of(&dir, false);
        assert!(gate.refuse("a", b"x").is_some());
        assert!(
            gate.refuse_source(&"https://example.org/".parse().unwrap())
                .is_some()
        );
        let wrong = Rules {
            allowed: vec![entry(Mark::Sha256("abc".into()))],
            ..Rules::default()
        };
        assert!(set_rules(&dir, "", wrong).is_err());
    }

    #[test]
    fn the_gate_holds_for_names_and_texts() {
        let root = tempfile::tempdir().unwrap();
        // A link leads to where it is kept.
        let kept = root.path().join("kept");
        std::fs::create_dir(&kept).unwrap();
        std::os::unix::fs::symlink(&kept, root.path().join(SHARED_DIR)).unwrap();
        let dir = prepare(&root.path().join("lanting.db")).unwrap();
        assert_eq!(dir, std::fs::canonicalize(&kept).unwrap());
        let text = "---\nname: tea\ndescription: d\n---\nBoil it.";
        std::fs::create_dir(dir.join("skills/t")).unwrap();
        std::fs::write(dir.join("skills/t/SKILL.md"), text).unwrap();
        std::fs::create_dir(dir.join("skills/empty")).unwrap();
        let listed = list(&dir);
        assert_eq!(listed.len(), 2);
        assert!(listed[0].problem.is_some() && listed[0].name.is_none());
        assert_eq!(listed[1].name.as_deref(), Some("tea"));
        assert!(listed[1].problem.is_none());
        // Its name is taken in an agent, and may be replaced here.
        assert!(Gate::of(&dir, false).refuse("tea", b"x").is_some());
        assert!(Gate::of(&dir, true).refuse("tea", b"x").is_none());
        assert!(closed(&dir).is_none());
        let shut = || std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(dir.join("skills"), shut()).unwrap();
        assert!(closed(&dir).unwrap().ends_with("skills"));
        std::fs::set_permissions(dir.join("skills/t"), shut()).unwrap();
        assert!(list(&dir)[1].problem.as_ref().unwrap().contains("chmod"));

        let only = Rules {
            only_allowed: true,
            blocked: vec![
                entry(Mark::Sha256(skill::hash(b"bad"))),
                entry(Mark::Source("github.com/mallory".into())),
            ],
            allowed: vec![entry(Mark::Sha256(skill::hash(b"good")))],
        };
        assert!(set_rules(&dir, "", only).unwrap());
        let (one, all) = (Gate::of(&dir, false), Gate::of(&dir, true));
        assert!(one.refuse("x", b"good").is_none());
        assert!(one.refuse("x", b"other").is_some());
        assert!(all.refuse("x", b"other").is_none());
        assert!(one.refuse_lacking("x", b"good").is_some());
        assert!(all.refuse_lacking("x", b"other").is_none());
        assert!(all.refuse_lacking("x", b"bad").is_some());
        assert!(all.refuse("x", b"bad").is_some());
        let address = "https://github.com/mallory/x".parse().unwrap();
        assert!(all.refuse_source(&address).is_some());
        let of_tea = hashes(&dir, &[Some("t".into()), Some("empty".into()), None]);
        assert_eq!(of_tea, [Some(skill::hash(text.as_bytes())), None, None]);
    }
}
