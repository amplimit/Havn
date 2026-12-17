//! `lanting model ...` — the gateway's model list (`[[llm.models]]` in its
//! config.toml) through the gateway REST API, which writes the file.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::Gateway;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    /// Shown images: always, never, or tried when unset (issue #202).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    /// Sent the videos of a chat: always, never, or as OpenRouter lists it
    /// when unset (issue #355).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<bool>,
    /// How it thinks (issue #190), passed through as the gateway has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<serde_json::Value>,
    /// Tokens it takes in one request (issue #214); unset, what its family
    /// is known to take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    /// Models that answer in its place when it is unavailable (issue #216).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback: Vec<String>,
    /// What its tokens cost (issue #235), kept as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct ModelsView {
    pub version: String,
    pub default_model: Option<String>,
    pub effective_default: Option<String>,
    #[serde(default)]
    pub title_model: Option<String>,
    pub models: Vec<ModelEntry>,
    /// The gateway's `[llm.endpoints]` (issue #232); none from a gateway
    /// from before them.
    #[serde(default)]
    pub endpoints: Vec<EndpointView>,
}

/// An `[llm.endpoints]` entry: models name it as their provider.
#[derive(Debug, Deserialize)]
pub struct EndpointView {
    pub name: String,
    /// `anthropic`, `openai` or `claude-cli`.
    pub api: String,
}

// `version` is the one the list was read at: the gateway refuses the write
// if the list changed since.
// `title_model` is sent only when it changes (`Some`, with `None` to clear
// it): a gateway from before title models refuses the field, and one since
// keeps its own when the field is left out.
async fn save(
    gw: &Gateway,
    version: &str,
    default_model: Option<&str>,
    title_model: Option<Option<&str>>,
    models: &[ModelEntry],
) -> anyhow::Result<ModelsView> {
    let mut body = json!({ "version": version, "default_model": default_model, "models": models });
    if let Some(title) = title_model {
        body["title_model"] = json!(title);
    }
    gw.put_json("/llm/models", &body).await
}

pub async fn list() -> anyhow::Result<()> {
    let gw = Gateway::from_env()?;
    let view: ModelsView = gw.get_json("/llm/models").await?;
    if view.models.is_empty() {
        println!(
            "no models — `lanting model add <provider>:<model>` to add one, e.g. \
             `lanting model add anthropic:claude-sonnet-4-6`"
        );
        print_endpoints(&view.endpoints);
        return Ok(());
    }
    for m in &view.models {
        let default = if view.effective_default.as_deref() == Some(m.id.as_str()) {
            "  (default)"
        } else {
            ""
        };
        let title = if view.title_model.as_deref() == Some(m.id.as_str()) {
            "  (titles)"
        } else {
            ""
        };
        let label = m
            .label
            .as_deref()
            .map(|l| format!("  {l}"))
            .unwrap_or_default();
        let limit = m
            .max_output_tokens
            .map(|n| format!("  max_output_tokens={n}"))
            .unwrap_or_default();
        let vision = match m.vision {
            Some(true) => "  sees images",
            Some(false) => "  no images",
            None => "",
        };
        let video = match m.video {
            Some(true) => "  watches video",
            Some(false) => "  no video",
            None => "",
        };
        println!("{}{label}{limit}{vision}{video}{default}{title}", m.id);
    }
    print_endpoints(&view.endpoints);
    Ok(())
}

fn print_endpoints(endpoints: &[EndpointView]) {
    if endpoints.is_empty() {
        return;
    }
    let named: Vec<String> = endpoints
        .iter()
        .map(|e| format!("{} ({} API)", e.name, e.api))
        .collect();
    println!("endpoints of [llm.endpoints]: {}", named.join(", "));
}

pub async fn add(
    id: &str,
    label: Option<&str>,
    max_output_tokens: Option<u32>,
    vision: Option<bool>,
    video: Option<bool>,
    context_window: Option<u32>,
    make_default: bool,
) -> anyhow::Result<()> {
    let gw = Gateway::from_env()?;
    let view: ModelsView = gw.get_json("/llm/models").await?;
    let mut models = view.models;
    if models.iter().any(|m| m.id == id) {
        anyhow::bail!("{id} is already listed");
    }
    models.push(ModelEntry {
        id: id.to_string(),
        label: label.map(str::to_string),
        max_output_tokens,
        vision,
        video,
        thinking: None,
        context_window,
        fallback: Vec::new(),
        price: None,
    });
    let default_model = if make_default {
        Some(id)
    } else {
        view.default_model.as_deref()
    };
    let saved = save(&gw, &view.version, default_model, None, &models).await?;
    println!(
        "added {id}; default model: {}",
        saved.effective_default.as_deref().unwrap_or("none")
    );
    Ok(())
}

pub async fn remove(id: &str) -> anyhow::Result<()> {
    let gw = Gateway::from_env()?;
    let view: ModelsView = gw.get_json("/llm/models").await?;
    let mut models = view.models;
    let before = models.len();
    models.retain(|m| m.id != id);
    if models.len() == before {
        anyhow::bail!("{id} is not listed");
    }
    let default_model = view.default_model.as_deref().filter(|d| *d != id);
    let title_model = (view.title_model.as_deref() == Some(id)).then_some(None);
    let saved = save(&gw, &view.version, default_model, title_model, &models).await?;
    println!(
        "removed {id}; default model: {}",
        saved.effective_default.as_deref().unwrap_or("none")
    );
    Ok(())
}

pub async fn set_default(id: &str) -> anyhow::Result<()> {
    let gw = Gateway::from_env()?;
    let view: ModelsView = gw.get_json("/llm/models").await?;
    if !view.models.iter().any(|m| m.id == id) {
        anyhow::bail!("{id} is not listed; add it with `lanting model add {id}`");
    }
    save(&gw, &view.version, Some(id), None, &view.models).await?;
    println!("default model: {id}");
    Ok(())
}

/// The thinking of a model as `spec` writes it: `none`, `toggle`,
/// `effort:low,medium,high` or `budget:1024,4096,16384`.
fn thinking_spec(
    spec: &str,
    default: Option<&str>,
    mandatory: bool,
) -> anyhow::Result<Option<serde_json::Value>> {
    let (style, list) = spec.split_once(':').unwrap_or((spec, ""));
    let items: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = match style {
        "none" => return Ok(None),
        "toggle" => json!({ "style": "toggle" }),
        "effort" => json!({ "style": "effort", "levels": items }),
        "budget" => {
            let budgets = items
                .iter()
                .map(|b| b.parse::<u32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| {
                    anyhow::anyhow!("budgets are numbers of tokens, such as budget:1024,4096")
                })?;
            json!({ "style": "budget", "budgets": budgets })
        }
        other => anyhow::bail!("{other:?} is not none, toggle, effort:<levels> or budget:<tokens>"),
    };
    if let Some(default) = default {
        out["default"] = json!(default);
    }
    if mandatory {
        out["mandatory"] = json!(true);
    }
    Ok(Some(out))
}

/// `lanting model thinking ID SPEC`: how a listed model thinks.
pub async fn set_thinking(
    id: &str,
    spec: &str,
    default: Option<&str>,
    mandatory: bool,
) -> anyhow::Result<()> {
    let gw = Gateway::from_env()?;
    let view: ModelsView = gw.get_json("/llm/models").await?;
    let mut models = view.models;
    let Some(entry) = models.iter_mut().find(|m| m.id == id) else {
        anyhow::bail!("{id} is not listed; add it with `lanting model add {id}`");
    };
    entry.thinking = thinking_spec(spec, default, mandatory)?;
    save(
        &gw,
        &view.version,
        view.default_model.as_deref(),
        None,
        &models,
    )
    .await?;
    println!("{id}: thinking {spec}; check it with `lanting model check {id}`");
    Ok(())
}

#[derive(Debug, Deserialize)]
struct CheckView {
    outcome: String,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reply: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// `lanting model check ID`: send a listed model a very short request with its
/// thinking at its default, and say how it answered.
pub async fn check(id: &str) -> anyhow::Result<()> {
    let gw = Gateway::from_env()?;
    let view: ModelsView = gw.get_json("/llm/models").await?;
    // Claude Code gives no text of the model's reasoning.
    let claude_cli = id
        .split_once(':')
        .and_then(|(provider, _)| view.endpoints.iter().find(|e| e.name == provider))
        .is_some_and(|e| e.api == "claude-cli");
    let Some(entry) = view.models.into_iter().find(|m| m.id == id) else {
        anyhow::bail!("{id} is not listed");
    };
    let found: CheckView = gw
        .post_json("/llm/models/check", &json!({ "entry": entry }))
        .await?;
    match found.outcome.as_str() {
        "reasoning" => println!(
            "{id} answered and showed its reasoning:\n  {}\n  answer: {}",
            found.reasoning.unwrap_or_default().replace('\n', " "),
            found.reply.unwrap_or_default()
        ),
        "no_reasoning" if claude_cli => println!(
            "{id} answered. Claude Code CLI does not provide the reasoning, so none is shown. Answer: {}",
            found.reply.unwrap_or_default()
        ),
        "no_reasoning" => println!(
            "{id} answered without showing reasoning: it may not think as set, or keep its reasoning to itself. Answer: {}",
            found.reply.unwrap_or_default()
        ),
        _ => println!("{id} refused: {}", found.error.unwrap_or_default()),
    }
    Ok(())
}

/// `lanting model title [ID]`: the model that writes chats' titles, or each
/// agent's own model when `id` is `None`.
pub async fn set_title(id: Option<&str>) -> anyhow::Result<()> {
    let gw = Gateway::from_env()?;
    let view: ModelsView = gw.get_json("/llm/models").await?;
    if let Some(id) = id
        && !view.models.iter().any(|m| m.id == id)
    {
        anyhow::bail!("{id} is not listed; add it with `lanting model add {id}`");
    }
    save(
        &gw,
        &view.version,
        view.default_model.as_deref(),
        Some(id),
        &view.models,
    )
    .await?;
    match id {
        Some(id) => {
            println!("chat titles are written by {id} (agents use it from their next start)")
        }
        None => println!(
            "chat titles are written by each agent's own model (agents use it from their next start)"
        ),
    }
    Ok(())
}
