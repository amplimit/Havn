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

use havn_core::skill::{self, MAX_RULES_BYTES, RULES_FILE, Rules, SHARED_DIR};
use serde::Serialize;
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

/// Make `dir`, for agents of any user id to read.
///
/// # Errors
///
/// When it cannot be.
pub fn prepare(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let shared = WorkspaceDir::open(dir)?;
    shared.set_mode(0o755)?;
    shared.create_subdir_if_missing("skills")?;
    if let Some(skills) = shared.subdir("skills")? {
        skills.set_mode(0o755)?;
    }
    Ok(())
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
    std::fs::rename(dir.join(&part), dir.join(RULES_FILE)).map_err(failed)?;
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
                    told.problem = rules.refuse(&skill.name, &sha256, true);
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
    use havn_core::skill::{Entry, Mark};

    fn entry(mark: Mark) -> Entry {
        Entry {
            mark,
            reason: String::new(),
            at: None,
        }
    }

    #[test]
    fn rules_are_written_over_what_was_read_only() {
        let root = tempfile::tempdir().unwrap();
        let dir = dir_for(&root.path().join("havn.db"));
        assert_eq!(rules(&dir).unwrap(), (Rules::default(), String::new()));
        prepare(&dir).unwrap();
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
        let dir = root.path().join(SHARED_DIR);
        prepare(&dir).unwrap();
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
        assert!(all.refuse("x", b"bad").is_some());
        let address = "https://github.com/mallory/x".parse().unwrap();
        assert!(all.refuse_source(&address).is_some());
        let of_tea = hashes(&dir, &[Some("t".into()), Some("empty".into()), None]);
        assert_eq!(of_tea, [Some(skill::hash(text.as_bytes())), None, None]);
    }
}
