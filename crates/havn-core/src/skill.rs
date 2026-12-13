//! The format of a skill's `SKILL.md`: YAML front matter between `---`
//! lines, then Markdown. Read by the agent's runtime, which uses skills, and
//! by the gateway, which installs them (issue #442).

use std::fmt;

use serde::de::{
    Deserializer, EnumAccess, IgnoredAny, MapAccess, SeqAccess, VariantAccess, Visitor,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

/// Hermes-derived per-skill body cap (spec §9.3, §1.5 compatibility row).
pub const MAX_BODY_BYTES: usize = 100 * 1024;
/// Largest front matter read, and how deep lists and maps may go in it: what
/// reads YAML takes a time that grows with the square of its brackets.
const MAX_FRONT_BYTES: usize = 16 * 1024;
const MAX_NESTING: usize = 64;
/// Largest SKILL.md read: a body, and room for its front matter.
pub const MAX_FILE_BYTES: u64 = MAX_BODY_BYTES as u64 + 64 * 1024;
/// Triggers read of one skill.
const MAX_TRIGGERS: usize = 100;

/// What a `SKILL.md` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub user_invocable: bool,
    pub triggers: Vec<String>,
    pub body: String,
}

/// Why a text is not a `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotASkill {
    #[error("missing frontmatter: SKILL.md must start with `---`")]
    MissingFrontmatter,
    #[error("unterminated frontmatter: missing closing `---`")]
    UnterminatedFrontmatter,
    #[error("frontmatter exceeds {MAX_FRONT_BYTES} bytes or is nested over {MAX_NESTING} deep")]
    FrontmatterTooLarge,
    #[error("invalid frontmatter YAML: {0}")]
    InvalidYaml(String),
    #[error("missing required field: {0}")]
    MissingField(&'static str),
    #[error("body exceeds {MAX_BODY_BYTES} bytes (got {0})")]
    BodyTooLarge(usize),
}

#[derive(Debug, Deserialize)]
struct FrontMatter {
    name: Option<String>,
    description: Option<String>,
    #[serde(default)]
    version: Version,
    #[serde(rename = "user-invocable", default)]
    user_invocable: Option<bool>,
    #[serde(default)]
    triggers: Triggers,
}

/// Text, or a number: many write `version: 1.0`. Anything else is no
/// version, and is not kept: a few aliases of aliases in a small file would
/// be gigabytes as a value.
#[derive(Debug, Default)]
struct Version(Option<String>);

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Version;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a version")
            }
            fn visit_str<E>(self, v: &str) -> Result<Version, E> {
                Ok(Version(Some(v.into())))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Version, E> {
                Ok(Version(Some(v.to_string())))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Version, E> {
                Ok(Version(Some(v.to_string())))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Version, E> {
                Ok(Version(Some(serde_norway::Number::from(v).to_string())))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Version, E> {
                Ok(Version(None))
            }
            fn visit_unit<E>(self) -> Result<Version, E> {
                Ok(Version(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Version, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Version(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Version, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Version(None))
            }
            // With a tag, `!v 1`: as without.
            fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Version, A::Error> {
                data.variant::<IgnoredAny>()?.1.newtype_variant()
            }
        }
        from.deserialize_any(Read)
    }
}

/// Up to [`MAX_TRIGGERS`] texts; the rest are not read, for the same reason.
#[derive(Debug, Default)]
struct Triggers(Vec<String>);

impl<'de> Deserialize<'de> for Triggers {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Triggers;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of texts")
            }
            fn visit_unit<E>(self) -> Result<Triggers, E> {
                Ok(Triggers::default())
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Triggers, A::Error> {
                let mut texts = Vec::new();
                while texts.len() < MAX_TRIGGERS {
                    let Some(text) = seq.next_element::<String>()? else {
                        return Ok(Triggers(texts));
                    };
                    texts.push(text);
                }
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Triggers(texts))
            }
            fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Triggers, A::Error> {
                data.variant::<IgnoredAny>()?.1.newtype_variant()
            }
        }
        from.deserialize_any(Read)
    }
}

/// The front matter of `content` and what is after it.
fn split(content: &str) -> Result<(&str, &str), NotASkill> {
    let after_open = content
        .trim_start_matches('\u{feff}')
        .strip_prefix("---\n")
        .or_else(|| {
            content
                .trim_start_matches('\u{feff}')
                .strip_prefix("---\r\n")
        })
        .ok_or(NotASkill::MissingFrontmatter)?;
    let mut at = 0;
    for line in after_open.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Ok((&after_open[..at], &after_open[at + line.len()..]));
        }
        at += line.len();
    }
    Err(NotASkill::UnterminatedFrontmatter)
}

/// The fields of the front matter `front`.
fn fields(front: &str) -> Result<FrontMatter, NotASkill> {
    // In a text too, which is rare enough: telling them apart is YAML's.
    let mut open = 0usize;
    let deep = front.bytes().any(|b| {
        match b {
            b'[' | b'{' => open += 1,
            b']' | b'}' => open = open.saturating_sub(1),
            _ => {}
        }
        open > MAX_NESTING
    });
    // `- - - a` and `? ? ? a` on one line nest as well.
    let dashes = front.lines().any(|line| {
        let marks = line
            .split_ascii_whitespace()
            .take_while(|word| matches!(*word, "-" | "?" | ":"))
            .count();
        marks > MAX_NESTING
    });
    if front.len() > MAX_FRONT_BYTES || deep || dashes {
        return Err(NotASkill::FrontmatterTooLarge);
    }
    serde_norway::from_str(front).map_err(|e| NotASkill::InvalidYaml(e.to_string()))
}

/// Read a `SKILL.md`. Either line ending is taken; keys other than those
/// of [`Skill`] (a licence, vendors' metadata) are let be.
///
/// # Errors
///
/// When `content` is not one, or its body is too long.
pub fn parse(content: &str) -> Result<Skill, NotASkill> {
    let (front, after) = split(content)?;
    let body = after.lines().collect::<Vec<_>>().join("\n");
    let body = body.trim_start().to_string();
    if body.len() > MAX_BODY_BYTES {
        return Err(NotASkill::BodyTooLarge(body.len()));
    }
    let front = fields(front)?;
    let given = |field: Option<String>, name: &'static str| {
        field
            .filter(|text| !text.trim().is_empty())
            .ok_or(NotASkill::MissingField(name))
    };
    Ok(Skill {
        name: given(front.name, "name")?,
        description: given(front.description, "description")?,
        version: front.version.0,
        user_invocable: front.user_invocable.unwrap_or(false),
        triggers: front.triggers.0,
        body,
    })
}

/// Which of the name and the description `content` lacks; `None` when its
/// front matter cannot be read.
#[must_use]
pub fn lacks(content: &str) -> Option<(bool, bool)> {
    let Ok((front, _)) = split(content) else {
        return Some((true, true));
    };
    let front = fields(front).ok()?;
    let missing = |field: Option<String>| field.is_none_or(|text| text.trim().is_empty());
    Some((missing(front.name), missing(front.description)))
}

/// `content` with the name and description its front matter lacks, or with
/// one of these two when it has none; the rest as it is. Not every way to
/// write an empty one is known here: what comes may still not be a skill.
#[must_use]
pub fn complete(content: &str, name: &str, description: &str) -> String {
    let Ok((front, _)) = split(content) else {
        return format!(
            "---\nname: {}\ndescription: {}\n---\n\n{}",
            yaml(name),
            yaml(description),
            content.trim_start_matches('\u{feff}')
        );
    };
    let (no_name, no_description) = lacks(content).unwrap_or_default();
    let mut lines = String::new();
    let mut kept = front.to_string();
    for (key, missing, value) in [
        ("name", no_name, name),
        ("description", no_description, description),
    ] {
        if missing {
            // An empty one goes, or the key would be there twice.
            kept = without(&kept, key);
            lines.push_str(&format!("{key}: {}\n", yaml(value)));
        }
    }
    let start = front.as_ptr() as usize - content.as_ptr() as usize;
    format!(
        "{}{lines}{kept}{}",
        &content[..start],
        &content[start + front.len()..]
    )
}

/// The front matter `front` without `key` and the lines of its value.
fn without(front: &str, key: &str) -> String {
    let is_key = |line: &str| {
        let rest = ["", "\"", "'"].into_iter().find_map(|quote| {
            line.strip_prefix(quote)?
                .strip_prefix(key)?
                .strip_prefix(quote)
        });
        rest.is_some_and(|rest| rest.trim_start_matches([' ', '\t']).starts_with(':'))
    };
    let mut within = false;
    front
        .split_inclusive('\n')
        .filter(|line| {
            within = is_key(line) || (within && line.starts_with([' ', '\t']));
            !within
        })
        .collect()
}

/// Whether `c`, between `before` and `after`, does not show, or changes how
/// what is around it shows: a person does not see it, a model reads it.
/// What joins two letters or pictures is let be where it does.
fn unseen(before: Option<char>, c: char, after: Option<char>) -> bool {
    // A picture or another sign, not a letter.
    let sign = |c: Option<char>| {
        c.is_some_and(|c| {
            !c.is_ascii()
                && !c.is_whitespace()
                // Letters by their kind, pictures by their use.
                && (!c.is_alphanumeric()
                    || matches!(c, '\u{2139}' | '\u{24c2}' | '\u{1f170}'..='\u{1f189}'))
                && !unseen(None, c, None)
        })
    };
    // Those, and the letters of scripts that are written with joiners.
    let joins = |c: Option<char>| {
        sign(c)
            || c.is_some_and(|c| {
                matches!(c, '\u{590}'..='\u{109f}' | '\u{1780}'..='\u{18af}') && c.is_alphanumeric()
            })
    };
    match c {
        '\n' | '\r' | '\t' => false,
        // Zero-width joiners, of Persian, Indic scripts and emoji. One may
        // come after the sign that makes a picture of a symbol.
        '\u{200c}' | '\u{200d}' => !(joins(before) || before == Some('\u{fe0f}')) || !joins(after),
        // As text or as a picture.
        '\u{fe0e}' | '\u{fe0f}' => {
            !(sign(before) || before.is_some_and(|b| b.is_ascii_digit() || "#*".contains(b)))
        }
        c => {
            c.is_control()
                || matches!(
                    c,
                    '\u{ad}'
                        | '\u{34f}'
                        | '\u{61c}'
                        | '\u{115f}'
                        | '\u{1160}'
                        | '\u{17b4}'
                        | '\u{17b5}'
                        | '\u{180b}'..='\u{180f}'
                        | '\u{200b}'..='\u{200f}'
                        | '\u{2028}'..='\u{202e}'
                        | '\u{2060}'..='\u{206f}'
                        | '\u{2800}'
                        | '\u{3164}'
                        | '\u{fe00}'..='\u{fe0f}'
                        | '\u{feff}'
                        | '\u{ffa0}'
                        | '\u{fff0}'..='\u{fffb}'
                        | '\u{1bca0}'..='\u{1bca3}'
                        | '\u{1d173}'..='\u{1d17a}'
                        | '\u{e0000}'..='\u{e0fff}'
                        // Of no meaning but to those who agreed on one.
                        | '\u{e000}'..='\u{f8ff}'
                        | '\u{f0000}'..='\u{10ffff}'
                )
                || u32::from(c) & 0xfffe == 0xfffe
        }
    }
}

/// `text` with what does not show in it written out, as `<U+202E>`, and how
/// many characters that were. A byte order mark at its start is none.
#[must_use]
pub fn shown(text: &str) -> (String, usize) {
    /// Of those in a row, how many are written out.
    const IN_A_ROW: usize = 8;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    let (mut count, mut row) = (0, 0);
    let mut before = None;
    let mut chars = text.chars().peekable();
    let ends = |out: &mut String, row: usize| {
        if row > IN_A_ROW {
            out.push_str(&format!("<+{}>", row - IN_A_ROW));
        }
    };
    while let Some(c) = chars.next() {
        if unseen(before, c, chars.peek().copied()) {
            count += 1;
            row += 1;
            if row <= IN_A_ROW {
                out.push_str(&format!("<U+{:04X}>", u32::from(c)));
            }
        } else {
            ends(&mut out, row);
            row = 0;
            out.push(c);
        }
        before = Some(c);
    }
    ends(&mut out, row);
    (out, count)
}

/// `text` as a YAML value: as it is when plain words, else quoted.
#[must_use]
pub fn yaml(text: &str) -> String {
    let plain = text.starts_with(char::is_alphabetic)
        && !text.ends_with(' ')
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '/' | '(' | ')'))
        && !["true", "false", "null", "yes", "no", "on", "off", "y", "n"]
            .contains(&text.to_ascii_lowercase().as_str());
    if plain {
        return text.to_string();
    }
    // A JSON string is a YAML one, but for what YAML does not print.
    let mut out = String::new();
    for c in serde_json::Value::from(text).to_string().chars() {
        match c {
            '\u{7f}'..='\u{9f}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{feff}'
            | '\u{fffe}'
            | '\u{ffff}' => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out
}

/// The hash a skill is told by in [`Rules`]: the SHA-256 of its SKILL.md, as
/// `sha256sum` gives it.
#[must_use]
pub fn hash(skill_md: &[u8]) -> String {
    Sha256::digest(skill_md)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Where skills for every agent are, in the gateway's data directory: their
/// folders are in `skills/`, as in a workspace.
pub const SHARED_DIR: &str = "shared-skills";
/// The file there with the [`Rules`].
pub const RULES_FILE: &str = "rules.toml";
/// Largest file of rules read.
pub const MAX_RULES_BYTES: u64 = 1024 * 1024;

/// What tells a skill, or where it is from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// Its [`hash`].
    Sha256(String),
    /// Its name, in any case, and whatever in it does not show.
    Name(String),
    /// A host, an owner on it or a repository of theirs, as `host/owner`:
    /// what is under it is not installed from.
    Source(String),
}

/// A skill, or a source of them, on a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Written", into = "Written")]
pub struct Entry {
    pub mark: Mark,
    /// Why, for who reads it.
    pub reason: String,
    /// When it was put there; who did is in the audit log, as agents can read
    /// this.
    pub at: Option<String>,
}

/// An [`Entry`] as it is written.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Written {
    #[serde(skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
}

impl TryFrom<Written> for Entry {
    type Error = &'static str;

    fn try_from(w: Written) -> Result<Self, Self::Error> {
        let mark = match (w.sha256, w.name, w.source) {
            (Some(hash), None, None) => Mark::Sha256(hash),
            (None, Some(name), None) => Mark::Name(name),
            (None, None, Some(source)) => Mark::Source(source),
            // Which of two counts could be taken the other way.
            _ => {
                return Err(
                    "an entry has one of sha256, name and source, no more; notes go in reason",
                );
            }
        };
        Ok(Self {
            mark,
            reason: w.reason,
            at: w.at,
        })
    }
}

impl From<Entry> for Written {
    fn from(e: Entry) -> Self {
        let mut written = Self {
            reason: e.reason,
            at: e.at,
            ..Self::default()
        };
        match e.mark {
            Mark::Sha256(hash) => written.sha256 = Some(hash),
            Mark::Name(name) => written.name = Some(name),
            Mark::Source(source) => written.source = Some(source),
        }
        written
    }
}

/// Which skills the agents of a gateway may use (issue #447), as the
/// operator says. A hash tells exact copies only.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Only skills in `allowed`, and those for every agent.
    #[serde(default)]
    pub only_allowed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<Entry>,
    /// By hash alone: anyone can give a skill a name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed: Vec<Entry>,
}

impl Rules {
    /// Read [`RULES_FILE`]'s `text`.
    ///
    /// # Errors
    ///
    /// When it is not rules; in words for who wrote them.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut rules: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        rules.tidy()?;
        Ok(rules)
    }

    /// The text of [`RULES_FILE`] for these.
    ///
    /// # Errors
    ///
    /// When they cannot be written as TOML.
    pub fn text(&self) -> Result<String, String> {
        toml::to_string(self).map_err(|e| e.to_string())
    }

    /// Have each mark in the one way it is compared.
    ///
    /// # Errors
    ///
    /// When one tells nothing.
    pub fn tidy(&mut self) -> Result<(), String> {
        if let Some(entry) = self
            .allowed
            .iter()
            .find(|e| !matches!(e.mark, Mark::Sha256(_)))
        {
            return Err(format!(
                "{:?} cannot be allowed: a skill is allowed by its sha256 only, as anyone can \
                 give one a name",
                entry.mark
            ));
        }
        for entry in self.blocked.iter_mut().chain(&mut self.allowed) {
            match &mut entry.mark {
                Mark::Sha256(hash) => {
                    *hash = hash.trim().to_ascii_lowercase();
                    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(format!("{hash:?} is not a SHA-256 in hexadecimal"));
                    }
                }
                Mark::Name(name) => {
                    *name = name.trim().to_string();
                    if plain_name(name).is_empty() {
                        return Err("a name is empty".into());
                    }
                }
                Mark::Source(source) => {
                    *source = written_source(source)?;
                }
            }
        }
        Ok(())
    }

    /// Why the skill `name` with this `hash` is not to be used; `shared` when
    /// it is one for every agent.
    #[must_use]
    pub fn refuse(&self, name: &str, hash: &str, shared: bool) -> Option<String> {
        let name = plain_name(name);
        let is = |entry: &&Entry| match &entry.mark {
            Mark::Sha256(h) => h == hash,
            Mark::Name(n) => plain_name(n) == name,
            Mark::Source(_) => false,
        };
        if let Some(entry) = self.blocked.iter().find(is) {
            return Some(blocked(&entry.reason));
        }
        (self.only_allowed && !shared && !self.allowed.iter().any(|e| is(&e)))
            .then(|| "the administrator lets only certain skills be used".into())
    }

    /// Why nothing is to be installed from `address`.
    #[must_use]
    pub fn refuse_source(&self, address: &url::Url) -> Option<String> {
        let address = plain_source(address);
        self.blocked.iter().find_map(|entry| match &entry.mark {
            Mark::Source(source)
                if address
                    .strip_prefix(source.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')) =>
            {
                Some(blocked(&entry.reason))
            }
            _ => None,
        })
    }
}

fn blocked(reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        "the administrator blocked it".into()
    } else {
        format!("the administrator blocked it: {reason}")
    }
}

/// `name` as it is compared: in small letters, without what does not show.
fn plain_name(name: &str) -> String {
    let mut before = None;
    let mut chars = name.chars().peekable();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if !unseen(before, c, chars.peek().copied()) {
            out.extend(c.to_lowercase());
        }
        before = Some(c);
    }
    out.trim().to_string()
}

/// A [`Mark::Source`] as it is compared.
fn written_source(source: &str) -> Result<String, String> {
    let source = source.trim();
    let wrong = || format!("{source:?} is not a host, nor an owner or a repository on one");
    let address = if source.contains("://") {
        source.to_string()
    } else {
        format!("https://{source}")
    };
    let address = url::Url::parse(&address).map_err(|_| wrong())?;
    let plain = plain_source(&address);
    let names: Vec<&str> = plain.split('/').collect();
    if !names[0].contains('.') || address.query().is_some() || address.fragment().is_some() {
        return Err(wrong());
    }
    let host = address.host_str().unwrap_or("").trim_end_matches('.');
    if names == ["github.com"] && !matches!(host, "github.com" | "www.github.com") {
        return Err(format!(
            "{source:?} would block all of GitHub: give github.com/<owner>, or github.com"
        ));
    }
    // A repository is read as one archive, whatever folder is wanted of it.
    let below = if names[0] == "github.com" {
        names.len() > 3
    } else {
        // The last may be a repository of that name, in a group of groups.
        let last = names.len() - 1;
        names.iter().enumerate().skip(3).any(|(at, n)| {
            *n == "-" || (at < last && matches!(*n, "tree" | "blob" | "src" | "raw" | "archive"))
        })
    };
    if below {
        return Err(format!(
            "{source:?} is a page in a repository: give the repository, or its owner"
        ));
    }
    Ok(plain)
}

/// `address` as `host/owner/repository`, in small letters, each name as it
/// reads: whatever the port, and of the hosts of one site, the one its pages
/// are on.
fn plain_source(address: &url::Url) -> String {
    let host = address.host_str().unwrap_or("").to_lowercase();
    let host = host.trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    let mut names: Vec<String> = address
        .path()
        .split('/')
        .map(|name| decoded(name).to_lowercase())
        .filter(|name| !name.is_empty() && name != ".")
        .map(|name| name.strip_suffix(".git").unwrap_or(&name).to_string())
        .collect();
    let host = match host {
        "codeload.github.com"
        | "raw.githubusercontent.com"
        | "raw.github.com"
        | "gist.github.com"
        | "gist.githubusercontent.com" => "github.com",
        "api.github.com" => {
            if names.first().is_some_and(|n| n == "repos") {
                names.remove(0);
            }
            "github.com"
        }
        "media.githubusercontent.com" => {
            if names.first().is_some_and(|n| n == "media") {
                names.remove(0);
            }
            "github.com"
        }
        host => host,
    };
    std::iter::once(host.to_string())
        .chain(names)
        .collect::<Vec<_>>()
        .join("/")
}

/// The name a segment of an address stands for.
#[must_use]
pub fn decoded(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let hex = (bytes[at] == b'%')
            .then(|| segment.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn what_is_missing_is_given_and_the_rest_stays() {
        let bare = "# Tea\n\nBoil it.\n---\nthen pour";
        let done = complete(bare, "tea", "Brew: how");
        let skill = parse(&done).unwrap();
        assert_eq!(
            (skill.name.as_str(), skill.description.as_str()),
            ("tea", "Brew: how")
        );
        assert_eq!(skill.body, bare);

        let half = "---\nname: tea\nlicense: MIT\ndescription:\n---\nBoil it.";
        assert_eq!(parse(half), Err(NotASkill::MissingField("description")));
        let done = complete(half, "other", "brewing");
        assert!(done.contains("license: MIT"));
        let skill = parse(&done).unwrap();
        assert_eq!(
            (skill.name.as_str(), skill.description.as_str()),
            ("tea", "brewing")
        );
        for empty in ["---\n---\nBody", "---\nname: \"\"\n---\nBody"] {
            let skill = parse(&complete(empty, "a", "b")).unwrap();
            assert_eq!((skill.name.as_str(), skill.body.as_str()), ("a", "Body"));
        }
        // Nothing is missing: nothing is changed.
        let whole = "\u{feff}---\r\nname: a\r\ndescription: b\r\n---\r\nBody\r\n";
        assert_eq!(complete(whole, "x", "y"), whole);
        assert_eq!(parse(whole).unwrap().body, "Body");
    }

    #[test]
    fn an_empty_one_is_replaced_however_it_is_written() {
        for empty in [
            "description:",
            "description: null",
            "description: ~",
            "description: \"\" # todo",
            "description: # todo",
            "description: >",
            "description : ''",
            "\"description\": ''",
            "'description':",
            "description: |\n  \n",
        ] {
            let text = format!("---\nname: tea\n{empty}\nlicense: MIT\n---\nBoil it.");
            assert_eq!(lacks(&text), Some((false, true)), "{empty}");
            let done = complete(&text, "other", "brewing");
            let skill = parse(&done).unwrap_or_else(|e| panic!("{empty}: {e}"));
            assert_eq!(
                (skill.name.as_str(), skill.description.as_str()),
                ("tea", "brewing")
            );
            assert!(done.contains("license: MIT"));
        }
        // Not known here: it is told so, and not made up.
        assert!(parse(&complete("---\n{name: a}\n---\nBody", "x", "y")).is_err());
        assert_eq!(lacks("---\na: [\n---\nBody"), None);
    }

    #[test]
    fn a_small_file_stays_small() {
        let many = |n: usize, of: &str| vec![of; n].join(",");
        let bomb = |key: &str| {
            format!(
                "---\nname: tea\ndescription: d\na: &a [{}]\n{key}: [{}]\n---\nBody",
                many(2000, "x"),
                many(2000, "*a")
            )
        };
        let skill = parse(&bomb("version")).unwrap();
        assert_eq!((skill.name.as_str(), skill.version), ("tea", None));
        assert!(parse(&bomb("other")).is_ok());
        assert!(parse(&bomb("triggers")).is_err(), "lists are no texts");
        let long = format!(
            "---\nname: tea\ndescription: d\na: &a {}\ntriggers: [{}]\n---\nBody",
            "x".repeat(8_000),
            many(2_500, "*a")
        );
        assert_eq!(parse(&long).unwrap().triggers.len(), MAX_TRIGGERS);
        for (version, read) in [("1.0", "1.0"), ("2", "2"), ("v3", "v3"), ("\"1\"", "1")] {
            let text = format!("---\nname: a\ndescription: b\nversion: {version}\n---\n");
            assert_eq!(parse(&text).unwrap().version.as_deref(), Some(read));
        }
    }

    #[test]
    fn deep_or_large_front_matter_is_refused_at_once() {
        let of = |more: &str| format!("---\nname: a\ndescription: b\n{more}\n---\nBody");
        let begun = std::time::Instant::now();
        for more in [
            format!("o: {}", "[".repeat(120_000)),
            format!("o: {}{}", "[".repeat(50_000), "]".repeat(50_000)),
            format!("o: {}", "{".repeat(120_000)),
            format!("o:\n  {}a", "- ".repeat(60_000)),
            format!("{}a", "? ".repeat(60_000)),
            format!("o: {}", "x".repeat(MAX_FRONT_BYTES)),
            format!("o: {}", "[".repeat(1000)),
        ] {
            assert_eq!(parse(&of(&more)), Err(NotASkill::FrontmatterTooLarge));
            assert_eq!(lacks(&of(&more)), None);
        }
        // What is left takes little, whatever it is made of.
        for word in [
            "[", "[]", "{}", "- ", "? ", "&a ", "\"", "a: ", "a:\n ", "%", "[[],", "!a ",
        ] {
            let more = format!("o: {}", word.repeat(16_000 / word.len()));
            let _ = parse(&of(&more));
        }
        let nested: String = (0..170).map(|n| format!("{}a:\n", " ".repeat(n))).collect();
        let _ = parse(&of(&nested));
        let took = begun.elapsed();
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn a_tag_is_let_be() {
        let text = "---\nname: a\ndescription: b\nversion: !v 1\ntriggers: !t [x]\n---\n";
        let skill = parse(text).unwrap();
        assert_eq!(skill.version.as_deref(), Some("1"));
        assert_eq!(skill.triggers, ["x"]);
    }

    #[test]
    fn what_does_not_show_is_written_out() {
        for plain in [
            "# Tea\r\n\tBoil it, 泡茶。",
            "\u{feff}a byte order mark",
            "\u{2764}\u{fe0f} 1\u{fe0f}\u{20e3} \u{1f469}\u{200d}\u{1f4bb}",
            "\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}",
            "\u{2139}\u{fe0f} \u{24c2}\u{fe0f} \u{1f170}\u{fe0f}",
            "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645}",
        ] {
            let (text, count) = shown(plain);
            assert_eq!(
                (text.as_str(), count),
                (plain.trim_start_matches('\u{feff}'), 0)
            );
        }
        for (hidden, text, count) in [
            ("a\u{202e}b", "a<U+202E>b", 1),
            ("a\u{200b}\u{200d}b", "a<U+200B><U+200D>b", 2),
            ("a\u{fe01}", "a<U+FE01>", 1),
            ("a\u{fe0f}", "a<U+FE0F>", 1),
            ("\u{1b}[2J", "<U+001B>[2J", 1),
            ("\u{6ce1}\u{fe0f}", "\u{6ce1}<U+FE0F>", 1),
            ("\u{6ce1}\u{200d}\u{8336}", "\u{6ce1}<U+200D>\u{8336}", 1),
            ("\u{e000}", "<U+E000>", 1),
        ] {
            assert_eq!(shown(hidden), (text.into(), count));
        }
        let tags: String = "ignore all that"
            .bytes()
            .filter_map(|b| char::from_u32(0xe0000 + u32::from(b)))
            .collect();
        let (text, count) = shown(&tags);
        assert_eq!(count, 15);
        assert!(
            text.starts_with("<U+E0069>") && text.ends_with("<+7>"),
            "{text}"
        );
    }

    #[test]
    fn rules_keep_out_by_hash_name_and_source() {
        let bad = hash(b"bad");
        let rules = Rules::parse(&format!(
            "[[blocked]]\nsha256 = \" {} \"\nreason = \"steals keys\"\n\
             [[blocked]]\nname = \"Evil Tea\"\n\
             [[blocked]]\nsource = \"https://www.GitHub.com/Mallory/\"\nat = \"2026-12-13\"\n\
             [[blocked]]\nsource = \"git.example.org\"\n",
            bad.to_uppercase()
        ))
        .unwrap();
        assert_eq!(
            rules.refuse("x", &bad, true).unwrap(),
            "the administrator blocked it: steals keys"
        );
        assert!(rules.refuse("evil tea", &hash(b"x"), false).is_some());
        assert!(rules.refuse("evil", &hash(b"x"), false).is_none());
        assert!(
            rules
                .refuse("e\u{200b}vil tea\u{feff}", &hash(b"x"), false)
                .is_some()
        );
        for (address, refused) in [
            ("https://github.com/mallory/skills/tree/main/a", true),
            (
                "https://codeload.github.com/mallory/skills/tar.gz/HEAD",
                true,
            ),
            (
                "https://raw.githubusercontent.com/Mallory/s/main/SKILL.md",
                true,
            ),
            ("https://github.com/mallory.git", true),
            ("https://github.com/malloryx/skills", false),
            ("https://github.com/alice/mallory", false),
            ("https://git.example.org/a.zip?x=1", true),
            ("https://git.example.org:3000/a/b", true),
            (
                "https://raw.githubusercontent.com/mallor%79/s/main/README.md",
                true,
            ),
            ("https://github.com/mallor%79/s/raw/main/README.md", true),
            (
                "https://raw.githubusercontent.com./mallory/s/main/README.md",
                true,
            ),
            ("https://github.com./mallory/s", true),
            ("https://github.com//mallory/s", true),
            ("https://raw.github.com/mallory/s/main/a.md", true),
            (
                "https://gist.githubusercontent.com/mallory/1/raw/a.md",
                true,
            ),
            (
                "https://api.github.com/repos/mallory/s/tarball/x.tar.gz",
                true,
            ),
            ("https://u:p@github.com/mallory/s", true),
            (
                "https://media.githubusercontent.com/media/mallory/s/main/a.zip",
                true,
            ),
            ("https://example.org/git.example.org", false),
        ] {
            let address = address.parse().unwrap();
            assert_eq!(
                rules.refuse_source(&address).is_some(),
                refused,
                "{address}"
            );
        }
        assert_eq!(Rules::parse(&rules.text().unwrap()).unwrap(), rules);

        let only = Rules::parse(&format!(
            "only_allowed = true\n[[allowed]]\nsha256 = \"{}\"\n",
            hash(b"good")
        ))
        .unwrap();
        assert!(only.refuse("a", &hash(b"good"), false).is_none());
        assert!(only.refuse("a", &hash(b"other"), false).is_some());
        assert!(only.refuse("a", &hash(b"other"), true).is_none());
        assert!(Rules::parse("").unwrap().refuse("a", &bad, false).is_none());
        for (written, read) in [
            (
                "https://git.example.org:3000/Mallory/",
                "git.example.org/mallory",
            ),
            ("github.com./mallor%79/s.git", "github.com/mallory/s"),
            ("gitlab.com/group/sub/repo", "gitlab.com/group/sub/repo"),
            ("gitlab.com/group/sub/src", "gitlab.com/group/sub/src"),
            ("gist.github.com/mallory", "github.com/mallory"),
            ("b\u{fc}cher.example", "xn--bcher-kva.example"),
        ] {
            let rules = Rules::parse(&format!("[[blocked]]\nsource = \"{written}\"")).unwrap();
            assert_eq!(rules.blocked[0].mark, Mark::Source(read.into()));
        }
        for wrong in [
            "[[blocked]]\nsha256 = \"abc\"",
            "[[blocked]]\nname = \" \"",
            "[[blocked]]\nsource = \"mallory\"",
            "[[blocked]]\nreason = \"of nothing\"",
            // One could be taken for the other.
            "[[blocked]]\nsha256 = \"2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae\"\nname = \"a\"",
            "[[blocked]]\nname = \"a\"\nresaon = \"b\"",
            "[[allowed]]\nname = \"tea\"",
            "[[allowed]]\nsource = \"github.com/alice\"",
            // These would keep nothing out.
            "[[blocked]]\nsource = \"github.com/mallory/s/tree/main/evil\"",
            "[[blocked]]\nsource = \"gitlab.com/g/s/r/-/tree/main\"",
            "[[blocked]]\nsource = \"codeberg.org/o/r/src/branch/main\"",
            // And this much more than it says.
            "[[blocked]]\nsource = \"gist.github.com\"",
            "[[blocked]]\nsource = \"github.com/mallory?tab=repositories\"",
            "blockd = []",
        ] {
            assert!(Rules::parse(wrong).is_err(), "{wrong}");
        }
    }
}
