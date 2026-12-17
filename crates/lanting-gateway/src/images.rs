//! `generate_image` (issue #443): the agent describes a picture, and may
//! name one of its workspace to change; the gateway has the model of
//! `[images]` make it, on the agent owner's credentials, and puts it in the
//! workspace. The agent never holds a key.
//!
//! ```toml
//! [images]
//! model   = "openrouter:google/gemini-nano-banana-3" # an image model of openai, openrouter or
//!                                                    # gemini, or of an [llm.endpoints] server
//!                                                    # with api = "openai"
//! per_day = 20                                       # default: pictures an agent makes a day (UTC)
//! ```
//!
//! The model need not be in `[[llm.models]]`: it answers no chat. Three APIs
//! are spoken, each provider's own; a server of one's own takes OpenAI's.

use std::path::Path;
use std::time::Duration;

use lanting_db::repo::credential_usage::{self, Caps, Reservation, Used};
use lanting_db::repo::credentials::Credential;
use lanting_proto::GatewayToolSpec;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_files::WorkspaceDir;
use crate::transcribe::{Gateway, ModelCall, UserCall, model_call};

/// `[images]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Images {
    /// `provider:model`.
    pub model: String,
    /// Pictures an agent makes in a day, UTC.
    #[serde(default = "default_per_day")]
    pub per_day: u32,
}

fn default_per_day() -> u32 {
    20
}

/// The API a picture is asked of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Api {
    /// `own`: OpenAI's, not a server that speaks like it.
    OpenAi {
        own: bool,
    },
    OpenRouter,
    Gemini,
}

impl Images {
    /// The provider, and its model.
    fn parts(&self) -> Result<(&str, &str), String> {
        self.model
            .split_once(':')
            .filter(|(provider, model)| !provider.is_empty() && !model.is_empty())
            .ok_or_else(|| {
                format!(
                    "[images] model = {:?} must be provider:model, such as \
                     openrouter:google/gemini-nano-banana-3",
                    self.model
                )
            })
    }

    fn api(&self, endpoints: &crate::config::Endpoints) -> Result<Api, String> {
        let (provider, model) = self.parts()?;
        match (provider, endpoints.api_of(provider)) {
            ("openrouter", _) => Ok(Api::OpenRouter),
            ("gemini", _) if crate::llm_proxy::is_plain_model_name(model) => Ok(Api::Gemini),
            ("gemini", _) => Err(format!("[images] model = {:?} names no model", self.model)),
            (_, Some("openai")) => Ok(Api::OpenAi {
                own: provider == "openai",
            }),
            (_, Some(api)) => Err(format!(
                "[images] model = {:?}: {provider} speaks the {api} API, which makes no pictures",
                self.model
            )),
            (_, None) => Err(format!(
                "[images] model = {:?}: there is no provider {provider:?}",
                self.model
            )),
        }
    }

    /// What is wrong with it.
    ///
    /// # Errors
    ///
    /// In words for the operator.
    pub fn check(&self, endpoints: &crate::config::Endpoints) -> Result<(), String> {
        self.api(endpoints)?;
        if self.per_day == 0 {
            return Err(
                "[images] per_day = 0 makes no pictures: leave [images] out instead".into(),
            );
        }
        Ok(())
    }
}

pub const TOOL_NAME: &str = "generate_image";
/// How long a picture may take: complex ones take minutes.
pub const TOOL_DEADLINE: Duration = Duration::from_secs(280);
/// How long the runtime waits for the gateway's answer, which comes first.
const RUNTIME_WAITS: u64 = 300;
/// `generate_image` calls one user's agents make in a minute.
pub const TOOL_PER_USER_PER_MINUTE: u32 = 10;
/// Pictures made at once, across all agents: each is held in memory.
static TOOL_RUNNING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
/// Most of a description sent, in characters.
const MAX_PROMPT_CHARS: usize = 8_000;
/// Largest picture sent to be changed, and largest answer read.
const MAX_SENT_BYTES: u64 = 15 * 1024 * 1024;
const MAX_ANSWER_BYTES: usize = 32 * 1024 * 1024;
/// How long a call waits for its turn: after that too little is left of its
/// time to have a picture made and paid for.
const TURN: Duration = Duration::from_secs(60);
/// Free space a picture leaves on the filesystem at least.
const MIN_FREE_BYTES: u64 = 1024 * 1024 * 1024;
/// Where pictures go in a workspace.
const FOLDER: &str = "images";
/// What usage rows of pictures have before the provider, which tells them
/// from model calls.
pub const USAGE_PREFIX: &str = "image:";
/// Tokens a picture is held to take until its provider says: about what a
/// large one does.
const TOKENS_OUT: i64 = 6_000;
/// And one that is sent to be changed.
const TOKENS_SENT: i64 = 2_000;

/// The shapes a picture may have, and OpenAI's size for each: every size a
/// multiple of 16.
const SHAPES: [(&str, &str); 7] = [
    ("1:1", "1024x1024"),
    ("3:2", "1536x1024"),
    ("2:3", "1024x1536"),
    ("4:3", "1280x960"),
    ("3:4", "960x1280"),
    ("16:9", "1536x864"),
    ("9:16", "864x1536"),
];

/// The `generate_image` tool, as `how` makes pictures.
#[must_use]
pub fn spec(how: &Images) -> GatewayToolSpec {
    GatewayToolSpec {
        name: TOOL_NAME.into(),
        description: format!(
            "Make a picture from a description, or change one of your workspace: the gateway has \
             an image model make it, saves it in images/ of your workspace and sends it to the \
             conversation you answer, so do not send it again. Describe what is to be seen, the \
             style, and any words to appear in it, in full: the model sees nothing of this \
             conversation. It costs the user's credits, so make one only when a picture is \
             wanted; you can make {} a day. It may take some minutes. Look at the result with \
             view_image only when its details matter.",
            how.per_day
        ),
        input_schema: json!({
            "type": "object",
            "properties": {
                "prompt": {
                    "type": "string",
                    "description": "What the picture shows, or how the one at path is to be changed."
                },
                "path": {
                    "type": "string",
                    "description": "A PNG, JPEG or WebP picture to change, relative to your workspace. Leave it out for a new one."
                },
                "shape": {
                    "type": "string",
                    "enum": SHAPES.map(|(shape, _)| shape),
                    "description": "Width to height; left to the model when not given."
                },
                "name": {
                    "type": "string",
                    "description": "A short name for the file, without an extension."
                }
            },
            "required": ["prompt"],
            "additionalProperties": false
        }),
        timeout_secs: Some(RUNTIME_WAITS),
    }
}

/// What the agent asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    prompt: String,
    /// A picture to change.
    pub path: Option<String>,
    shape: Option<(&'static str, &'static str)>,
    name: String,
}

/// Read the tool's `input`.
///
/// # Errors
///
/// For the agent.
pub fn asked(input: &Value) -> Result<Asked, String> {
    let text = |field: &str| {
        input
            .get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let prompt = text("prompt").ok_or("missing required field: prompt")?;
    if prompt.chars().count() > MAX_PROMPT_CHARS {
        return Err(format!("the prompt is over {MAX_PROMPT_CHARS} characters"));
    }
    let shape = match text("shape") {
        None => None,
        Some(shape) => Some(
            SHAPES
                .into_iter()
                .find(|(s, _)| *s == shape)
                .ok_or_else(|| format!("shape is one of {}", SHAPES.map(|(s, _)| s).join(", ")))?,
        ),
    };
    // A path is taken whole: the hook rules the runtime checked saw it.
    let path = input
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map(str::to_string);
    if path.as_ref().is_some_and(|p| p.chars().count() > 1024) {
        return Err("the path is over 1024 characters".into());
    }
    Ok(Asked {
        prompt: prompt.into(),
        path,
        shape,
        name: file_stem(text("name").unwrap_or(prompt)),
    })
}

/// `text` as a file's name without its extension: some words of it.
fn file_stem(text: &str) -> String {
    let mut out = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.chars().count() >= 40 {
            break;
        }
    }
    let out = out.trim_matches('-');
    if out.is_empty() {
        "picture".into()
    } else {
        out.into()
    }
}

/// The media type and extension of a picture by its first bytes.
fn kind_of(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

/// A picture made.
#[derive(Debug)]
pub struct Made {
    /// In the workspace.
    pub path: String,
    pub bytes: Vec<u8>,
    pub size: usize,
    pub media_type: &'static str,
    /// Which of its agent's of the day it is.
    pub of_day: i64,
}

/// `generate_image` for `agent`: what is `asked`, made with `how` and put in
/// its workspace `workspace`, once its policy allows it, no other picture of
/// its owner's agents is being made and its day has room. Answered by
/// `deadline`.
///
/// # Errors
///
/// For the agent.
pub async fn run_tool(
    gateway: Gateway<'_>,
    agent: &lanting_db::repo::agents::Agent,
    how: &Images,
    workspace: std::path::PathBuf,
    asked: &Asked,
    deadline: tokio::time::Instant,
) -> Result<Made, String> {
    let policy = crate::policy_resolver::for_session(gateway.db, agent, gateway.multi_user).await;
    if !policy.permissions.generates_images() {
        return Err("this agent's policy does not allow making pictures".into());
    }
    if !crate::llm_proxy::model_allowed(&policy.allowed_models, &how.model) {
        return Err(format!(
            "the image model {:?} is not allowed by this agent's policy",
            how.model
        ));
    }
    let late = || {
        format!(
            "the picture took longer than {}s; try a simpler one",
            TOOL_DEADLINE.as_secs()
        )
    };
    // One at a time for a user, so that the day's count holds.
    let Some(_mine) = UserCall::take(TOOL_NAME, agent.owner_id) else {
        return Err(
            "another picture for this user's agents is being made; wait for it to end".into(),
        );
    };
    let _turn = tokio::time::timeout(TURN, TOOL_RUNNING.acquire())
        .await
        .map_err(|_| "others' pictures are being made; try again later".to_string())?
        .map_err(|e| format!("making pictures is closed: {e}"))?;
    let today = crate::credential_resolver::today_start_utc_rfc3339();
    let made = credential_usage::count_of_agent(gateway.db, agent.id, USAGE_PREFIX, &today)
        .await
        .map_err(|e| format!("the pictures of today could not be counted: {e}"))?;
    if made >= i64::from(how.per_day) {
        return Err(format!(
            "this agent has made its {} pictures of the day (UTC); the operator sets how many in \
             [images] per_day",
            how.per_day
        ));
    }
    let sent = match &asked.path {
        None => None,
        Some(path) => {
            let (root, path) = (workspace.clone(), path.clone());
            let (name, bytes) = tokio::task::spawn_blocking(move || {
                crate::outbox::named_file(&root, &path, MAX_SENT_BYTES)
            })
            .await
            .map_err(|e| format!("reading the picture failed: {e}"))??;
            let (media_type, _) = kind_of(&bytes)
                .ok_or_else(|| format!("{name:?} is not a PNG, JPEG or WebP picture"))?;
            Some(Sent { bytes, media_type })
        }
    };
    // Before it is paid for: there is a place for it.
    let root = workspace.clone();
    tokio::task::spawn_blocking(move || {
        folder(&root).and_then(|f| f.require_free(MAX_ANSWER_BYTES as u64 + MIN_FREE_BYTES))
    })
    .await
    .map_err(|e| format!("looking at {FOLDER}/ failed: {e}"))?
    .map_err(|e| format!("no picture can be put in {FOLDER}/ of your workspace: {e}"))?;
    let call = model_call(gateway, agent, &policy);
    let bytes = make(
        gateway.http,
        &call,
        how,
        asked,
        sent.as_ref(),
        deadline,
        &late,
    )
    .await?;
    let (media_type, extension) =
        kind_of(&bytes).ok_or("the image model answered with what is not a picture")?;
    let stem = asked.name.clone();
    let (path, bytes) = tokio::task::spawn_blocking(move || {
        keep(&workspace, &stem, extension, &bytes).map(|path| (path, bytes))
    })
    .await
    .map_err(|e| format!("saving the picture failed: {e}"))?
    .map_err(|e| format!("the picture was made and could not be saved: {e}"))?;
    Ok(Made {
        path,
        size: bytes.len(),
        bytes,
        media_type,
        of_day: made + 1,
    })
}

/// `images/` of `workspace`, made when it is missing.
fn folder(workspace: &Path) -> std::io::Result<WorkspaceDir> {
    let ws = WorkspaceDir::open(workspace)?;
    ws.create_subdir_if_missing(FOLDER)?;
    ws.subdir(FOLDER)?
        .ok_or_else(|| std::io::ErrorKind::NotFound.into())
}

/// Have a small picture made with `how`, to see that it works: it, and its
/// media type.
///
/// # Errors
///
/// For the operator.
pub async fn try_one(
    http: &reqwest::Client,
    call: &ModelCall<'_>,
    how: &Images,
) -> Result<(Vec<u8>, &'static str), String> {
    let asked = Asked {
        prompt: "A plain blue circle on a white background, nothing else.".into(),
        path: None,
        shape: Some(SHAPES[0]),
        name: String::new(),
    };
    let late = || format!("no picture came within {}s", TOOL_DEADLINE.as_secs());
    let deadline = tokio::time::Instant::now() + TOOL_DEADLINE;
    let bytes = make(http, call, how, &asked, None, deadline, &late).await?;
    let (media_type, _) =
        kind_of(&bytes).ok_or("the image model answered with what is not a picture")?;
    Ok((bytes, media_type))
}

/// Put a picture in `images/` of `workspace`, under a name that is free;
/// where it is there. Blocks.
fn keep(workspace: &Path, stem: &str, extension: &str, bytes: &[u8]) -> std::io::Result<String> {
    let folder = folder(workspace)?;
    for n in 1..1000 {
        let name = if n == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem}-{n}.{extension}")
        };
        if folder.create_new(&name, bytes)? {
            return Ok(format!("{FOLDER}/{name}"));
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// A picture to be changed.
struct Sent {
    bytes: Vec<u8>,
    media_type: &'static str,
}

/// Why a picture was not made, and the tokens its provider says it took all
/// the same.
#[derive(Debug)]
enum Failed {
    /// This credential's, or passing, and nothing was made: the next may do.
    Next(String),
    /// Nothing was made, whatever it is asked with.
    Refused(String, Option<Used>),
    /// It may have been made, and paid for: it counts as one.
    Unknown(String, Option<Used>),
}

/// Have a picture made, with the first credential that does, each call
/// counted against its caps and the agent's budget.
async fn make(
    http: &reqwest::Client,
    call: &ModelCall<'_>,
    how: &Images,
    asked: &Asked,
    sent: Option<&Sent>,
    deadline: tokio::time::Instant,
    late: &(dyn Fn() -> String + Sync),
) -> Result<Vec<u8>, String> {
    let api = how.api(&call.llm.endpoints)?;
    let (provider, model) = how.parts()?;
    let base_url = crate::llm_proxy::base_url_of(provider, call.llm)
        .ok_or_else(|| format!("there is no provider {provider:?}"))?;
    // An endpoint's keys are `llm:<name>` only, and it may take none.
    let own_server = call.llm.endpoints.get(provider).is_some();
    let lookup = if own_server {
        format!("llm:{provider}")
    } else {
        provider.to_string()
    };
    let chain = crate::credential_resolver::resolve_for_user(
        call.db,
        call.billing.user_id,
        call.billing.agent_team,
        &lookup,
    )
    .await
    .map_err(|e| format!("credential lookup failed: {e}"))?;
    let chain: Vec<Option<Credential>> = if !chain.is_empty() {
        chain.into_iter().map(Some).collect()
    } else if own_server {
        vec![None]
    } else {
        return Err(format!(
            "there is no credential for {provider}, whose model makes the pictures; the user adds \
             one on the dashboard's credentials page"
        ));
    };
    let usage = format!("{USAGE_PREFIX}{provider}");
    let tokens_in = i64::try_from(asked.prompt.len()).unwrap_or(i64::MAX) / 3
        + if sent.is_some() { TOKENS_SENT } else { 0 };
    let mut last = None;
    for credential in chain {
        let key = match &credential {
            None => None,
            Some(credential) => {
                let keyring = call
                    .keyring
                    .ok_or("credential encryption is not configured")?;
                let opened = keyring.open(&credential.api_key_ciphertext).await.ok();
                let Some(key) = opened.and_then(|key| String::from_utf8(key).ok()) else {
                    last = Some(format!("a credential for {provider} could not be read"));
                    continue;
                };
                Some(key)
            }
        };
        let caps = Caps {
            agent_tokens: call.billing.enforced_agent_tokens(),
            ..credential
                .as_ref()
                .map(crate::credential_resolver::credential_caps)
                .unwrap_or_default()
        };
        let day_start = crate::credential_resolver::today_start_utc_rfc3339();
        let minute_start = crate::credential_resolver::minute_ago_utc_rfc3339();
        let reserved = credential_usage::reserve(
            call.db,
            Reservation {
                paid_by: call.billing.paid_by.as_ref(),
                credential_id: credential.as_ref().map(|c| c.id),
                user_id: call.billing.user_id,
                agent_id: call.billing.agent_id,
                provider: &usage,
                model,
                tokens_in,
                max_tokens_out: TOKENS_OUT,
                min_tokens_out: TOKENS_OUT,
                caps,
                day_start: &day_start,
                minute_start: &minute_start,
            },
        )
        .await
        .map_err(|e| format!("could not record the picture's use: {e}"))?;
        let Some(reserved) = reserved else {
            last = Some(
                "the limits on tokens a day, or on calls a minute, leave no room for a picture"
                    .to_string(),
            );
            continue;
        };
        let request = request(http, api, &base_url, model, asked, sent, key.as_deref());
        let answer = match tokio::time::timeout_at(deadline, answered(request, api)).await {
            Ok(answer) => answer,
            Err(_) => Err(Failed::Unknown(late(), None)),
        };
        match answer {
            Ok(picture) => {
                let used = picture.used.unwrap_or(Used {
                    tokens_in,
                    tokens_out: TOKENS_OUT,
                    ..Used::default()
                });
                if let Err(e) = credential_usage::settle(call.db, &reserved.id, model, used).await {
                    tracing::warn!(error = %e, "settling a picture's use failed");
                }
                return Ok(picture.bytes);
            }
            Err(Failed::Unknown(why, used)) => {
                if let Some(used) = used
                    && let Err(e) =
                        credential_usage::settle(call.db, &reserved.id, model, used).await
                {
                    tracing::warn!(error = %e, "settling a picture's use failed");
                }
                return Err(why);
            }
            Err(Failed::Refused(why, None)) => {
                release(call, &reserved.id).await;
                return Err(why);
            }
            // The model thought about it: a call, and no picture.
            Err(Failed::Refused(why, Some(used))) => {
                if let Err(e) =
                    credential_usage::settle_as(call.db, &reserved.id, provider, model, used).await
                {
                    tracing::warn!(error = %e, "settling a refused picture's use failed");
                }
                return Err(why);
            }
            Err(Failed::Next(why)) => {
                release(call, &reserved.id).await;
                last = Some(why);
            }
        }
    }
    Err(last.unwrap_or_else(|| "no credential makes pictures".into()))
}

async fn release(call: &ModelCall<'_>, reserved: &str) {
    if let Err(e) = credential_usage::release(call.db, reserved).await {
        tracing::warn!(error = %e, "releasing a picture's reservation failed");
    }
}

/// The request for a picture, as `api` takes it.
fn request(
    http: &reqwest::Client,
    api: Api,
    base_url: &str,
    model: &str,
    asked: &Asked,
    sent: Option<&Sent>,
    key: Option<&str>,
) -> reqwest::RequestBuilder {
    let base_url = base_url.trim_end_matches('/');
    let request = match api {
        Api::Gemini => {
            let mut parts = vec![json!({"text": asked.prompt})];
            if let Some(sent) = sent {
                parts.push(json!({"inline_data": {
                    "mime_type": sent.media_type,
                    "data": crate::llm_proxy::base64(&sent.bytes),
                }}));
            }
            let mut body = json!({
                "contents": [{"role": "user", "parts": parts}],
                "generationConfig": {"responseModalities": ["TEXT", "IMAGE"]},
            });
            if let Some((shape, _)) = asked.shape {
                body["generationConfig"]["imageConfig"] = json!({"aspectRatio": shape});
            }
            let request = http
                .post(format!("{base_url}/models/{model}:generateContent"))
                .json(&body);
            return match key {
                Some(key) => request.header("x-goog-api-key", key),
                None => request,
            };
        }
        Api::OpenRouter => {
            let mut body = json!({"model": model, "prompt": asked.prompt, "n": 1});
            if let Some((shape, _)) = asked.shape {
                body["aspect_ratio"] = json!(shape);
            }
            if let Some(sent) = sent {
                body["input_references"] = json!([{
                    "type": "image_url",
                    "image_url": {"url": format!(
                        "data:{};base64,{}",
                        sent.media_type,
                        crate::llm_proxy::base64(&sent.bytes)
                    )},
                }]);
            }
            http.post(format!("{base_url}/images")).json(&body)
        }
        Api::OpenAi { own } => {
            let mut fields = vec![("model", model), ("prompt", &asked.prompt), ("n", "1")];
            if let Some((_, size)) = asked.shape {
                fields.push(("size", size));
            }
            // OpenAI's models always answer so, and refuse to be told.
            if !own {
                fields.push(("response_format", "b64_json"));
            }
            match sent {
                None => {
                    let mut body: serde_json::Map<String, Value> = fields
                        .into_iter()
                        .map(|(name, value)| (name.to_string(), json!(value)))
                        .collect();
                    body.insert("n".into(), json!(1));
                    http.post(format!("{base_url}/images/generations"))
                        .json(&body)
                }
                Some(sent) => {
                    let extension = kind_of(&sent.bytes).map_or("png", |(_, e)| e);
                    let part = reqwest::multipart::Part::bytes(sent.bytes.clone())
                        .file_name(format!("picture.{extension}"));
                    // Its media type is one of ours, which are well formed.
                    let part = match part.mime_str(sent.media_type) {
                        Ok(part) => part,
                        Err(_) => reqwest::multipart::Part::bytes(sent.bytes.clone())
                            .file_name(format!("picture.{extension}")),
                    };
                    let form = fields
                        .into_iter()
                        .fold(reqwest::multipart::Form::new(), |form, (name, value)| {
                            form.text(name.to_string(), value.to_string())
                        })
                        .part("image[]", part);
                    http.post(format!("{base_url}/images/edits"))
                        .multipart(form)
                }
            }
        }
    };
    match key {
        Some(key) => request.bearer_auth(key),
        None => request,
    }
}

/// A picture as it was answered.
#[derive(Debug)]
struct Picture {
    bytes: Vec<u8>,
    used: Option<Used>,
}

/// Send `request`, and read the picture of its answer.
async fn answered(request: reqwest::RequestBuilder, api: Api) -> Result<Picture, Failed> {
    // The gateway's client has a limit of its own, for pages and models.
    let mut response = match request.timeout(TOOL_DEADLINE).send().await {
        Ok(response) => response,
        Err(e) if e.is_connect() || e.is_builder() => {
            return Err(Failed::Next(format!(
                "the image model could not be reached: {}",
                e.without_url()
            )));
        }
        Err(e) => {
            return Err(Failed::Unknown(
                format!("the image model did not answer: {}", e.without_url()),
                None,
            ));
        }
    };
    let status = response.status();
    let mut body = Vec::new();
    while let Some(piece) = response
        .chunk()
        .await
        .map_err(|e| Failed::Unknown(format!("the answer broke off: {}", e.without_url()), None))?
    {
        if body.len() + piece.len() > MAX_ANSWER_BYTES {
            return Err(Failed::Unknown("the picture is too large".into(), None));
        }
        body.extend_from_slice(&piece);
    }
    let answer: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if !status.is_success() {
        let why = told(&answer)
            .unwrap_or_else(|| String::from_utf8_lossy(&body).chars().take(300).collect());
        if is_refusal(&answer) {
            let why = format!("the image model refused this picture: {why}");
            return Err(Failed::Refused(why, None));
        }
        return Err(failure(status, &why, api));
    }
    drop(body);
    match api {
        Api::Gemini => gemini_picture(&answer),
        Api::OpenAi { .. } | Api::OpenRouter => listed_picture(&answer),
    }
}

/// What an error of `status`, which says `why`, comes to.
fn failure(status: reqwest::StatusCode, why: &str, api: Api) -> Failed {
    let told = format!("the image model answered {status}: {why}");
    match status.as_u16() {
        // What it says may show a part of the key.
        401 | 403 => {
            tracing::warn!(%status, error = %why, "an image model refused a credential");
            Failed::Next(format!(
                "the image model answered {status}: the credential does not do for it"
            ))
        }
        // Spent, or busy: nothing was made.
        402 | 429 | 503 => Failed::Next(told),
        // OpenRouter does not charge what its provider failed at.
        502 if api == Api::OpenRouter => Failed::Next(told),
        // What is in between gave up waiting, or broke; the model may not
        // have.
        408 | 500.. => Failed::Unknown(told, None),
        _ => Failed::Refused(told, None),
    }
}

/// The error an answer tells: an object's message, a text, or `detail`.
fn told(answer: &Value) -> Option<String> {
    let error = &answer["error"];
    let text = error["message"]
        .as_str()
        .or_else(|| error.as_str())
        .or_else(|| answer["detail"].as_str())
        .or_else(|| answer["message"].as_str())?;
    Some(text.chars().take(300).collect())
}

/// Whether an error says the picture itself is refused, not the caller.
fn is_refusal(answer: &Value) -> bool {
    let error = &answer["error"];
    [
        &error["code"],
        &error["type"],
        &error["metadata"]["error_type"],
        &answer["error_type"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .any(|code| {
        matches!(
            code,
            "moderation_blocked"
                | "image_generation_user_error"
                | "content_policy_violation"
                | "refusal"
        )
    })
}

fn number(v: &Value) -> Option<i64> {
    v.as_i64()
}

/// OpenAI's and OpenRouter's answer.
fn listed_picture(answer: &Value) -> Result<Picture, Failed> {
    let data = answer["data"][0]["b64_json"].as_str().ok_or_else(|| {
        let why = told(answer).unwrap_or_else(|| "it gave no reason".into());
        Failed::Unknown(
            format!("the image model answered without a picture: {why}"),
            None,
        )
    })?;
    let usage = &answer["usage"];
    let used = number(&usage["input_tokens"])
        .or_else(|| number(&usage["prompt_tokens"]))
        .zip(number(&usage["output_tokens"]).or_else(|| number(&usage["completion_tokens"])))
        .filter(|(tokens_in, tokens_out)| tokens_in + tokens_out > 0)
        .map(|(tokens_in, tokens_out)| Used {
            tokens_in,
            tokens_out,
            ..Used::default()
        });
    Ok(Picture {
        bytes: decoded(data)?,
        used,
    })
}

/// Gemini's: the first picture that is not one of its drafts. What it
/// refuses comes as a success.
fn gemini_picture(answer: &Value) -> Result<Picture, Failed> {
    let candidate = &answer["candidates"][0];
    let data = candidate["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["thought"].as_bool() != Some(true))
        .find_map(|part| {
            let inline = if part["inlineData"].is_object() {
                &part["inlineData"]
            } else {
                &part["inline_data"]
            };
            inline["data"].as_str()
        });
    let usage = &answer["usageMetadata"];
    let tokens = |of: &str| number(&usage[of]).unwrap_or(0);
    let used = number(&usage["promptTokenCount"]).map(|tokens_in| Used {
        tokens_in,
        tokens_out: tokens("candidatesTokenCount") + tokens("thoughtsTokenCount"),
        ..Used::default()
    });
    let Some(data) = data else {
        let blocked = answer["promptFeedback"]["blockReason"].as_str();
        let finish = candidate["finishReason"].as_str();
        let reason = blocked
            .or(finish)
            .map(str::to_string)
            .or_else(|| told(answer))
            .unwrap_or_else(|| "it gave no reason".into());
        let why = format!("the image model made no picture: {reason}");
        // For what it is of; else it may have been drawn and lost.
        let refused = blocked.is_some()
            || finish.is_some_and(|f| {
                ["SAFETY", "PROHIBITED", "BLOCKLIST", "SPII", "RECITATION"]
                    .iter()
                    .any(|word| f.contains(word))
            });
        return Err(if refused {
            Failed::Refused(why, used)
        } else {
            Failed::Unknown(why, used)
        });
    };
    Ok(Picture {
        bytes: decoded(data)?,
        // A picture takes some: none told is not told.
        used: used.filter(|used| used.tokens_out > 0),
    })
}

fn decoded(data: &str) -> Result<Vec<u8>, Failed> {
    use base64::Engine as _;
    // Some servers answer with a data URL.
    let data = data.split_once(";base64,").map_or(data, |(_, data)| data);
    base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .map_err(|e| Failed::Unknown(format!("the picture cannot be read: {e}"), None))
}

/// What the agent is told of a picture; `sent` as it was to its
/// conversation, or why not, `None` where it answers no one.
#[must_use]
pub fn told_made(made: &Made, how: &Images, sent: Option<&Result<(), String>>) -> String {
    let sent = match sent {
        Some(Ok(())) => " and sent to the conversation".to_string(),
        Some(Err(why)) => format!("; it was not sent to the conversation: {why}"),
        None => String::new(),
    };
    format!(
        "Saved as {:?} in your workspace ({}, {} KB){sent}. Picture {} of {} today.",
        made.path,
        made.media_type,
        made.size.div_ceil(1024),
        made.of_day,
        how.per_day
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    fn images(model: &str) -> Images {
        Images {
            model: model.into(),
            per_day: 3,
        }
    }

    fn endpoints() -> crate::config::Endpoints {
        toml::from_str(
            "[local]\napi = \"openai\"\nbase_url = \"http://127.0.0.1:1/v1\"\n\
             [other]\napi = \"anthropic\"\nbase_url = \"http://127.0.0.1:1\"\n",
        )
        .unwrap()
    }

    #[test]
    fn a_model_is_of_a_provider_that_makes_pictures() {
        let endpoints = endpoints();
        for (model, api) in [
            ("openai:gpt-image-2.6-flare", Api::OpenAi { own: true }),
            ("local:sdxl", Api::OpenAi { own: false }),
            ("openrouter:google/gemini-nano-banana-3", Api::OpenRouter),
            ("gemini:gemini-nano-banana-3", Api::Gemini),
        ] {
            assert_eq!(images(model).api(&endpoints), Ok(api), "{model}");
            assert!(images(model).check(&endpoints).is_ok());
        }
        for model in [
            "anthropic:claude-opus-5-5",
            "other:x",
            "none:x",
            "gemini:../x",
            "gemini:",
            "x",
        ] {
            assert!(images(model).check(&endpoints).is_err(), "{model}");
        }
        let mut none = images("openai:x");
        none.per_day = 0;
        assert!(none.check(&endpoints).is_err());
        let read: Images = toml::from_str("model = \"openai:x\"").unwrap();
        assert_eq!(read.per_day, 20);
    }

    #[test]
    fn what_is_asked_is_read_and_named() {
        let read = asked(&json!({"prompt": " A red fox, at dawn! ", "shape": "16:9"})).unwrap();
        assert_eq!(read.prompt, "A red fox, at dawn!");
        assert_eq!(read.name, "a-red-fox-at-dawn");
        assert_eq!(read.shape, Some(("16:9", "1536x864")));
        let read = asked(&json!({"prompt": "x", "name": "../../etc/passwd", "path": "a.png"}));
        let read = read.unwrap();
        assert_eq!(
            (read.name.as_str(), read.path.as_deref()),
            ("etc-passwd", Some("a.png"))
        );
        assert_eq!(asked(&json!({"prompt": "!!"})).unwrap().name, "picture");
        for wrong in [
            json!({}),
            json!({"prompt": " "}),
            json!({"prompt": "x", "shape": "5:1"}),
            json!({"prompt": "x".repeat(9000)}),
            json!({"prompt": "x", "path": "x".repeat(2000)}),
        ] {
            assert!(asked(&wrong).is_err());
        }
    }

    fn body(request: reqwest::RequestBuilder) -> (String, Value) {
        let request = request.build().unwrap();
        let body = request.body().and_then(reqwest::Body::as_bytes).unwrap();
        (
            request.url().to_string(),
            serde_json::from_slice(body).unwrap(),
        )
    }

    #[test]
    fn each_api_is_asked_its_own_way() {
        let http = reqwest::Client::new();
        let wish = asked(&json!({"prompt": "fox", "shape": "3:2"})).unwrap();
        let sent = Sent {
            bytes: PNG.to_vec(),
            media_type: "image/png",
        };
        let ask = |api, sent: Option<&Sent>| {
            request(&http, api, "http://h/v1/", "m", &wish, sent, Some("k"))
        };
        let (url, sent_body) = body(ask(Api::OpenAi { own: true }, None));
        assert_eq!(url, "http://h/v1/images/generations");
        assert_eq!(
            sent_body,
            json!({"model": "m", "prompt": "fox", "n": 1, "size": "1536x1024"})
        );
        let (_, sent_body) = body(ask(Api::OpenAi { own: false }, None));
        assert_eq!(sent_body["response_format"], "b64_json");
        let (url, sent_body) = body(ask(Api::OpenRouter, Some(&sent)));
        assert_eq!(url, "http://h/v1/images");
        assert_eq!(sent_body["aspect_ratio"], "3:2");
        let reference = &sent_body["input_references"][0]["image_url"]["url"];
        assert!(
            reference
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let gemini = ask(Api::Gemini, Some(&sent)).build().unwrap();
        assert_eq!(gemini.headers()["x-goog-api-key"], "k");
        assert!(gemini.headers().get("authorization").is_none());
        let (url, sent_body) = body(ask(Api::Gemini, Some(&sent)));
        assert_eq!(url, "http://h/v1/models/m:generateContent");
        assert_eq!(
            sent_body["generationConfig"]["imageConfig"]["aspectRatio"],
            "3:2"
        );
        assert_eq!(
            sent_body["contents"][0]["parts"][1]["inline_data"]["mime_type"],
            "image/png"
        );
        let edit = ask(Api::OpenAi { own: true }, Some(&sent)).build().unwrap();
        assert_eq!(edit.url().as_str(), "http://h/v1/images/edits");
        let kind = edit.headers()["content-type"].to_str().unwrap();
        assert!(kind.starts_with("multipart/form-data"));
    }

    #[test]
    fn each_answer_gives_its_picture_or_why_not() {
        let data = crate::llm_proxy::base64(PNG);
        let openai = json!({
            "data": [{"b64_json": data}],
            "usage": {"input_tokens": 5, "output_tokens": 70}
        });
        let picture = listed_picture(&openai).ok().unwrap();
        assert_eq!(picture.bytes, PNG);
        let used = picture.used.unwrap();
        assert_eq!((used.tokens_in, used.tokens_out), (5, 70));
        let local = json!({"data": [{"b64_json": format!("data:image/png;base64,{data}")}]});
        let picture = listed_picture(&local).ok().unwrap();
        assert!(picture.bytes == PNG && picture.used.is_none());
        assert!(listed_picture(&json!({"data": [{"url": "https://x"}]})).is_err());

        let gemini = json!({
            "candidates": [{"content": {"parts": [
                {"text": "Here it is"},
                {"thought": true, "inlineData": {"mimeType": "image/png", "data": "AAAA"}},
                {"inlineData": {"mimeType": "image/png", "data": data}}
            ]}, "finishReason": "STOP"}],
            "usageMetadata": {"promptTokenCount": 4, "candidatesTokenCount": 10, "thoughtsTokenCount": 3}
        });
        let picture = gemini_picture(&gemini).ok().unwrap();
        assert_eq!(picture.bytes, PNG);
        assert_eq!(picture.used.unwrap().tokens_out, 13);
        for (answer, reason, took) in [
            (
                json!({"promptFeedback": {"blockReason": "SAFETY"}}),
                "SAFETY",
                None,
            ),
            (
                json!({
                    "candidates": [{"finishReason": "IMAGE_SAFETY"}],
                    "usageMetadata": {"promptTokenCount": 4, "thoughtsTokenCount": 9}
                }),
                "IMAGE_SAFETY",
                Some(9),
            ),
        ] {
            let Err(Failed::Refused(why, used)) = gemini_picture(&answer) else {
                panic!("{answer}");
            };
            assert!(why.contains(reason));
            assert_eq!(used.map(|u| u.tokens_out), took);
        }
        // Not said to be refused: it may be paid for, and counts.
        for answer in [
            Value::Null,
            json!({"error": {"message": "odd"}}),
            json!({
                "candidates": [{"content": {"parts": [{"text": "a fox"}]}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": 4, "candidatesTokenCount": 2}
            }),
        ] {
            assert!(
                matches!(gemini_picture(&answer), Err(Failed::Unknown(..))),
                "{answer}"
            );
            assert!(
                matches!(listed_picture(&answer), Err(Failed::Unknown(..))),
                "{answer}"
            );
        }
        for refused in [
            json!({"error": {"code": "moderation_blocked", "message": "no"}}),
            json!({"error": {"metadata": {"error_type": "refusal"}}}),
        ] {
            assert!(is_refusal(&refused));
        }
        assert!(!is_refusal(&json!({"error": {"code": "rate_limit"}})));
        let own = Api::OpenAi { own: true };
        for (status, api, next) in [
            (401, own, true),
            (402, own, true),
            (429, own, true),
            (503, own, true),
            (502, Api::OpenRouter, true),
            (502, own, false),
            (500, Api::Gemini, false),
            (504, Api::OpenRouter, false),
            (524, own, false),
            (408, own, false),
        ] {
            let failed = failure(
                reqwest::StatusCode::from_u16(status).unwrap(),
                "sk-ab***",
                api,
            );
            match failed {
                Failed::Next(why) => {
                    assert!(next, "{status}");
                    assert!(status != 401 || !why.contains("sk-"));
                }
                Failed::Unknown(_, None) => assert!(!next, "{status}"),
                other => panic!("{status}: {other:?}"),
            }
        }
        let wrong = failure(reqwest::StatusCode::BAD_REQUEST, "size", own);
        assert!(matches!(wrong, Failed::Refused(_, None)));
        for (answer, text) in [
            (json!({"error": {"message": "a"}}), "a"),
            (json!({"error": "b"}), "b"),
            (json!({"detail": "c"}), "c"),
        ] {
            assert_eq!(told(&answer).as_deref(), Some(text));
        }
    }

    #[test]
    fn a_picture_is_kept_under_a_free_name_and_not_through_a_link() {
        let ws = tempfile::tempdir().unwrap();
        assert_eq!(
            keep(ws.path(), "fox", "png", PNG).unwrap(),
            "images/fox.png"
        );
        assert_eq!(
            keep(ws.path(), "fox", "png", PNG).unwrap(),
            "images/fox-2.png"
        );
        assert_eq!(
            std::fs::read(ws.path().join("images/fox-2.png")).unwrap(),
            PNG
        );
        let (other, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::os::unix::fs::symlink(outside.path(), other.path().join("images")).unwrap();
        assert!(keep(other.path(), "fox", "png", PNG).is_err());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
