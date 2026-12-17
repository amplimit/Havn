//! `GET /usage` (issue #235): what a user's model calls used, by day, agent,
//! model and user, in tokens, and in US dollars for the models whose price
//! `[[llm.models]]` gives. The gateway's owner sees everyone's. What agents
//! spend preparing answers for someone else is counted on the one who asked
//! first, and listed apart (issue #477).

use std::collections::BTreeMap;
use std::str::FromStr as _;

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use lanting_core::UserId;
use serde::{Deserialize, Serialize};

use crate::AppState;
use crate::api::ApiError;
use crate::auth::AuthedUser;

/// Days shown by default, and at most.
const DAYS: u32 = 30;
const MAX_DAYS: u32 = 366;

#[derive(Debug, Deserialize)]
pub struct UsageQuery {
    pub days: Option<u32>,
    /// Whose: the caller when absent; `all`, or another user's id, for the
    /// gateway's owner only.
    pub user: Option<String>,
}

/// One line of a table: a day, an agent, a model or a user.
#[derive(Debug, Serialize, PartialEq)]
pub struct Bucket {
    /// What it is: the day, an agent's or a user's id, or the model.
    pub key: String,
    /// What to call it.
    pub label: String,
    pub calls: i64,
    pub tokens: i64,
    /// US dollars at the prices set now, of its priced calls.
    pub cost: f64,
    /// Whether some of its calls are of a model without a price.
    pub unpriced: bool,
}

#[derive(Debug, Serialize)]
pub struct UsageView {
    /// The start of the first day shown, UTC.
    pub since: DateTime<Utc>,
    pub days: u32,
    pub currency: &'static str,
    /// Whose this is: a user's id, or `all`.
    pub user: String,
    /// Whether the caller may see others' (the gateway's owner).
    pub everyone: bool,
    /// The users the caller may pick, for the gateway's owner.
    pub users: Vec<UserChoice>,
    pub calls: i64,
    pub tokens: i64,
    /// The cost of the calls of priced models.
    pub cost: f64,
    /// Tokens of models without a price, not in `cost`.
    pub unpriced_tokens: i64,
    /// Calls not settled (still running, or whose provider reported no
    /// usage): counted at what was reserved for them, their most.
    pub unsettled_calls: i64,
    /// Searches through a search backend, counted apart.
    pub searches: i64,
    /// Pictures made, counted apart: they are priced each, which the prices
    /// of tokens do not say.
    pub images: i64,
    pub by_day: Vec<Bucket>,
    pub by_agent: Vec<Bucket>,
    pub by_model: Vec<Bucket>,
    /// When everyone's is shown.
    pub by_user: Vec<Bucket>,
    /// What agents spent on requests between people: those this user asked
    /// first and pays for, and those their agents prepared for others,
    /// which are not theirs to pay (issue #477).
    pub on_behalf: Vec<OnBehalf>,
}

/// What one agent spent on one chain of requests, and who pays for it.
#[derive(Debug, Serialize, PartialEq)]
pub struct OnBehalf {
    /// The first request of the chain.
    pub request: String,
    /// What was asked, to the one who asked it only, while it is kept.
    pub question: Option<String>,
    pub payer: String,
    pub payer_name: String,
    /// Whose agent did the work: not shown to the one who pays, who need
    /// not learn whom a request went on to.
    pub worker: Option<String>,
    pub worker_name: Option<String>,
    pub agent: Option<String>,
    pub calls: i64,
    pub tokens: i64,
    pub cost: f64,
    pub unpriced: bool,
}

#[derive(Debug, Serialize)]
pub struct UserChoice {
    pub user_id: String,
    pub display_name: String,
}

/// Sums by key.
#[derive(Default)]
struct Table(BTreeMap<String, Bucket>);

impl Table {
    fn add(&mut self, key: &str, label: &str, calls: i64, tokens: i64, cost: Option<f64>) {
        let bucket = self.0.entry(key.to_string()).or_insert_with(|| Bucket {
            key: key.to_string(),
            label: label.to_string(),
            calls: 0,
            tokens: 0,
            cost: 0.0,
            unpriced: false,
        });
        bucket.calls += calls;
        bucket.tokens += tokens;
        match cost {
            Some(c) => bucket.cost += c,
            None => bucket.unpriced = true,
        }
    }

    /// The most costly first, then the most used.
    fn by_cost(self) -> Vec<Bucket> {
        let mut out: Vec<Bucket> = self.0.into_values().collect();
        out.sort_by(|a, b| b.cost.total_cmp(&a.cost).then(b.tokens.cmp(&a.tokens)));
        out
    }

    /// The latest first.
    fn by_key_down(self) -> Vec<Bucket> {
        self.0.into_values().rev().collect()
    }
}

/// `GET /usage?days=30&user=<id|all>`.
pub async fn usage(
    State(state): State<AppState>,
    user: AuthedUser,
    Query(q): Query<UsageQuery>,
) -> Result<Json<UsageView>, ApiError> {
    // With trust_header there is no one owner of the gateway: each sees
    // their own, as the gateway's settings are config.toml's there.
    let owner = user.operator;
    let refused = || ApiError::Forbidden("only the gateway's owner sees others' usage".into());
    let whose: Option<UserId> = match q.user.as_deref() {
        None => Some(user.id),
        Some("all") if owner => None,
        Some("all") => return Err(refused()),
        Some(id) => {
            let id =
                UserId::from_str(id).map_err(|_| ApiError::BadRequest("not a user id".into()))?;
            if id != user.id && !owner {
                return Err(refused());
            }
            Some(id)
        }
    };
    let days = q.days.unwrap_or(DAYS).clamp(1, MAX_DAYS);
    // Whole UTC days, today the last.
    let first = Utc::now().date_naive() - ChronoDuration::days(i64::from(days) - 1);
    let since = first
        .and_hms_opt(0, 0, 0)
        .map_or_else(Utc::now, |t| t.and_utc());
    let since_rfc = since.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let found =
        lanting_db::repo::credential_usage::usage_by_day(&state.db, whose, &since_rfc).await?;
    let catalog = state.models.load();

    let mut by_day = Table::default();
    let mut by_agent = Table::default();
    let mut by_model = Table::default();
    let mut by_user = Table::default();
    let (mut calls, mut tokens, mut cost) = (0, 0, 0.0);
    let (mut unpriced_tokens, mut unsettled_calls, mut searches, mut images) = (0, 0, 0, 0);
    for d in found {
        // Calls of a web search backend (Brave, Tavily, Exa), recorded as
        // `search:<backend>`, are counted as searches; the rest are model
        // calls, of an endpoint (issue #232) too, or one removed since.
        if d.provider.starts_with("search:") {
            searches += d.calls;
            continue;
        }
        if d.provider.starts_with(crate::images::USAGE_PREFIX) {
            images += d.calls;
            continue;
        }
        let model = format!("{}:{}", d.provider, d.model);
        let price = catalog
            .models
            .iter()
            .find(|m| m.id == model)
            .and_then(|m| m.price);
        let row_cost =
            price.map(|p| p.cost(d.tokens_in, d.cache_read, d.cache_write, d.tokens_out));
        let row_tokens = d.tokens_in + d.tokens_out;
        calls += d.calls;
        tokens += row_tokens;
        unsettled_calls += d.unsettled;
        match row_cost {
            Some(c) => cost += c,
            None => unpriced_tokens += row_tokens,
        }
        by_day.add(&d.day, &d.day, d.calls, row_tokens, row_cost);
        let (mut agent_key, mut agent_label) = match (&d.agent_id, &d.agent_name) {
            (Some(id), Some(name)) => (id.clone(), name.clone()),
            (Some(id), None) => (id.clone(), "(a deleted agent)".to_string()),
            // Per user: everyone's calls with no agent are not one line.
            (None, _) => (format!("none:{}", d.user_id), "(no agent)".to_string()),
        };
        if d.for_others && whose.is_some() {
            // Whom a request went on to is not for the one who asked to
            // learn here: others' agents are one line (issue #477).
            agent_key = "for:others".into();
            agent_label = "(others' agents, for requests asked)".into();
        } else if d.for_others {
            agent_key = format!("for:{}:{agent_key}", d.user_id);
            agent_label = format!("{agent_label} ({}, for {})", d.owner_name, d.display_name);
        } else if whose.is_none() {
            agent_label = format!("{agent_label} ({})", d.owner_name);
        }
        by_agent.add(&agent_key, &agent_label, d.calls, row_tokens, row_cost);
        by_model.add(&model, &model, d.calls, row_tokens, row_cost);
        if whose.is_none() {
            by_user.add(&d.user_id, &d.display_name, d.calls, row_tokens, row_cost);
        }
    }
    let on_behalf = on_behalf(
        lanting_db::repo::credential_usage::chain_usage(&state.db, whose, &since_rfc).await?,
        &catalog,
        user.id,
        whose,
    );
    let users = if owner {
        lanting_db::repo::users::list(&state.db)
            .await?
            .into_iter()
            .map(|u| UserChoice {
                user_id: u.id.to_string(),
                display_name: u.display_name,
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(Json(UsageView {
        since,
        days,
        currency: "USD",
        user: whose.map_or_else(|| "all".to_string(), |u| u.to_string()),
        everyone: owner,
        users,
        calls,
        tokens,
        cost,
        unpriced_tokens,
        unsettled_calls,
        searches,
        images,
        by_day: by_day.by_key_down(),
        by_agent: by_agent.by_cost(),
        by_model: by_model.by_cost(),
        by_user: by_user.by_cost(),
        on_behalf,
    }))
}

/// The rows of `found` summed by chain, agent and who pays, the latest
/// first; the question shown to `viewer` only when they asked it. Of the
/// chains `whose` pays for, by chain only.
fn on_behalf(
    found: Vec<lanting_db::repo::credential_usage::ChainUsage>,
    catalog: &crate::model_catalog::ModelCatalog,
    viewer: UserId,
    whose: Option<UserId>,
) -> Vec<OnBehalf> {
    let viewer = viewer.to_string();
    let whose = whose.map(|w| w.to_string());
    let mut out: Vec<OnBehalf> = Vec::new();
    for c in found {
        if c.provider.starts_with("search:") || c.provider.starts_with(crate::images::USAGE_PREFIX)
        {
            continue;
        }
        let model = format!("{}:{}", c.provider, c.model);
        let cost = catalog
            .models
            .iter()
            .find(|m| m.id == model)
            .and_then(|m| m.price)
            .map(|p| p.cost(c.tokens_in, c.cache_read, c.cache_write, c.tokens_out));
        let tokens = c.tokens_in + c.tokens_out;
        let (worker, worker_name, agent) = if whose.as_deref() == Some(c.payer_id.as_str()) {
            (None, None, None)
        } else {
            (
                Some(c.worker_id.clone()),
                Some(c.worker_name.clone()),
                c.agent_name.clone(),
            )
        };
        let at = out.iter().position(|o| {
            o.request == c.request
                && o.payer == c.payer_id
                && o.worker == worker
                && o.agent == agent
        });
        let row = match at {
            Some(at) => &mut out[at],
            None => {
                let question = (c.payer_id == viewer)
                    .then(|| c.question.as_deref().map(|q| q.chars().take(200).collect()))
                    .flatten();
                out.push(OnBehalf {
                    request: c.request.clone(),
                    question,
                    payer: c.payer_id.clone(),
                    payer_name: c.payer_name.clone().unwrap_or_else(|| "?".into()),
                    worker,
                    worker_name,
                    agent,
                    calls: 0,
                    tokens: 0,
                    cost: 0.0,
                    unpriced: false,
                });
                let last = out.len() - 1;
                &mut out[last]
            }
        };
        row.calls += c.calls;
        row.tokens += tokens;
        match cost {
            Some(cost) => row.cost += cost,
            None => row.unpriced = true,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    async fn spend(
        state: &AppState,
        user: UserId,
        provider: &str,
        model: &str,
        used: (i64, i64),
        settled: bool,
    ) {
        use lanting_db::repo::credential_usage::{Caps, Reservation, Used, reserve, settle};
        let scope_id = user.to_string();
        let name = format!("k{}", uuid::Uuid::now_v7());
        let cred = lanting_db::repo::credentials::create(
            &state.db,
            lanting_db::repo::credentials::NewCredential {
                scope: lanting_db::repo::credentials::CredentialScope::User,
                scope_id: &scope_id,
                provider,
                name: Some(&name),
                api_key_ciphertext: b"x",
                priority: 0,
                limits: serde_json::json!({}),
            },
        )
        .await
        .expect("credential");
        let reserved = reserve(
            &state.db,
            Reservation {
                paid_by: None,
                credential_id: Some(cred.id),
                user_id: user,
                agent_id: None,
                provider,
                model,
                tokens_in: used.0,
                max_tokens_out: used.1,
                min_tokens_out: 0,
                caps: Caps::default(),
                day_start: "1970-01-01T00:00:00.000Z",
                minute_start: "1970-01-01T00:00:00.000Z",
            },
        )
        .await
        .expect("reserve")
        .expect("room");
        if settled {
            settle(
                &state.db,
                &reserved.id,
                "answered-as",
                Used {
                    tokens_in: used.0,
                    tokens_out: used.1,
                    ..Used::default()
                },
            )
            .await
            .expect("settle");
        }
    }

    fn authed(id: UserId) -> AuthedUser {
        AuthedUser {
            id,
            display_name: "u".into(),
            operator: true,
        }
    }

    /// As the gateway tells `who` on this state.
    async fn caller(state: &AppState, who: UserId) -> AuthedUser {
        let shared = state.trusted_proxies.is_some();
        AuthedUser {
            operator: !crate::policy_resolver::clamps(&state.db, who, shared).await,
            ..authed(who)
        }
    }

    async fn ask(state: &AppState, who: UserId, user: Option<&str>) -> Result<UsageView, ApiError> {
        usage(
            State(state.clone()),
            caller(state, who).await,
            Query(UsageQuery {
                days: None,
                user: user.map(str::to_string),
            }),
        )
        .await
        .map(|Json(v)| v)
    }

    #[tokio::test]
    async fn usage_is_priced_by_the_model_asked_for_and_others_are_the_owner_s_to_see() {
        let (state, owner) = crate::auth::tests::state_with(false).await;
        let other = lanting_db::repo::users::create(
            &state.db,
            lanting_db::repo::users::NewUser { display_name: "o" },
        )
        .await
        .expect("user")
        .id;
        let mut catalog = (**state.models.load()).clone();
        catalog.models = vec![
            serde_json::from_value(serde_json::json!({
                "id": "anthropic:priced",
                "price": {"input": 2.0, "output": 10.0}
            }))
            .expect("entry"),
            serde_json::from_value(serde_json::json!({"id": "anthropic:free"})).expect("entry"),
        ];
        state.models.store(std::sync::Arc::new(catalog));
        spend(
            &state,
            owner,
            "anthropic",
            "priced",
            (1_000_000, 100_000),
            true,
        )
        .await;
        spend(&state, owner, "anthropic", "free", (500, 50), true).await;
        spend(&state, owner, "anthropic", "free", (100, 900), false).await;
        spend(&state, owner, "search:brave", "web_search", (1, 0), true).await;
        // An endpoint's calls are model calls (issue #232).
        spend(&state, owner, "ollama", "qwen3", (10, 10), true).await;
        spend(&state, other, "anthropic", "priced", (10, 10), true).await;

        let mine = ask(&state, owner, None).await.expect("mine");
        assert!((mine.cost - 3.0).abs() < 1e-9, "{}", mine.cost);
        assert_eq!(mine.unpriced_tokens, 1570);
        assert_eq!((mine.calls, mine.unsettled_calls, mine.searches), (4, 1, 1));
        assert!(mine.by_model.iter().any(|b| b.key == "ollama:qwen3"));
        assert!(
            mine.by_model
                .iter()
                .any(|b| b.key == "anthropic:priced" && !b.unpriced)
        );
        assert!(
            mine.by_model
                .iter()
                .any(|b| b.key == "anthropic:free" && b.unpriced)
        );
        assert!(
            !mine.by_model.iter().any(|b| b.key.starts_with("search:")),
            "a search is not a model"
        );
        assert_eq!(mine.by_day.len(), 1);
        assert!(mine.by_user.is_empty() && mine.everyone && mine.users.len() >= 2);

        let all = ask(&state, owner, Some("all")).await.expect("all");
        assert_eq!(all.calls, 5);
        assert_eq!(all.by_user.len(), 2);
        assert_eq!(
            all.by_agent.len(),
            2,
            "each user's calls with no agent are their own line"
        );
        let theirs_by_owner = ask(&state, owner, Some(&other.to_string()))
            .await
            .expect("theirs");
        assert_eq!(theirs_by_owner.calls, 1);

        // Someone else sees theirs only.
        let theirs = ask(&state, other, None).await.expect("theirs");
        assert_eq!(theirs.calls, 1);
        assert!(!theirs.everyone && theirs.users.is_empty());
        assert!(matches!(
            ask(&state, other, Some("all")).await,
            Err(ApiError::Forbidden(_))
        ));
        assert!(matches!(
            ask(&state, other, Some(&owner.to_string())).await,
            Err(ApiError::Forbidden(_))
        ));
    }

    #[tokio::test]
    async fn with_trust_header_no_one_sees_others_usage() {
        let (state, owner) = crate::auth::tests::state_with(true).await;
        let mine = ask(&state, owner, None).await.expect("mine");
        assert!(!mine.everyone);
        assert!(matches!(
            ask(&state, owner, Some("all")).await,
            Err(ApiError::Forbidden(_))
        ));
    }
}
