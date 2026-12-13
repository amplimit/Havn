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
use crate::images::Images;
use crate::llm_proxy::Billing;
use crate::transcribe::{ModelCall, Transcription, UserCall};
use crate::video::Video;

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
    /// The sections the gateway does not run as they are there: it needs a
    /// restart first.
    pub waiting: Vec<&'static str>,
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

/// The three sections of `images`, `transcription` and `video`.
fn sections(
    images: &Option<Images>,
    transcription: &Option<Transcription>,
    video: &Option<Video>,
) -> Result<BTreeMap<&'static str, Value>, ApiError> {
    let failed = |e: serde_json::Error| ApiError::Internal(format!("reading the settings: {e}"));
    Ok(BTreeMap::from([
        ("images", serde_json::to_value(images).map_err(failed)?),
        (
            "transcription",
            serde_json::to_value(transcription).map_err(failed)?,
        ),
        ("video", serde_json::to_value(video).map_err(failed)?),
    ]))
}

/// What config.toml holds now, and the version of it.
async fn read(state: &AppState) -> Result<(GatewayConfig, String), ApiError> {
    let path = state.config_path.clone();
    // What is shown and its version are of one reading of the file.
    tokio::task::spawn_blocking(move || crate::config::read_media(&path))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| unloadable(&e, state.trusted_proxies.is_some()))
}

/// That config.toml does not load: why, with the lines of it that this
/// quotes, unless its readers do not all run the gateway (`shared`).
fn unloadable(e: &anyhow::Error, shared: bool) -> ApiError {
    let what = "config.toml has changes the gateway could not load";
    tracing::warn!("{what}: {e:#}");
    ApiError::Conflict(if shared {
        format!("{what}; the operator finds why in its log")
    } else {
        format!("{what}; fix the file: {e:#}")
    })
}

/// The sections the gateway runs otherwise than `config` has them.
fn waiting(state: &AppState, config: &GatewayConfig) -> Result<Vec<&'static str>, ApiError> {
    let there = sections(&config.images, &config.transcription, &config.video)?;
    let running = sections(
        &state.images.load(),
        &state.transcription.load(),
        &state.video.load(),
    )?;
    Ok(MEDIA
        .into_iter()
        .filter(|name| there.get(name) != running.get(name))
        .collect())
}

/// `GET /settings/media`.
pub async fn get(
    State(state): State<AppState>,
    _user: AuthedUser,
) -> Result<Json<MediaView>, ApiError> {
    let (config, version) = read(&state).await?;
    let mut shown = sections(&config.images, &config.transcription, &config.video)?;
    let waiting = waiting(&state, &config)?;
    let editable = state.trusted_proxies.is_none();
    if !editable && let Some(Value::Object(transcription)) = shown.get_mut("transcription") {
        // Where the operator's service is, for the operator alone.
        transcription.remove("base_url");
        transcription.remove("api_key_env");
    }
    let endpoints = &state.llm.endpoints;
    Ok(Json(MediaView {
        version,
        editable,
        sections: shown,
        waiting,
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
    pub set: Value,
}

/// Why the dashboard does not write `set` as section `name`, which the
/// gateway could load: what runs could not use it, or it would send what is
/// not to be sent.
fn vet(name: &str, set: &Value, endpoints: &crate::config::Endpoints) -> Result<(), String> {
    let wrong = |e: serde_json::Error| format!("[{name}] {e}");
    match name {
        "images" => {
            // Of the endpoints the gateway runs with, as for the models.
            let images: Images = serde_json::from_value(set.clone()).map_err(wrong)?;
            images.check(endpoints)
        }
        "transcription" => {
            let Transcription::Endpoint {
                base_url,
                api_key_env,
                ..
            } = serde_json::from_value(set.clone()).map_err(wrong)?
            else {
                return Ok(());
            };
            if crate::config::normalized_base_url(&base_url).is_none() {
                return Err(format!(
                    "{base_url:?} is not an http(s) address without credentials, query or fragment"
                ));
            }
            // Its value is sent to that address: not the gateway's own, and
            // not a key put here by mistake, which is then in config.toml.
            let name = api_key_env.as_str();
            let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !name.is_empty() && !is_name {
                return Err(
                    "the variable with the key is a name such as OPENAI_API_KEY, not the key \
                     itself"
                        .into(),
                );
            }
            if name.to_ascii_uppercase().starts_with("HAVN_") {
                return Err(
                    "a HAVN_ variable is the gateway's own, and is not sent to a service".into(),
                );
            }
            Ok(())
        }
        _ => serde_json::from_value::<Video>(set.clone())
            .map(|_| ())
            .map_err(wrong),
    }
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
    let set = match req.set {
        Value::Null => None,
        Value::Object(set) => {
            let set: serde_json::Map<String, Value> = set
                .into_iter()
                // What is not given is left to its default.
                .filter(|(_, v)| !v.is_null())
                .map(|(key, v)| match v {
                    Value::String(text) => (key, Value::from(text.trim())),
                    v => (key, v),
                })
                .collect();
            let whole = Value::Object(set);
            vet(name, &whole, &state.llm.endpoints).map_err(ApiError::BadRequest)?;
            Some(toml::Table::try_from(whole).map_err(|e| ApiError::BadRequest(e.to_string()))?)
        }
        _ => return Err(ApiError::BadRequest("set is an object or null".into())),
    };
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRequest {
    /// Of what is to be tried, as it was shown. A body also keeps another
    /// site's page from having it tried: it cannot send JSON here.
    pub version: String,
}

/// `POST /settings/media/:what/check`: try it as it is set, once, on the
/// caller's credentials: a small picture, a second of sound, two seconds of
/// video.
pub async fn check(
    State(state): State<AppState>,
    user: AuthedUser,
    Path(what): Path<String>,
    Json(req): Json<CheckRequest>,
) -> Result<Json<MediaCheck>, ApiError> {
    if state.trusted_proxies.is_some() {
        return Err(refused());
    }
    let name = section(&what)?;
    let (config, version) = read(&state).await?;
    if version != req.version {
        return Err(ApiError::Conflict(
            "these settings changed since they were read; load them again and retry".into(),
        ));
    }
    if waiting(&state, &config)?.contains(&name) {
        return Err(ApiError::Conflict(
            "the gateway does not run this as it is saved; restart it first".into(),
        ));
    }
    let mine = UserCall::take("media_check", user.id)
        .ok_or_else(|| ApiError::Conflict("one is being tried; wait for it".into()))?;
    // On its own: what was sent is counted though the page is gone, and
    // until then no other is tried.
    let tried = tokio::spawn(async move {
        let _mine = mine;
        try_one(&state, user.id, name).await
    })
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

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_shared_gateways_config_is_not_quoted() {
        let e = GatewayConfig::from_toml("hidden = words here").unwrap_err();
        assert!(unloadable(&e, false).to_string().contains("hidden"));
        assert!(!unloadable(&e, true).to_string().contains("hidden"));
    }

    #[test]
    fn what_would_send_the_gateways_own_is_not_written() {
        let endpoints = crate::config::Endpoints::default();
        let service = |base_url: &str, api_key_env: &str| {
            json!({
                "kind": "endpoint", "base_url": base_url, "model": "m", "api_key_env": api_key_env,
            })
        };
        let vet = |name: &str, set: Value| vet(name, &set, &endpoints);
        for (url, env) in [
            ("https://api.openai.com/v1", "OPENAI_API_KEY"),
            ("http://127.0.0.1:9000/v1/", "_key2"),
            ("http://whisper.lan", ""),
        ] {
            assert_eq!(
                vet("transcription", service(url, env)),
                Ok(()),
                "{url} {env}"
            );
        }
        for (url, env) in [
            ("https://example.org/v1", "HAVN_AGE_KEY"),
            ("https://example.org/v1", "havn_age_key"),
            ("https://example.org/v1", "sk-abc"),
            ("https://example.org/v1", "A B"),
            ("https://u:p@example.org/v1", "K"),
            ("https://example.org/v1?x=1", "K"),
            ("foo", "K"),
            ("file:///etc/passwd", "K"),
        ] {
            assert!(
                vet("transcription", service(url, env)).is_err(),
                "{url} {env}"
            );
        }
        let model = json!({"kind": "model", "model": "openrouter:a/b"});
        assert_eq!(vet("transcription", model.clone()), Ok(()));
        assert_eq!(vet("video", model), Ok(()));
        assert!(vet("video", json!({"model": "x"})).is_err());
        assert_eq!(vet("images", json!({"model": "openai:x"})), Ok(()));
        // An endpoint the gateway does not run with yet.
        assert!(vet("images", json!({"model": "later:x"})).is_err());
    }
}
