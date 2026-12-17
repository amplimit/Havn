//! Tools the gateway runs for the agent (`web_search`). The gateway lists
//! them in `Welcome`; each call goes out as a `GatewayToolCall` frame and
//! the reader loop hands the matching `GatewayToolResult` back here.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use lanting_proto::{
    AgentToGateway, GatewayToolCall, GatewayToolOutcome, GatewayToolResult, GatewayToolSpec,
};
use serde_json::Value;
use tokio::sync::{Mutex, mpsc, oneshot};
use uuid::Uuid;

use crate::tools::{Tool, ToolCtx, ToolResult};

/// Longest the runtime waits for the gateway, unless the tool says longer.
/// The gateway gives each backend less than this, so its own error normally
/// arrives first.
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
/// Longest a tool may say.
const MOST_TIMEOUT: Duration = Duration::from_secs(600);

/// Largest tool input sent to the gateway, well under the frame limit.
const MAX_INPUT_BYTES: usize = 64 * 1024;

pub type PendingGatewayCalls = Arc<Mutex<HashMap<String, oneshot::Sender<GatewayToolResult>>>>;

tokio::task_local! {
    /// The conversation a turn answers, set around a user turn's tool
    /// loop; gateway tool calls made in it carry it.
    pub static CONVERSATION: String;
    /// The chat of [`CONVERSATION`] the turn runs in; what "for this
    /// conversation" approvals are remembered for.
    pub static CHAT: String;
    /// The turn answers the agent's owner (issue #218): their search
    /// covers the chats of every scope they write from.
    pub static FROM_OWNER: bool;
    /// The turn answers a message in a group, which others read: the
    /// owner's search there covers that group's chats only (issue #291).
    pub static IN_GROUP: bool;
    /// Who wrote the message the turn answers, and what they wrote (cut
    /// short), for the owner to see when a call in it waits for them
    /// (issue #255).
    pub static ASKED: (String, String);
    /// What the owner refused in this turn, asked no more in it, and its
    /// questions, one at a time (issue #255).
    pub static REFUSED: std::sync::Arc<crate::approvals::Refused>;
}

/// Whether the turn answers another agent (issue #460).
pub fn for_an_agent() -> bool {
    CONVERSATION
        .try_with(|id| id.starts_with(lanting_proto::AGENT_CONVERSATION))
        .unwrap_or(false)
}

/// Whether the turn answers another person's agent (issue #463).
pub fn for_another_person() -> bool {
    CONVERSATION
        .try_with(|id| id.starts_with(lanting_proto::PERSON_CONVERSATION))
        .unwrap_or(false)
}

pub struct GatewayTool {
    spec: GatewayToolSpec,
    pending: PendingGatewayCalls,
    writer_tx: mpsc::Sender<AgentToGateway>,
}

impl GatewayTool {
    pub fn new(
        spec: GatewayToolSpec,
        pending: PendingGatewayCalls,
        writer_tx: mpsc::Sender<AgentToGateway>,
    ) -> Self {
        Self {
            spec,
            pending,
            writer_tx,
        }
    }
}

/// Tells the gateway its call is no longer waited for, when dropped before
/// the answer came.
struct Waits<'a> {
    writer_tx: &'a mpsc::Sender<AgentToGateway>,
    request_id: Option<String>,
}

impl Drop for Waits<'_> {
    fn drop(&mut self) {
        if let Some(request_id) = self.request_id.take() {
            let _ = self
                .writer_tx
                .try_send(AgentToGateway::GatewayToolCancel { request_id });
        }
    }
}

/// Wake the call waiting on `result`. Returns false when none is.
pub async fn resolve(pending: &PendingGatewayCalls, result: GatewayToolResult) -> bool {
    let waiter = pending.lock().await.remove(&result.request_id);
    waiter.is_some_and(|tx| tx.send(result).is_ok())
}

#[async_trait]
impl Tool for GatewayTool {
    fn name(&self) -> &str {
        &self.spec.name
    }

    fn description(&self) -> &str {
        &self.spec.description
    }

    fn input_schema(&self) -> Value {
        self.spec.input_schema.clone()
    }

    async fn execute(&self, _ctx: &ToolCtx, input: Value) -> ToolResult {
        let size = input.to_string().len();
        if size > MAX_INPUT_BYTES {
            return ToolResult::Error(format!(
                "input of {size} bytes exceeds the {MAX_INPUT_BYTES}-byte limit"
            ));
        }
        let request_id = Uuid::now_v7().to_string();
        let (tx, rx) = oneshot::channel();
        // Registered before sending, so a fast reply always finds it, and
        // removed however the call ends, also when this future is dropped.
        self.pending.lock().await.insert(request_id.clone(), tx);
        let _entry = crate::tool_loop::PendingEntry {
            pending: &self.pending,
            request_id: request_id.clone(),
        };
        let frame = AgentToGateway::GatewayToolCall(GatewayToolCall {
            request_id: request_id.clone(),
            name: self.spec.name.clone(),
            input,
            conversation: CONVERSATION.try_with(Clone::clone).ok(),
            chat: CHAT.try_with(Clone::clone).ok(),
            sender: ASKED.try_with(|asked| asked.0.clone()).ok(),
            from_owner: FROM_OWNER.try_with(|owner| *owner).unwrap_or(false),
            in_group: IN_GROUP.try_with(|group| *group).unwrap_or(false),
        });
        if self.writer_tx.send(frame).await.is_err() {
            return ToolResult::Error("the gateway connection is closed".into());
        }
        let mut waits = Waits {
            writer_tx: &self.writer_tx,
            request_id: Some(request_id),
        };
        let limit = self
            .spec
            .timeout_secs
            .map_or(CALL_TIMEOUT, Duration::from_secs)
            .min(MOST_TIMEOUT);
        let result = match tokio::time::timeout(limit, rx).await {
            Ok(Ok(result)) => {
                waits.request_id = None;
                result
            }
            Ok(Err(_)) => return ToolResult::Error("the gateway connection is closed".into()),
            Err(_) => {
                return ToolResult::Error(format!(
                    "{} got no answer from the gateway within {}s",
                    self.spec.name,
                    limit.as_secs()
                ));
            }
        };
        match result.outcome {
            GatewayToolOutcome::Ok { content } => ToolResult::Ok(content),
            GatewayToolOutcome::Error { message } => ToolResult::Error(message),
            _ => ToolResult::Error("the gateway sent a result this runtime cannot read".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    fn spec() -> GatewayToolSpec {
        GatewayToolSpec {
            name: "web_search".into(),
            description: "search".into(),
            input_schema: serde_json::json!({"type": "object"}),
            timeout_secs: None,
        }
    }

    async fn ctx() -> ToolCtx {
        ToolCtx {
            workspace_dir: std::env::temp_dir(),
            agent_db: lanting_db::agent::connect_in_memory()
                .await
                .expect("agent db"),
            policy: Arc::new(lanting_core::Policy::default()),
        }
    }

    #[tokio::test]
    async fn a_call_goes_to_the_gateway_and_returns_its_answer() {
        let pending: PendingGatewayCalls = Arc::default();
        let (writer_tx, mut writer_rx) = mpsc::channel(4);
        let tool = GatewayTool::new(spec(), Arc::clone(&pending), writer_tx);
        let gateway = tokio::spawn({
            let pending = Arc::clone(&pending);
            async move {
                let Some(AgentToGateway::GatewayToolCall(call)) = writer_rx.recv().await else {
                    panic!("expected a GatewayToolCall");
                };
                assert_eq!(call.name, "web_search");
                assert_eq!(call.input["query"], "lanting");
                resolve(
                    &pending,
                    GatewayToolResult {
                        request_id: call.request_id,
                        outcome: GatewayToolOutcome::Ok {
                            content: "1. Lanting".into(),
                        },
                    },
                )
                .await
            }
        });
        let result = tool
            .execute(&ctx().await, serde_json::json!({"query": "lanting"}))
            .await;
        assert!(gateway.await.expect("gateway task"));
        assert_eq!(result.text(), "1. Lanting");
        assert!(!result.is_error());
        assert!(pending.lock().await.is_empty());
    }

    #[tokio::test]
    async fn gateway_errors_reach_the_model_as_errors() {
        let pending: PendingGatewayCalls = Arc::default();
        let (writer_tx, mut writer_rx) = mpsc::channel(4);
        let tool = GatewayTool::new(spec(), Arc::clone(&pending), writer_tx);
        let gateway = tokio::spawn({
            let pending = Arc::clone(&pending);
            async move {
                let Some(AgentToGateway::GatewayToolCall(call)) = writer_rx.recv().await else {
                    panic!("expected a GatewayToolCall");
                };
                resolve(
                    &pending,
                    GatewayToolResult {
                        request_id: call.request_id,
                        outcome: GatewayToolOutcome::Error {
                            message: "no search backend".into(),
                        },
                    },
                )
                .await
            }
        });
        let result = tool.execute(&ctx().await, serde_json::json!({})).await;
        assert!(gateway.await.expect("gateway task"));
        assert!(result.is_error());
        assert_eq!(result.text(), "no search backend");
    }

    #[tokio::test]
    async fn oversized_input_is_refused_before_sending() {
        let pending: PendingGatewayCalls = Arc::default();
        let (writer_tx, mut writer_rx) = mpsc::channel(4);
        let tool = GatewayTool::new(spec(), Arc::clone(&pending), writer_tx);
        let input = serde_json::json!({"query": "x".repeat(MAX_INPUT_BYTES)});
        let result = tool.execute(&ctx().await, input).await;
        assert!(result.is_error());
        assert!(writer_rx.try_recv().is_err());
        assert!(pending.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_dropped_call_leaves_no_pending_entry() {
        let pending: PendingGatewayCalls = Arc::default();
        let (writer_tx, mut writer_rx) = mpsc::channel(4);
        let tool = GatewayTool::new(spec(), Arc::clone(&pending), writer_tx);
        let ctx = ctx().await;
        let mut call = Box::pin(tool.execute(&ctx, serde_json::json!({"query": "q"})));
        // Poll until the frame is out, then abandon the call.
        tokio::select! {
            _ = &mut call => panic!("no reply was sent"),
            frame = writer_rx.recv() => assert!(frame.is_some()),
        }
        let id = pending.lock().await.keys().next().cloned().expect("waits");
        drop(call);
        assert!(pending.lock().await.is_empty());
        match writer_rx.try_recv().expect("the gateway is told") {
            AgentToGateway::GatewayToolCancel { request_id } => assert_eq!(request_id, id),
            other => panic!("unexpected {other:?}"),
        }
    }
}
