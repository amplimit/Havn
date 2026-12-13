//! The format of a skill's `SKILL.md`: YAML front matter between `---`
//! lines, then Markdown. Read by the agent's runtime, which uses skills, and
//! by the gateway, which installs them (issue #442).

use serde::Deserialize;
use thiserror::Error;

/// Hermes-derived per-skill body cap (spec §9.3, §1.5 compatibility row).
pub const MAX_BODY_BYTES: usize = 100 * 1024;
/// Largest SKILL.md read: a body, and room for its front matter.
pub const MAX_FILE_BYTES: u64 = MAX_BODY_BYTES as u64 + 64 * 1024;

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
    /// Text, or a number: many write `version: 1.0`.
    version: Option<serde_norway::Value>,
    #[serde(rename = "user-invocable", default)]
    user_invocable: Option<bool>,
    #[serde(default)]
    triggers: Option<Vec<String>>,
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
    let front: FrontMatter =
        serde_norway::from_str(front).map_err(|e| NotASkill::InvalidYaml(e.to_string()))?;
    let given = |field: Option<String>, name: &'static str| {
        field
            .filter(|text| !text.trim().is_empty())
            .ok_or(NotASkill::MissingField(name))
    };
    Ok(Skill {
        name: given(front.name, "name")?,
        description: given(front.description, "description")?,
        version: front.version.and_then(|v| match v {
            serde_norway::Value::String(v) => Some(v),
            serde_norway::Value::Number(v) => Some(v.to_string()),
            _ => None,
        }),
        user_invocable: front.user_invocable.unwrap_or(false),
        triggers: front.triggers.unwrap_or_default(),
        body,
    })
}

/// `content` with the name and description its front matter lacks, or with
/// one of these two when it has none; the rest as it is.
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
    let has = serde_norway::from_str::<FrontMatter>(front).ok();
    let given = |field: Option<&String>| field.is_some_and(|text| !text.trim().is_empty());
    let mut lines = String::new();
    let mut kept = front.to_string();
    for (key, there, value) in [
        ("name:", has.as_ref().and_then(|f| f.name.as_ref()), name),
        (
            "description:",
            has.as_ref().and_then(|f| f.description.as_ref()),
            description,
        ),
    ] {
        if given(there) {
            continue;
        }
        // An empty one goes, or the key would be there twice.
        kept = kept
            .split_inclusive('\n')
            .filter(|line| {
                line.strip_prefix(key)
                    .is_none_or(|rest| !matches!(rest.trim(), "" | "\"\"" | "''"))
            })
            .collect();
        lines.push_str(&format!("{key} {}\n", yaml(value)));
    }
    let start = front.as_ptr() as usize - content.as_ptr() as usize;
    format!(
        "{}{lines}{kept}{}",
        &content[..start],
        &content[start + front.len()..]
    )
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
}
