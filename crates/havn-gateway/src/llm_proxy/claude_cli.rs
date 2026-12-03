//! `[llm.endpoints]` of `api = "claude-cli"` (issue #382): a model answered
//! by the `claude` command (Claude Code) that the gateway's user signed in
//! to with `claude /login`, run headless as a plain model.
//!
//! The gateway only runs the command; whether the owner's plan allows this
//! use is the owner's call. Each request is one run of `claude -p` in an
//! empty directory of its own, with Claude Code's own tools, MCP servers,
//! skills, user settings and memory off, the agent's prompt in place of
//! Claude Code's, and an environment of only what the command needs (never
//! the gateway's key or a provider key, which would take the place of the
//! sign-in). Text in, text out: the agent's tools are described in the
//! system prompt, the conversation so far goes in as one message (stream
//! input takes no turns of the assistant's), and the calls the model
//! writes as `<tool_call>{"name": ..., "input": ...}</tool_call>` come
//! back as `tool_use` blocks, which the runtime runs as it runs any other
//! model's. What a call says while it is being written is not shown.
//!
//! A run that hits the plan's limit is a rate limit until the time the
//! command reports; a sign-in that is missing or expired is a refused key,
//! said with the command that signs in again. Images and other files are
//! not sent: the model is told one is not shown.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tracing::debug;

use super::provider::{LlmProvider, ProviderError, TextEvent, TextSink};
use super::{AnthropicRequest, AnthropicResponse, AnthropicUsage, Reasoning};

pub struct ClaudeCliProvider;

impl ClaudeCliProvider {
    pub const NAME: &'static str = "claude-cli";
}

/// The command run when an endpoint names none.
pub const DEFAULT_COMMAND: &str = "claude";

/// Runs of the command at once, for the whole gateway: they share one
/// plan's limits.
const RUNS: usize = 4;
static RUNNING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(RUNS);

/// How long one run may take, its own retries included.
const RUN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// Bytes of the command's stderr kept to say why it failed.
const MAX_STDERR: usize = 8 * 1024;

/// Bytes one line of its output may take.
const MAX_LINE: usize = 32 * 1024 * 1024;

/// The gateway's environment the command gets: where its sign-in and
/// settings are, how it reaches the network, its locale. Nothing else, so
/// neither `HAVN_AGE_KEY` nor a provider key (which would take the place
/// of the sign-in) reaches it.
const PASSED_ENV: [&str; 20] = [
    "HOME",
    "PATH",
    "USER",
    "LOGNAME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "CLAUDE_CONFIG_DIR",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
];

const CALL_OPEN: &str = "<tool_call>";
const CALL_CLOSE: &str = "</tool_call>";

/// How the model is told to call the agent's tools.
const TOOLS_INTRO: &str = "# Calling tools

You have the tools listed below, and no others. To call one, write the call \
as `<tool_call>`, then a JSON object with the tool's `name` and its `input` (an \
object that fits the tool's input schema), then `</tool_call>`, for example:

<tool_call>{\"name\": \"<tool name>\", \"input\": {\"<field>\": \"<value>\"}}</tool_call>

You may write several calls in one reply; they run together. After your calls, \
stop and write nothing more: the result of each comes back in the next message, \
as <tool_result>. Never write a <tool_result> yourself. When you need no tool, \
answer in plain text.

The tools, each with the JSON Schema of its input:
";

#[async_trait]
impl LlmProvider for ClaudeCliProvider {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    fn default_base_url(&self) -> &'static str {
        DEFAULT_COMMAND
    }

    async fn complete(
        &self,
        http: &reqwest::Client,
        base_url: &str,
        api_key: &str,
        request: &AnthropicRequest,
    ) -> Result<AnthropicResponse, ProviderError> {
        self.stream(http, base_url, api_key, request, &|_| {}).await
    }

    /// `command` is the endpoint's command; a key is never used, as the
    /// command signs in on its own.
    async fn stream(
        &self,
        _http: &reqwest::Client,
        command: &str,
        _api_key: &str,
        request: &AnthropicRequest,
        text: &TextSink<'_>,
    ) -> Result<AnthropicResponse, ProviderError> {
        let _turn = RUNNING
            .acquire()
            .await
            .map_err(|e| ProviderError::Transport(e.to_string()))?;
        let dir = RunDir::new()?;
        let system = dir.path.join("system.md");
        std::fs::write(&system, system_prompt(request)).map_err(|e| {
            ProviderError::Transport(format!("writing the prompt for {command}: {e}"))
        })?;
        let mut cmd = tokio::process::Command::new(command);
        cmd.args(arguments(request, &system))
            .current_dir(&dir.path)
            .env_clear()
            .envs(
                PASSED_ENV
                    .iter()
                    .filter_map(|name| std::env::var_os(name).map(|v| (*name, v))),
            )
            .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .map_err(|e| ProviderError::Transport(format!("cannot run {command}: {e}")))?;
        let (Some(mut stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(ProviderError::Transport(format!(
                "{command} was started without its pipes"
            )));
        };
        let input = conversation(request);
        let write = async move {
            // A command that stops reading has said why on its output.
            let _ = stdin.write_all(input.as_bytes()).await;
            drop(stdin);
        };
        let errors = async move {
            let mut kept = Vec::new();
            let _ = stderr.take(MAX_STDERR as u64).read_to_end(&mut kept).await;
            String::from_utf8_lossy(&kept).into_owned()
        };
        let mut run = Run::default();
        let mut shown = Shown::default();
        let read = async {
            let mut lines = BufReader::new(stdout);
            let mut line = Vec::new();
            loop {
                line.clear();
                match (&mut lines)
                    .take(MAX_LINE as u64)
                    .read_until(b'\n', &mut line)
                    .await
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                match serde_json::from_slice::<Value>(&line) {
                    Ok(event) => run.take(&event, &mut shown, text),
                    Err(e) => debug!(error = %e, "a line of claude's output is not JSON"),
                }
            }
            shown.finish(text);
        };
        let ran = tokio::time::timeout(RUN_TIMEOUT, async {
            let ((), (), stderr) = tokio::join!(write, read, errors);
            let status = child.wait().await;
            (stderr, status)
        })
        .await;
        let Ok((stderr, status)) = ran else {
            return Err(ProviderError::Transport(format!(
                "{command} gave no answer within {} minutes",
                RUN_TIMEOUT.as_secs() / 60
            )));
        };
        let status = status.map_err(|e| ProviderError::Transport(e.to_string()))?;
        run.answer(&request.model, &stderr, status.success())
    }
}

/// The empty directory a run works in, removed after it.
struct RunDir {
    path: PathBuf,
}

impl RunDir {
    fn new() -> Result<Self, ProviderError> {
        let mut bytes = [0u8; 12];
        getrandom::fill(&mut bytes)
            .map_err(|e| ProviderError::Transport(format!("no randomness: {e}")))?;
        let name: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("havn-claude-{name}"));
        std::fs::create_dir(&path)
            .map_err(|e| ProviderError::Transport(format!("creating {}: {e}", path.display())))?;
        Ok(Self { path })
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The command's arguments: a headless run that is only a model.
fn arguments(request: &AnthropicRequest, system: &Path) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        // Claude Code's own tools and MCP servers, none of which the agent
        // has: its tools are the runtime's.
        "--tools",
        "",
        "--disallowedTools",
        "*",
        "--strict-mcp-config",
        // The user's settings could name a key that takes the place of the
        // sign-in; an empty directory has no project's.
        "--setting-sources",
        "project,local",
        "--disable-slash-commands",
        "--no-session-persistence",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    args.extend(["--model".into(), request.model.clone()]);
    args.extend([
        "--system-prompt-file".into(),
        system.to_string_lossy().into_owned(),
    ]);
    if let Some(Reasoning::Effort(effort)) = &request.reasoning {
        args.extend(["--effort".into(), effort.clone()]);
    }
    args
}

/// The agent's prompt, and how to call its tools when it has any.
fn system_prompt(request: &AnthropicRequest) -> String {
    let mut prompt = request.system.clone().unwrap_or_default();
    let tools: Vec<Value> = request
        .tools
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            Some(json!({
                "name": tool.get("name")?.as_str()?,
                "description": tool.get("description").and_then(Value::as_str).unwrap_or_default(),
                "input_schema": tool.get("input_schema").cloned().unwrap_or_else(|| json!({})),
            }))
        })
        .collect();
    if !tools.is_empty() {
        if !prompt.is_empty() {
            prompt.push_str("\n\n");
        }
        prompt.push_str(TOOLS_INTRO);
        prompt.push_str(&serde_json::to_string_pretty(&tools).unwrap_or_default());
        prompt.push('\n');
    }
    prompt
}

/// What a file the model is not sent becomes in its place.
fn not_shown(block: &Value) -> Option<String> {
    let kind = block.get("type").and_then(Value::as_str)?;
    matches!(
        kind,
        "image" | "document" | "audio" | "video" | "input_audio"
    )
    .then(|| format!("[{kind} not shown: this model is sent text only]"))
}

/// The text of a content: a string, or the text of its blocks.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| {
                if b.get("type").and_then(Value::as_str) == Some("text") {
                    b.get("text").and_then(Value::as_str).map(str::to_string)
                } else {
                    not_shown(b)
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The conversation as the one message the command is sent: a lone
/// message of the user's as it is, otherwise every turn tagged with who
/// wrote it, the assistant's calls and their results as the system prompt
/// says them, and a request to write the assistant's next reply.
fn conversation(request: &AnthropicRequest) -> String {
    if let [only] = request.messages.as_slice()
        && only.role == "user"
        && only.content.as_array().is_none_or(|blocks| {
            blocks
                .iter()
                .all(|b| b.get("type").and_then(Value::as_str) != Some("tool_result"))
        })
    {
        return text_of(&only.content);
    }
    let mut out = String::from("<conversation>\n");
    for message in &request.messages {
        let blocks: Vec<Value> = match &message.content {
            Value::Array(blocks) => blocks.clone(),
            other => vec![json!({"type": "text", "text": text_of(other)})],
        };
        if message.role == "assistant" {
            let mut said = Vec::new();
            for block in &blocks {
                match block.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            said.push(t.to_string());
                        }
                    }
                    // The name first, as the system prompt shows a call.
                    Some("tool_use") => said.push(format!(
                        "{CALL_OPEN}{{\"name\": {}, \"input\": {}}}{CALL_CLOSE}",
                        block.get("name").cloned().unwrap_or(Value::Null),
                        block.get("input").cloned().unwrap_or_else(|| json!({})),
                    )),
                    _ => {}
                }
            }
            out.push_str(&format!("<assistant>\n{}\n</assistant>\n", said.join("\n")));
            continue;
        }
        let mut said = Vec::new();
        for block in &blocks {
            if block.get("type").and_then(Value::as_str) == Some("tool_result") {
                if !said.is_empty() {
                    out.push_str(&format!("<user>\n{}\n</user>\n", said.join("\n")));
                    said.clear();
                }
                let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
                out.push_str(&format!(
                    "<tool_result{}>\n{}\n</tool_result>\n",
                    if failed { " error=\"true\"" } else { "" },
                    text_of(block.get("content").unwrap_or(&Value::Null))
                ));
            } else {
                said.push(text_of(&Value::Array(vec![block.clone()])));
            }
        }
        if !said.is_empty() {
            out.push_str(&format!("<user>\n{}\n</user>\n", said.join("\n")));
        }
    }
    out.push_str(
        "</conversation>\n\nWrite the assistant's next reply, going on from where the \
         conversation ends.",
    );
    out
}

/// Shows the reply's text as it is written, but for its tool calls: what
/// may be the start of a call waits until it is known not to be one.
#[derive(Default)]
struct Shown {
    pending: String,
    in_call: bool,
}

/// How many bytes at the end of `text` are the start of `mark`.
fn start_of(text: &str, mark: &str) -> usize {
    (1..mark.len())
        .rev()
        .find(|&n| text.ends_with(&mark[..n]))
        .unwrap_or(0)
}

impl Shown {
    fn push(&mut self, piece: &str, text: &TextSink<'_>) {
        self.pending.push_str(piece);
        loop {
            let mark = if self.in_call { CALL_CLOSE } else { CALL_OPEN };
            if let Some(at) = self.pending.find(mark) {
                self.pass(&self.pending[..at].to_string(), text);
                self.pending.drain(..at + mark.len());
                self.in_call = !self.in_call;
                continue;
            }
            let keep = start_of(&self.pending, mark);
            let ready = self.pending.len() - keep;
            let out = self.pending[..ready].to_string();
            self.pending.drain(..ready);
            self.pass(&out, text);
            return;
        }
    }

    fn pass(&self, piece: &str, text: &TextSink<'_>) {
        if piece.is_empty() {
            return;
        }
        if self.in_call {
            text(TextEvent::ToolInput(piece));
        } else {
            text(TextEvent::Text(piece));
        }
    }

    fn finish(&mut self, text: &TextSink<'_>) {
        let rest = std::mem::take(&mut self.pending);
        self.pass(&rest, text);
    }
}

/// What a run said, read as it goes.
#[derive(Default)]
struct Run {
    /// The `result` event.
    result: Option<Value>,
    /// When a limit of the plan stops runs, and until when (Unix seconds).
    limited: Option<Option<i64>>,
    /// The kind of the last error the command retried for.
    retried: Option<String>,
}

impl Run {
    fn take(&mut self, event: &Value, shown: &mut Shown, text: &TextSink<'_>) {
        match event.get("type").and_then(Value::as_str) {
            Some("stream_event") => {
                let Some(delta) = event.pointer("/event/delta") else {
                    return;
                };
                match delta.get("type").and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(t) = delta.get("text").and_then(Value::as_str) {
                            shown.push(t, text);
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(t) = delta.get("thinking").and_then(Value::as_str) {
                            text(TextEvent::Reasoning(t));
                        }
                    }
                    _ => {}
                }
            }
            Some("rate_limit_event") => {
                let info = event.get("rate_limit_info");
                let status = info
                    .and_then(|i| i.get("status"))
                    .and_then(Value::as_str)
                    .unwrap_or("allowed");
                if status != "allowed" && status != "allowed_warning" {
                    self.limited =
                        Some(info.and_then(|i| i.get("resetsAt")).and_then(Value::as_i64));
                }
            }
            Some("system") if event.get("subtype").and_then(Value::as_str) == Some("api_retry") => {
                self.retried = event
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            Some("result") => self.result = Some(event.clone()),
            _ => {}
        }
    }

    /// The answer the run gave, or why it gave none.
    fn answer(
        self,
        model: &str,
        stderr: &str,
        exited_well: bool,
    ) -> Result<AnthropicResponse, ProviderError> {
        let result = self.result.as_ref();
        let ok = result.is_some_and(|r| {
            r.get("subtype").and_then(Value::as_str) == Some("success")
                && r.get("is_error").and_then(Value::as_bool) != Some(true)
        });
        if ok && let Some(result) = result {
            return Ok(response(model, result));
        }
        let said = result
            .and_then(|r| {
                r.get("result")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        r.get("errors").and_then(Value::as_array).map(|e| {
                            e.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                    })
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| stderr.trim().to_string());
        let said = if said.is_empty() {
            format!(
                "claude {} without an answer",
                if exited_well { "ended" } else { "failed" }
            )
        } else {
            said
        };
        Err(self.error(said))
    }

    fn error(&self, said: String) -> ProviderError {
        let lower = said.to_ascii_lowercase();
        let kind = self.retried.as_deref().unwrap_or_default();
        if self.limited.is_some()
            || kind == "rate_limit"
            || (lower.contains("hit your") && lower.contains("limit"))
            || lower.contains("usage limit")
        {
            let retry_after = self.limited.flatten().and_then(|at| {
                let left = at - chrono::Utc::now().timestamp();
                u64::try_from(left).ok().map(Duration::from_secs)
            });
            return ProviderError::QuotaOrRateLimit {
                status: 429,
                body: said,
                retry_after,
            };
        }
        if kind == "authentication_failed"
            || lower.contains("/login")
            || lower.contains("not logged in")
            || lower.contains("failed to authenticate")
            || lower.contains("login expired")
        {
            return ProviderError::Unauthorized {
                body: format!(
                    "{said} (sign in again with `claude /login` on the gateway's host, as the \
                     user the gateway runs as)"
                ),
            };
        }
        match kind {
            "billing_error" => ProviderError::QuotaOrRateLimit {
                status: 402,
                body: said,
                retry_after: None,
            },
            "overloaded" | "server_error" => ProviderError::Upstream {
                status: 529,
                body: said,
                retry_after: None,
            },
            "model_not_found" | "invalid_request" => ProviderError::BadRequest {
                status: 400,
                body: said,
            },
            _ => ProviderError::Upstream {
                status: 502,
                body: said,
                retry_after: None,
            },
        }
    }
}

/// A fresh id for a tool call the model wrote.
fn call_id(n: usize) -> String {
    let mut bytes = [0u8; 12];
    if getrandom::fill(&mut bytes).is_err() {
        return format!("toolu_cli_{n}");
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("toolu_cli_{hex}")
}

/// The reply's text as content blocks: its text, and each call it wrote
/// that reads as one as a `tool_use`. A call that does not read stays text.
fn blocks(text: &str) -> (Vec<Value>, bool) {
    let mut content = Vec::new();
    let mut called = false;
    let mut said = String::new();
    let mut rest = text;
    while let Some(open) = rest.find(CALL_OPEN) {
        let after = &rest[open + CALL_OPEN.len()..];
        let Some(close) = after.find(CALL_CLOSE) else {
            break;
        };
        said.push_str(&rest[..open]);
        let body = after[..close].trim();
        let call = serde_json::from_str::<Value>(body).ok().and_then(|v| {
            let name = v.get("name")?.as_str()?.to_string();
            let input = match v.get("input") {
                Some(Value::Object(o)) => Value::Object(o.clone()),
                None | Some(Value::Null) => json!({}),
                Some(_) => return None,
            };
            Some((name, input))
        });
        match call {
            Some((name, input)) => {
                if !said.trim().is_empty() {
                    content.push(json!({"type": "text", "text": said.trim()}));
                }
                said.clear();
                content.push(json!({
                    "type": "tool_use",
                    "id": call_id(content.len()),
                    "name": name,
                    "input": input,
                }));
                called = true;
            }
            None => {
                said.push_str(&rest[open..open + CALL_OPEN.len() + close + CALL_CLOSE.len()]);
            }
        }
        rest = &after[close + CALL_CLOSE.len()..];
    }
    said.push_str(rest);
    if !said.trim().is_empty() {
        content.push(json!({"type": "text", "text": said.trim()}));
    }
    (content, called)
}

/// The Messages answer of a run that succeeded.
fn response(model: &str, result: &Value) -> AnthropicResponse {
    let text = result
        .get("result")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (content, called) = blocks(text);
    let stop_reason = if called {
        "tool_use".to_string()
    } else {
        result
            .get("stop_reason")
            .and_then(Value::as_str)
            .filter(|s| *s == "max_tokens")
            .unwrap_or("end_turn")
            .to_string()
    };
    let usage = result
        .get("usage")
        .map_or_else(AnthropicUsage::unreported, |u| {
            let n = |key: &str| u.get(key).and_then(Value::as_u64);
            AnthropicUsage {
                input_tokens: n("input_tokens").unwrap_or(0),
                output_tokens: n("output_tokens").unwrap_or(0),
                cache_creation_input_tokens: n("cache_creation_input_tokens"),
                cache_read_input_tokens: n("cache_read_input_tokens"),
                unreported: false,
            }
        });
    AnthropicResponse {
        id: result
            .get("uuid")
            .or_else(|| result.get("session_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        model: model.to_string(),
        role: "assistant".into(),
        content: Value::Array(content),
        stop_reason: Some(stop_reason),
        usage,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use crate::llm_proxy::AnthropicMessage;

    fn request(messages: Vec<AnthropicMessage>, tools: Option<Value>) -> AnthropicRequest {
        AnthropicRequest {
            model: "sonnet".into(),
            max_tokens: 1024,
            reasoning: None,
            messages,
            system: Some("You are Kestrel.".into()),
            system_stable: 0,
            temperature: None,
            tools,
        }
    }

    fn user(content: Value) -> AnthropicMessage {
        AnthropicMessage {
            role: "user".into(),
            content,
        }
    }

    fn weather() -> Value {
        json!([{
            "name": "get_weather",
            "description": "The weather in a city.",
            "input_schema": {"type": "object", "properties": {"city": {"type": "string"}}},
        }])
    }

    #[test]
    fn a_run_is_only_a_model() {
        let mut r = request(vec![user(json!("hi"))], None);
        r.reasoning = Some(Reasoning::Effort("high".into()));
        let args = arguments(&r, Path::new("/tmp/x/system.md"));
        let at = |flag: &str| args.iter().position(|a| a == flag).expect(flag);
        assert_eq!(args[at("--tools") + 1], "");
        assert_eq!(args[at("--disallowedTools") + 1], "*");
        assert_eq!(args[at("--setting-sources") + 1], "project,local");
        assert_eq!(args[at("--model") + 1], "sonnet");
        assert_eq!(args[at("--system-prompt-file") + 1], "/tmp/x/system.md");
        assert_eq!(args[at("--effort") + 1], "high");
        for flag in [
            "-p",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--disable-slash-commands",
        ] {
            at(flag);
        }
        assert!(
            !args.iter().any(|a| a == "--bare"),
            "--bare never reads the sign-in"
        );
    }

    #[test]
    fn tools_are_described_in_the_prompt_only_when_there_are_some() {
        let plain = system_prompt(&request(vec![], None));
        assert_eq!(plain, "You are Kestrel.");
        let with = system_prompt(&request(vec![], Some(weather())));
        assert!(with.starts_with("You are Kestrel.\n\n# Calling tools"));
        assert!(with.contains("\"get_weather\"") && with.contains("\"city\""));
    }

    #[test]
    fn the_conversation_goes_in_as_one_message() {
        assert_eq!(
            conversation(&request(vec![user(json!("Hello"))], None)),
            "Hello"
        );
        let turns = vec![
            user(json!([
                {"type": "text", "text": "Weather in Berlin?"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "AA=="}},
            ])),
            AnthropicMessage {
                role: "assistant".into(),
                content: json!([
                    {"type": "thinking", "thinking": "hidden"},
                    {"type": "text", "text": "Looking."},
                    {"type": "tool_use", "id": "t1", "name": "get_weather", "input": {"city": "Berlin"}},
                ]),
            },
            user(json!([
                {"type": "tool_result", "tool_use_id": "t1", "content": "12 C, rain"},
                {"type": "tool_result", "tool_use_id": "t2", "content": [{"type": "text", "text": "no such city"}], "is_error": true},
            ])),
        ];
        let text = conversation(&request(turns, Some(weather())));
        assert!(text.starts_with("<conversation>\n<user>\nWeather in Berlin?\n[image not shown"));
        assert!(text.contains(
            "<assistant>\nLooking.\n<tool_call>{\"name\": \"get_weather\", \"input\": {\"city\":\"Berlin\"}}</tool_call>\n</assistant>"
        ));
        assert!(text.contains("<tool_result>\n12 C, rain\n</tool_result>"));
        assert!(text.contains("<tool_result error=\"true\">\nno such city\n</tool_result>"));
        assert!(!text.contains("hidden"), "thinking is not sent back");
        assert!(text.ends_with("going on from where the conversation ends."));
    }

    #[test]
    fn calls_are_not_shown_as_they_are_written() {
        let events = std::sync::Mutex::new(Vec::new());
        let sink = |e: TextEvent<'_>| {
            let (kind, piece) = match e {
                TextEvent::Text(t) => ("text", t),
                TextEvent::ToolInput(t) => ("call", t),
                _ => ("other", ""),
            };
            events.lock().unwrap().push((kind, piece.to_string()));
        };
        let mut shown = Shown::default();
        for piece in [
            "Look",
            "ing <",
            "tool_ca",
            "ll>{\"name\":",
            "\"x\"}</tool",
            "_call> <t",
            "here",
        ] {
            shown.push(piece, &sink);
        }
        shown.finish(&sink);
        let events = events.into_inner().unwrap();
        let of = |kind: &str| -> String {
            events
                .iter()
                .filter(|(k, _)| *k == kind)
                .map(|(_, p)| p.as_str())
                .collect()
        };
        assert_eq!(of("text"), "Looking  <there");
        assert_eq!(of("call"), "{\"name\":\"x\"}");
    }

    #[test]
    fn calls_the_model_wrote_are_tool_uses() {
        let (content, called) = blocks(
            "Checking both.\n<tool_call>{\"name\": \"get_weather\", \"input\": {\"city\": \"Berlin\"}}</tool_call>\n\
             <tool_call>{\"name\": \"get_weather\", \"input\": {\"city\": \"Paris\"}}</tool_call>",
        );
        assert!(called);
        assert_eq!(content.len(), 3);
        assert_eq!(
            content[0],
            json!({"type": "text", "text": "Checking both."})
        );
        assert_eq!(content[1]["name"], "get_weather");
        assert_eq!(content[2]["input"]["city"], "Paris");
        assert_ne!(content[1]["id"], content[2]["id"]);
        assert!(content[1]["id"].as_str().unwrap().starts_with("toolu_cli_"));

        // One that does not read stays text, as does a reply without any.
        let (content, called) = blocks("Here: <tool_call>{not json}</tool_call> done");
        assert!(!called);
        assert_eq!(
            content,
            vec![json!({"type": "text", "text": "Here: <tool_call>{not json}</tool_call> done"})]
        );
        let (content, called) = blocks("Just text.");
        assert!(!called);
        assert_eq!(content.len(), 1);
    }

    #[test]
    fn a_limit_a_sign_in_and_other_failures_are_told_apart() {
        let limited = Run {
            limited: Some(Some(chrono::Utc::now().timestamp() + 3600)),
            ..Run::default()
        };
        match limited.error("You've hit your session limit · resets 3:45pm".into()) {
            ProviderError::QuotaOrRateLimit {
                status: 429,
                retry_after: Some(wait),
                ..
            } => {
                assert!(wait > Duration::from_secs(3000) && wait <= Duration::from_secs(3600));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            Run::default().error("You've hit your weekly limit · resets Mon 12:00am".into()),
            ProviderError::QuotaOrRateLimit {
                status: 429,
                retry_after: None,
                ..
            }
        ));
        match Run::default().error("Not logged in · Please run /login".into()) {
            ProviderError::Unauthorized { body } => assert!(body.contains("claude /login")),
            other => panic!("{other:?}"),
        }
        let retried = Run {
            retried: Some("model_not_found".into()),
            ..Run::default()
        };
        assert!(matches!(
            retried.error("no such model".into()),
            ProviderError::BadRequest { .. }
        ));
        assert!(matches!(
            Run::default().error("something else".into()),
            ProviderError::Upstream { status: 502, .. }
        ));
    }

    /// A stand-in for `claude`: keeps what it was run with in `dir`, then
    /// writes `output`.
    fn fake(dir: &Path, output: &str, code: i32) -> String {
        use std::os::unix::fs::PermissionsExt as _;
        let out = dir.join("out.jsonl");
        std::fs::write(&out, output).unwrap();
        let script = dir.join("claude");
        let d = dir.display();
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\ncat > {d}/stdin.txt\nenv > {d}/env.txt\nprintf '%s\\n' \"$@\" > {d}/args.txt\n\
                 cp system.md {d}/system.txt\npwd > {d}/pwd.txt\ncat {}\nexit {code}\n",
                out.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script.display().to_string()
    }

    async fn run(
        command: &str,
        r: &AnthropicRequest,
    ) -> (Result<AnthropicResponse, ProviderError>, Vec<String>) {
        let shown = std::sync::Mutex::new(Vec::new());
        let sink = |e: TextEvent<'_>| {
            if let TextEvent::Text(t) = e {
                shown.lock().unwrap().push(t.to_string());
            }
        };
        let out = ClaudeCliProvider
            .stream(&reqwest::Client::new(), command, "", r, &sink)
            .await;
        (out, shown.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_run_answers_with_text_and_calls_and_sees_only_what_it_needs() {
        let dir = tempfile::tempdir().unwrap();
        let output = [
            json!({"type": "system", "subtype": "init", "tools": [], "apiKeySource": "none"}),
            json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "Checking. <tool_call>{\"name\": \"get_"}}}),
            json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "weather\", \"input\": {\"city\": \"Berlin\"}}</tool_call>"}}}),
            json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "resetsAt": 1}}),
            json!({"type": "result", "subtype": "success", "is_error": false, "uuid": "u1",
                   "result": "Checking. <tool_call>{\"name\": \"get_weather\", \"input\": {\"city\": \"Berlin\"}}</tool_call>",
                   "usage": {"input_tokens": 3, "output_tokens": 20, "cache_creation_input_tokens": 500, "cache_read_input_tokens": 0}}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        let command = fake(dir.path(), &output, 0);
        let r = request(
            vec![
                user(json!("Weather in Berlin?")),
                AnthropicMessage {
                    role: "assistant".into(),
                    content: json!("Which unit?"),
                },
                user(json!("Celsius")),
            ],
            Some(weather()),
        );
        let (answer, shown) = run(&command, &r).await;
        let answer = answer.expect("answer");
        assert_eq!(answer.stop_reason.as_deref(), Some("tool_use"));
        assert_eq!(answer.content[0]["text"], "Checking.");
        assert_eq!(answer.content[1]["name"], "get_weather");
        assert_eq!(answer.usage.output_tokens, 20);
        assert_eq!(answer.usage.cache_creation_input_tokens, Some(500));
        assert_eq!(shown.concat(), "Checking. ", "the call is not shown");

        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert!(read("stdin.txt").contains("<assistant>\nWhich unit?\n</assistant>"));
        assert!(read("system.txt").contains("get_weather"));
        assert!(read("args.txt").lines().any(|a| a == "sonnet"));
        // Its own empty directory, removed after.
        let pwd = read("pwd.txt");
        assert!(pwd.trim().contains("havn-claude-"));
        assert!(!Path::new(pwd.trim()).exists());
        // Nothing of the gateway's environment but what it needs: never a
        // key that would take the place of the sign-in, nor the gateway's.
        for line in read("env.txt").lines() {
            let name = line.split('=').next().unwrap_or_default();
            assert!(
                PASSED_ENV.contains(&name)
                    || matches!(
                        name,
                        "CLAUDE_CODE_DISABLE_AUTO_MEMORY" | "PWD" | "SHLVL" | "_" | "OLDPWD"
                    ),
                "{name} reached the command"
            );
        }
        assert!(read("env.txt").contains("CLAUDE_CODE_DISABLE_AUTO_MEMORY=1"));
    }

    #[tokio::test]
    async fn a_run_that_hit_the_limit_waits_until_it_resets() {
        let dir = tempfile::tempdir().unwrap();
        let resets = chrono::Utc::now().timestamp() + 7200;
        let output = [
            json!({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected", "resetsAt": resets, "rateLimitType": "five_hour"}}),
            json!({"type": "result", "subtype": "success", "is_error": true, "result": "You've hit your session limit · resets 3:45pm"}),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        let command = fake(dir.path(), &output, 1);
        let (answer, _) = run(&command, &request(vec![user(json!("hi"))], None)).await;
        match answer {
            Err(ProviderError::QuotaOrRateLimit {
                status: 429,
                body,
                retry_after: Some(wait),
            }) => {
                assert!(body.contains("session limit"));
                assert!(wait > Duration::from_secs(7000));
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_command_that_is_not_there_is_said_so() {
        let (answer, _) = run(
            "/nonexistent/claude",
            &request(vec![user(json!("hi"))], None),
        )
        .await;
        match answer {
            Err(ProviderError::Transport(why)) => {
                assert!(why.contains("cannot run /nonexistent/claude"))
            }
            other => panic!("{other:?}"),
        }
    }
}
