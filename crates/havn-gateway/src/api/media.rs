//! `/settings/media` (issue #443): the models and services that make
//! pictures, transcribe audio and watch videos for agents, `[images]`,
//! `[transcription]` and `[video]` of config.toml, shown, changed and tried
//! from the dashboard.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use havn_core::UserId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::AppState;
use crate::api::ApiError;
use crate::audit;
use crate::auth::AuthedUser;
use crate::config::{GatewayConfig, MEDIA};
use crate::llm_proxy::Billing;
use crate::transcribe::{ModelCall, UserCall};

/// Each section as config.toml has it, `null` for one that is not there.
#[derive(Debug, Serialize)]
pub struct MediaView {
    /// Of the three, to change them by.
    pub version: String,
    /// The dashboard may change them: not with `trust_header`, where
    /// config.toml is the operator's.
    pub editable: bool,
    #[serde(flatten)]
    pub sections: BTreeMap<&'static str, Value>,
    /// The models listed, for what asks one of them.
    pub models: Vec<String>,
    /// The providers whose models make pictures.
    pub image_providers: Vec<String>,
}

fn refused() -> ApiError {
    ApiError::Forbidden(
        "with trust_header enabled, pictures, transcription and video are set in config.toml"
            .into(),
    )
}

/// `GET /settings/media`.
pub async fn get(
    State(state): State<AppState>,
    _user: AuthedUser,
) -> Result<Json<MediaView>, ApiError> {
    let value = |v: Result<Value, serde_json::Error>| {
        v.map_err(|e| ApiError::Internal(format!("reading the settings: {e}")))
    };
    let path = state.config_path.clone();
    let version = tokio::task::spawn_blocking(move || crate::config::media_version(&path))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::Internal(format!("{e:#}")))?;
    let endpoints = &state.llm.endpoints;
    Ok(Json(MediaView {
        version,
        editable: state.trusted_proxies.is_none(),
        sections: BTreeMap::from([
            (
                "images",
                value(serde_json::to_value(&**state.images.load()))?,
            ),
            (
                "transcription",
                value(serde_json::to_value(&**state.transcription.load()))?,
            ),
            ("video", value(serde_json::to_value(&**state.video.load()))?),
        ]),
        models: state
            .models
            .load()
            .models
            .iter()
            .map(|m| m.id.clone())
            .collect(),
        image_providers: ["openrouter", "gemini", "openai"]
            .into_iter()
            .map(str::to_string)
            .chain(
                endpoints
                    .0
                    .iter()
                    .filter(|(_, e)| e.api == crate::config::EndpointApi::Openai)
                    .map(|(name, _)| name.clone()),
            )
            .collect(),
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaPut {
    pub version: String,
    /// The section, whole; `null` takes it out, which turns it off.
    pub set: Option<serde_json::Map<String, Value>>,
}

/// The name of the section `what`, one of three.
fn section(what: &str) -> Result<&'static str, ApiError> {
    MEDIA
        .into_iter()
        .find(|name| *name == what)
        .ok_or(ApiError::NotFound)
}

/// `PUT /settings/media/:what`: write one section to config.toml, the rest of
/// the file as it is.
pub async fn put(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(what): Path<String>,
    Json(req): Json<MediaPut>,
) -> Result<Json<MediaView>, ApiError> {
    if state.trusted_proxies.is_some() {
        return Err(refused());
    }
    let name = section(&what)?;
    let set = req
        .set
        .map(|set| {
            set.into_iter()
                // What is not given is left to its default.
                .filter(|(_, v)| !v.is_null())
                .map(|(key, v)| toml::Value::try_from(v).map(|v| (key, v)))
                .collect::<Result<toml::Table, _>>()
        })
        .transpose()
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    let details = json!({ "section": name, "set": set });
    {
        let _writing = state.models_write.lock().await;
        let path = state.config_path.clone();
        let version = req.version;
        let written: Option<GatewayConfig> = tokio::task::spawn_blocking(move || {
            crate::config::write_media(&path, name, set, &version)
        })
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| {
            if e.is::<crate::model_catalog::Unloadable>() {
                ApiError::BadRequest(e.to_string())
            } else {
                ApiError::Internal(format!("{e:#}"))
            }
        })?;
        let Some(config) = written else {
            return Err(ApiError::Conflict(
                "these settings changed since they were read; load them again and retry".into(),
            ));
        };
        // The watcher does the same a moment later.
        match name {
            "images" => state.images.store(std::sync::Arc::new(config.images)),
            "video" => state.video.store(std::sync::Arc::new(config.video)),
            _ => state
                .transcription
                .store(std::sync::Arc::new(config.transcription)),
        }
    }
    audit::record_user_action(&state.db, user.id, "settings.media.changed", details).await;
    get(State(state), user).await
}

/// What trying one of them gave.
#[derive(Debug, Serialize)]
pub struct MediaCheck {
    pub ok: bool,
    /// What it said, or why not.
    pub said: String,
    /// The picture made, as a data URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

/// `POST /settings/media/:what/check`: try it as it is set, once, on the
/// caller's credentials: a small picture, a second of sound, two seconds of
/// video.
pub async fn check(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(what): Path<String>,
) -> Result<Json<MediaCheck>, ApiError> {
    if state.trusted_proxies.is_some() {
        return Err(refused());
    }
    let name = section(&what)?;
    let _mine = UserCall::take("media_check", user.id)
        .ok_or_else(|| ApiError::Conflict("one is being tried; wait for it".into()))?;
    // On its own: what was sent is counted though the page is gone.
    let tried = tokio::spawn(async move { try_one(&state, user.id, name).await })
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(match tried {
        Ok(check) => check,
        Err(why) => MediaCheck {
            ok: false,
            said: why,
            picture: None,
        },
    }))
}

async fn try_one(state: &AppState, user: UserId, name: &str) -> Result<MediaCheck, String> {
    let models = state.models.load_full();
    let any = ["*".to_string()];
    let call = ModelCall {
        db: &state.db,
        keyring: state.keyring.as_ref(),
        llm: &state.llm,
        models: &models,
        billing: Billing::user(user),
        allowed: &any,
    };
    let off = || format!("[{name}] is not set");
    let said = |said: String| MediaCheck {
        ok: true,
        said,
        picture: None,
    };
    match name {
        "images" => {
            let how = (**state.images.load()).clone().ok_or_else(off)?;
            let (bytes, media_type) = crate::images::try_one(&state.http, &call, &how).await?;
            Ok(MediaCheck {
                ok: true,
                said: format!("{media_type}, {} KB", bytes.len().div_ceil(1024)),
                picture: Some(format!(
                    "data:{media_type};base64,{}",
                    crate::llm_proxy::base64(&bytes)
                )),
            })
        }
        "video" => {
            let how = (**state.video.load()).clone().ok_or_else(off)?;
            crate::video::try_one(&state.http, &call, &how)
                .await
                .map(said)
        }
        _ => {
            let how = (**state.transcription.load()).clone().ok_or_else(off)?;
            crate::transcribe::try_one(&state.http, call, &how)
                .await
                .map(said)
        }
    }
}
