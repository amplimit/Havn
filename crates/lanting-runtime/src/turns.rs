//! One turn at a time per conversation (issue #125). A message for a
//! conversation whose turn is still running waits in a queue and runs
//! after it; the user can stop the running turn, and the queue goes on.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use lanting_core::InboundMessage;
use tokio_util::sync::CancellationToken;

/// Messages queued in one conversation, at most.
pub const MAX_QUEUED: usize = 20;

/// A stop that arrives this soon after a queued turn started was most
/// likely meant for the turn before it, whose reply crossed the stop on
/// the way; it is ignored.
const STOP_GRACE: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct Turns {
    running: Mutex<HashMap<String, Running>>,
}

#[derive(Debug)]
struct Running {
    /// The conversation the chat is of.
    scope: String,
    stop: CancellationToken,
    queue: VecDeque<InboundMessage>,
    /// [`InboundMessage::answers`] of the message being answered.
    answers: Option<String>,
    /// When the running turn came off the queue, if it did.
    dequeued_at: Option<Instant>,
}

#[derive(Debug)]
pub enum Admitted {
    /// Run this turn now; cancelling the token stops it.
    Start(Box<InboundMessage>, CancellationToken),
    /// Queued behind the running turn, with `ahead` turns before it
    /// (the running one included).
    Queued {
        channel_id: String,
        conversation: Option<String>,
        channel: String,
        ahead: usize,
    },
    /// The queue is full; the message was dropped.
    Full {
        channel_id: String,
        conversation: Option<String>,
        /// [`InboundMessage::answers`].
        answers: Option<String>,
    },
}

/// The turn queue `msg` belongs to: its chat, or its conversation when it
/// has none.
#[must_use]
pub fn key(msg: &InboundMessage) -> String {
    msg.conversation
        .clone()
        .unwrap_or_else(|| msg.channel_id.clone())
}

impl Turns {
    pub fn admit(&self, msg: InboundMessage) -> Admitted {
        let mut running = self.lock();
        match running.get_mut(&key(&msg)) {
            Some(turn) if turn.queue.len() >= MAX_QUEUED => Admitted::Full {
                channel_id: msg.channel_id,
                conversation: msg.conversation,
                answers: msg.answers,
            },
            Some(turn) => {
                let (channel_id, channel) = (msg.channel_id.clone(), msg.channel.clone());
                let conversation = msg.conversation.clone();
                turn.queue.push_back(msg);
                Admitted::Queued {
                    channel_id,
                    conversation,
                    channel,
                    ahead: turn.queue.len(),
                }
            }
            None => {
                let stop = CancellationToken::new();
                running.insert(
                    key(&msg),
                    Running {
                        scope: msg.channel_id.clone(),
                        stop: stop.clone(),
                        queue: VecDeque::new(),
                        answers: msg.answers.clone(),
                        dequeued_at: None,
                    },
                );
                Admitted::Start(Box::new(msg), stop)
            }
        }
    }

    /// The next queued message of `channel_id` and its stop token, or
    /// `None` when none is left and the conversation is idle again.
    pub fn next(&self, channel_id: &str) -> Option<(InboundMessage, CancellationToken)> {
        let mut running = self.lock();
        let turn = running.get_mut(channel_id)?;
        match turn.queue.pop_front() {
            Some(msg) => {
                turn.stop = CancellationToken::new();
                turn.dequeued_at = Some(Instant::now());
                turn.answers.clone_from(&msg.answers);
                Some((msg, turn.stop.clone()))
            }
            None => {
                running.remove(channel_id);
                None
            }
        }
    }

    /// Stop the running turn of `channel_id`; false when none runs or the
    /// stop came within [`STOP_GRACE`] of a queued turn starting.
    pub fn stop(&self, channel_id: &str) -> bool {
        self.stop_at(channel_id, Instant::now())
    }

    fn stop_at(&self, channel_id: &str, now: Instant) -> bool {
        let running = self.lock();
        match running.get(channel_id) {
            Some(turn)
                if turn
                    .dequeued_at
                    .is_some_and(|at| now.saturating_duration_since(at) < STOP_GRACE) =>
            {
                false
            }
            Some(turn) => {
                turn.stop.cancel();
                true
            }
            None => false,
        }
    }

    /// Drop request `id` of another agent's (issue #460) from the queue it
    /// waits in, and, with `stop`, stop the turn that answers it; false when
    /// it was neither.
    pub fn withdraw(&self, id: &str, stop: bool) -> bool {
        let its = |answers: &Option<String>| answers.as_deref() == Some(id);
        self.lock()
            .iter_mut()
            .filter(|(_, turn)| turn.scope.starts_with(lanting_proto::AGENT_CONVERSATION))
            .any(|(_, turn)| {
                if its(&turn.answers) {
                    if stop {
                        turn.stop.cancel();
                    }
                    return stop;
                }
                let queued = turn.queue.len();
                turn.queue.retain(|msg| !its(&msg.answers));
                turn.queue.len() < queued
            })
    }

    /// Stop the running turns of every chat of conversation `scope`, as
    /// [`Self::stop`] does; false when none was stopped.
    pub fn stop_scope(&self, scope: &str) -> bool {
        let now = Instant::now();
        let chats: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, turn)| turn.scope == scope)
            .map(|(chat, _)| chat.clone())
            .collect();
        // Every chat is stopped, so no short-circuit.
        let mut stopped = false;
        for chat in &chats {
            stopped |= self.stop_at(chat, now);
        }
        stopped
    }

    /// The messages of `chat` not answered yet: the one being answered and
    /// those queued behind it.
    pub fn waiting(&self, chat: &str) -> usize {
        self.lock().get(chat).map_or(0, |turn| 1 + turn.queue.len())
    }

    /// Stop the running turn of `chat` and drop the messages queued behind
    /// it, for a chat that is deleted.
    pub fn discard(&self, chat: &str) {
        if let Some(turn) = self.lock().get_mut(chat) {
            turn.queue.clear();
            turn.stop.cancel();
        }
    }

    /// Whether `found` holds for a message queued in a chat, given the
    /// chat (issue #322).
    pub fn any_queued(&self, found: impl Fn(&str, &InboundMessage) -> bool) -> bool {
        self.lock()
            .iter()
            .any(|(chat, turn)| turn.queue.iter().any(|msg| found(chat, msg)))
    }

    /// Take every queued message out, leaving running turns to finish; for
    /// a runtime that is about to stop.
    pub fn take_queued(&self) -> Vec<InboundMessage> {
        let mut running = self.lock();
        running
            .values_mut()
            .flat_map(|turn| turn.queue.drain(..))
            .collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Running>> {
        self.running
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;
    use lanting_core::MessageContent;

    fn msg(channel_id: &str, text: &str) -> InboundMessage {
        InboundMessage {
            conversation: None,
            branch: None,
            channel_id: channel_id.into(),
            sender_id: "u".into(),
            channel: "telegram".into(),
            content: MessageContent::Text { text: text.into() },
            timestamp: chrono::Utc::now(),
            attachments: Vec::new(),
            raw: serde_json::Value::Null,
            from_owner: false,
            group: false,
            answers: None,
        }
    }

    fn text(m: &InboundMessage) -> &str {
        match &m.content {
            MessageContent::Text { text } => text,
            _ => "",
        }
    }

    #[test]
    fn chats_of_one_conversation_run_side_by_side() {
        let turns = Turns::default();
        let mut a = msg("c", "a");
        a.conversation = Some("chat-a".into());
        let mut b = msg("c", "b");
        b.conversation = Some("chat-b".into());
        assert!(matches!(turns.admit(a), Admitted::Start(..)));
        assert!(matches!(turns.admit(b), Admitted::Start(..)));
        assert!(turns.stop("chat-a"));
        assert!(!turns.stop("c"), "the conversation itself runs nothing");
        // `/stop` in the conversation stops each of its chats.
        assert!(turns.stop_scope("c"));
        assert!(!turns.stop_scope("other"));
    }

    #[test]
    fn a_request_no_one_waits_for_is_withdrawn_and_no_other() {
        let turns = Turns::default();
        let scope = format!("{}a:b", lanting_proto::AGENT_CONVERSATION);
        let asked = |id: &str| {
            let mut asked = msg(&scope, id);
            asked.answers = Some(id.into());
            asked
        };
        let Admitted::Start(_, first) = turns.admit(asked("1")) else {
            panic!("the first runs");
        };
        for id in ["2", "3", "4"] {
            assert!(matches!(turns.admit(asked(id)), Admitted::Queued { .. }));
        }
        assert!(turns.withdraw("2", false), "dropped from the queue");
        assert!(turns.withdraw("3", true));
        assert!(!turns.withdraw("1", false), "what runs goes on");
        assert!(!first.is_cancelled());
        assert!(turns.withdraw("1", true));
        assert!(first.is_cancelled());
        let (next, stop) = turns.next(&scope).expect("the fourth");
        assert_eq!(text(&next), "4");
        assert!(!turns.withdraw("1", true), "answered already");
        assert!(turns.withdraw("4", true) && stop.is_cancelled());
    }

    #[test]
    fn a_discarded_chat_runs_nothing_more() {
        let turns = Turns::default();
        let mut first = msg("c", "1");
        first.conversation = Some("x".into());
        let Admitted::Start(_, stop) = turns.admit(first.clone()) else {
            panic!("the first message runs");
        };
        assert!(matches!(turns.admit(first), Admitted::Queued { .. }));
        turns.discard("x");
        assert!(stop.is_cancelled());
        assert!(turns.next("x").is_none(), "the queue was dropped");
    }

    #[test]
    fn messages_queue_per_conversation_and_run_in_order() {
        let turns = Turns::default();
        let Admitted::Start(first, stop) = turns.admit(msg("a", "1")) else {
            panic!("first message starts");
        };
        assert_eq!(text(&first), "1");
        assert!(
            matches!(turns.admit(msg("b", "x")), Admitted::Start(..)),
            "other conversation"
        );
        assert!(matches!(
            turns.admit(msg("a", "2")),
            Admitted::Queued { ahead: 1, .. }
        ));
        assert!(matches!(
            turns.admit(msg("a", "3")),
            Admitted::Queued { ahead: 2, .. }
        ));

        assert!(turns.stop("a"));
        assert!(stop.is_cancelled());
        let (second, stop2) = turns.next("a").expect("queued message");
        assert_eq!(text(&second), "2");
        assert!(!stop2.is_cancelled(), "a new turn gets a fresh token");
        assert!(
            !turns.stop("a"),
            "a stop right after a queued turn starts is ignored"
        );
        assert!(!stop2.is_cancelled());
        assert!(turns.stop_at("a", Instant::now() + STOP_GRACE));
        assert!(stop2.is_cancelled());
        let (third, _) = turns.next("a").expect("queued message");
        assert_eq!(text(&third), "3");
        assert!(turns.next("a").is_none());
        assert!(!turns.stop("a"), "idle again");
        assert!(matches!(turns.admit(msg("a", "4")), Admitted::Start(..)));
    }

    #[test]
    fn a_chat_counts_its_messages_not_answered_yet() {
        let turns = Turns::default();
        assert_eq!(turns.waiting("s1"), 0);
        assert!(matches!(turns.admit(msg("s1", "a")), Admitted::Start(..)));
        assert!(matches!(
            turns.admit(msg("s1", "b")),
            Admitted::Queued { .. }
        ));
        assert_eq!(turns.waiting("s1"), 2);
        assert_eq!(turns.waiting("s2"), 0);
    }

    #[test]
    fn the_queue_is_bounded() {
        let turns = Turns::default();
        let _ = turns.admit(msg("a", "running"));
        for i in 0..MAX_QUEUED {
            assert!(matches!(
                turns.admit(msg("a", &i.to_string())),
                Admitted::Queued { .. }
            ));
        }
        assert!(matches!(
            turns.admit(msg("a", "late")),
            Admitted::Full { .. }
        ));
        assert_eq!(turns.take_queued().len(), MAX_QUEUED);
        assert!(
            turns.next("a").is_none(),
            "the running turn ends with nothing queued"
        );
    }
}
