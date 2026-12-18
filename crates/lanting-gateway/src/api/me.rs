//! `GET /me` — info about the caller.
//!
//! Who that is comes from the dashboard's login or the upstream reverse proxy.
//! Single-user-mode loopback returns the bootstrap user.

use axum::Json;
use axum::extract::State;
use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::AppState;
use crate::api::ApiError;
use crate::auth::AuthedUser;

#[derive(Debug, Serialize)]
pub struct MeView {
    pub id: String,
    pub display_name: String,
    /// Token to attach to WebSocket connections as `?token=<...>`.
    /// Equals the user id — the WebChat WS handler validates origin +
    /// token-equals-user-id, so leaking it doesn't grant cross-tenant
    /// access (the upstream proxy still has to allow the connection).
    pub ws_token: String,
    /// The language the caller reads the dashboard in (`en`, `zh`); `None`
    /// until they choose, when the browser's decides.
    pub language: Option<String>,
    /// The theme the caller sees the dashboard in (`light`, `dark`); `None`
    /// until they choose, when the system's decides.
    pub theme: Option<String>,
    /// May change what is the whole gateway's.
    pub operator: bool,
    /// Signed in with the dashboard's own login, and can sign out.
    pub signed_in: bool,
    /// The dashboard asks for no login though it is opened under a name that
    /// is not this host's own: whoever opens it can do everything.
    pub open_to_all: bool,
    /// Reserved for symmetry with future SystemTimeProtocol-style
    /// fields. Currently always now() because the AuthedUser resolver
    /// doesn't lift created_at out of the row — `created_at` viewing
    /// can come back when the dashboard needs it.
    #[serde(skip)]
    _phantom: Option<DateTime<Utc>>,
}

pub async fn get(
    State(state): State<AppState>,
    user: AuthedUser,
    caller: Option<axum::Extension<crate::login::Caller>>,
    headers: axum::http::HeaderMap,
) -> Result<Json<MeView>, ApiError> {
    let signed_in = caller.is_some();
    let open_to_all =
        !signed_in && state.trusted_proxies.is_none() && !crate::dashboard::named_locally(&headers);
    let language = lanting_db::repo::users::language(&state.db, user.id).await?;
    let theme = lanting_db::repo::users::theme(&state.db, user.id).await?;
    let id = user.id.to_string();
    Ok(Json(MeView {
        ws_token: id.clone(),
        id,
        display_name: user.display_name,
        language,
        theme,
        operator: user.operator,
        signed_in,
        open_to_all,
        _phantom: None,
    }))
}

#[derive(Debug, Serialize)]
pub struct LanguageView {
    pub language: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LanguagePut {
    /// `en` or `zh`, or `null` for the browser's.
    pub language: Option<String>,
}

/// Set the language the caller reads the dashboard in (issue #423). It is
/// theirs alone: an agent's `config.language` is apart.
pub async fn language_put(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(req): Json<LanguagePut>,
) -> Result<Json<LanguageView>, ApiError> {
    if let Some(language) = req.language.as_deref()
        && !lanting_db::repo::users::LANGUAGES.contains(&language)
    {
        return Err(ApiError::BadRequest(format!(
            "{language:?} is not a language of the dashboard: en or zh"
        )));
    }
    lanting_db::repo::users::set_language(&state.db, user.id, req.language.as_deref()).await?;
    Ok(Json(LanguageView {
        language: req.language,
    }))
}

#[derive(Debug, Serialize)]
pub struct ThemeView {
    pub theme: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemePut {
    /// `light` or `dark`, or `null` for the system's.
    pub theme: Option<String>,
}

/// Set the theme the caller sees the dashboard in (issue #497).
pub async fn theme_put(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(req): Json<ThemePut>,
) -> Result<Json<ThemeView>, ApiError> {
    if let Some(theme) = req.theme.as_deref()
        && !lanting_db::repo::users::THEMES.contains(&theme)
    {
        return Err(ApiError::BadRequest(format!(
            "{theme:?} is not a theme of the dashboard: light or dark"
        )));
    }
    lanting_db::repo::users::set_theme(&state.db, user.id, req.theme.as_deref()).await?;
    Ok(Json(ThemeView { theme: req.theme }))
}

#[derive(Debug, Serialize)]
pub struct TimezoneView {
    /// The zone the caller's agents tell the time in.
    pub timezone: String,
    /// The caller set it; otherwise it is the gateway host's.
    pub chosen: bool,
    pub host: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimezonePut {
    /// IANA name, or `null` for the gateway host's.
    pub timezone: Option<String>,
}

async fn timezone_view(state: &AppState, user: &AuthedUser) -> Result<TimezoneView, ApiError> {
    let chosen = lanting_db::repo::users::timezone(&state.db, user.id).await?;
    Ok(TimezoneView {
        timezone: crate::timezone::for_user(&state.db, user.id).await,
        chosen: chosen.is_some(),
        host: crate::timezone::host(),
    })
}

pub async fn timezone_get(
    State(state): State<AppState>,
    user: AuthedUser,
) -> Result<Json<TimezoneView>, ApiError> {
    Ok(Json(timezone_view(&state, &user).await?))
}

/// Set the caller's time zone; their running agents get it at once.
pub async fn timezone_put(
    State(state): State<AppState>,
    user: AuthedUser,
    Json(req): Json<TimezonePut>,
) -> Result<Json<TimezoneView>, ApiError> {
    crate::timezone::set(&state.db, &state.registry, user.id, req.timezone.as_deref())
        .await
        .map_err(ApiError::BadRequest)?;
    crate::audit::record_user_action(
        &state.db,
        user.id,
        "user.timezone.updated",
        serde_json::json!({ "timezone": req.timezone }),
    )
    .await;
    Ok(Json(timezone_view(&state, &user).await?))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn the_dashboard_s_language_is_the_caller_s_own() {
        let (state, id) = crate::auth::tests::state_with(false).await;
        let me = || AuthedUser {
            id,
            display_name: "lanting".into(),
            operator: true,
        };
        let Json(view) = get(State(state.clone()), me(), None, Default::default())
            .await
            .expect("me");
        assert_eq!(view.language, None, "the browser's until chosen");
        let put = |language: Option<&str>| {
            Json(LanguagePut {
                language: language.map(str::to_string),
            })
        };
        let wrong = language_put(State(state.clone()), me(), put(Some("fr"))).await;
        assert!(matches!(wrong, Err(ApiError::BadRequest(_))));
        let Json(set) = language_put(State(state.clone()), me(), put(Some("zh")))
            .await
            .expect("set");
        assert_eq!(set.language.as_deref(), Some("zh"));
        let Json(view) = get(State(state.clone()), me(), None, Default::default())
            .await
            .expect("me");
        assert_eq!(view.language.as_deref(), Some("zh"));
        let Json(cleared) = language_put(State(state.clone()), me(), put(None))
            .await
            .expect("clear");
        assert_eq!(cleared.language, None);
        let Json(view) = get(State(state), me(), None, Default::default())
            .await
            .expect("me");
        assert_eq!(view.language, None);
    }

    #[tokio::test]
    async fn the_dashboard_s_theme_is_the_caller_s_own() {
        let (state, id) = crate::auth::tests::state_with(false).await;
        let me = || AuthedUser {
            id,
            display_name: "lanting".into(),
            operator: true,
        };
        let Json(view) = get(State(state.clone()), me(), None, Default::default())
            .await
            .expect("me");
        assert_eq!(view.theme, None, "the system's until chosen");
        let put = |theme: Option<&str>| {
            Json(ThemePut {
                theme: theme.map(str::to_string),
            })
        };
        let wrong = theme_put(State(state.clone()), me(), put(Some("blue"))).await;
        assert!(matches!(wrong, Err(ApiError::BadRequest(_))));
        let Json(set) = theme_put(State(state.clone()), me(), put(Some("dark")))
            .await
            .expect("set");
        assert_eq!(set.theme.as_deref(), Some("dark"));
        let Json(view) = get(State(state.clone()), me(), None, Default::default())
            .await
            .expect("me");
        assert_eq!(view.theme.as_deref(), Some("dark"));
        assert_eq!(view.language, None, "apart from the language");
        let Json(cleared) = theme_put(State(state.clone()), me(), put(None))
            .await
            .expect("clear");
        assert_eq!(cleared.theme, None);
        let Json(view) = get(State(state), me(), None, Default::default())
            .await
            .expect("me");
        assert_eq!(view.theme, None);
    }
}
