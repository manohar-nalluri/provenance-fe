//! What a Chat has said so far, built from the Conversation's events. GPUI-free.

use adrhub_agent::{ConversationEvent, ConversationState, PermissionRequest};
use serde::{Deserialize, Serialize};

/// One line of a Chat as the pane shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Entry {
    /// What the User typed.
    User(String),
    /// The Agent's reply text, as written so far.
    Agent(String),
    /// The Agent used a tool, e.g. `Read src/main.rs`.
    Tool { tool: String, target: Option<String> },
    /// The Agent asked to do something outside its allowed tools.
    Permission(Permission),
    /// Something went wrong; shown in place, the Chat stays usable.
    Error(String),
    /// The User stopped the Agent mid-turn.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Permission {
    pub request_id: String,
    pub tool: String,
    pub description: Option<String>,
    pub decision: Decision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Waiting,
    Approved,
    Denied,
    /// The Agent that asked is gone (e.g. the app was quit); nothing to decide.
    Lapsed,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub entries: Vec<Entry>,
    /// The Agent is taking its turn.
    #[serde(skip)]
    pub running: bool,
    /// What the Agent is waiting for, shown instead of "Thinking…".
    #[serde(skip)]
    pub waiting: Option<String>,
    /// The last turn broke off and the User may send it again.
    #[serde(skip)]
    pub can_retry: bool,
}

impl Transcript {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn push_user(&mut self, text: &str) {
        self.entries.push(Entry::User(text.to_owned()));
        self.begin_turn();
    }

    /// The Agent takes its turn, on a new message or the last one again.
    pub fn begin_turn(&mut self) {
        self.running = true;
        self.can_retry = false;
    }

    /// What the User said last.
    pub fn last_message(&self) -> Option<&str> {
        self.entries.iter().rev().find_map(|e| match e {
            Entry::User(text) => Some(text.as_str()),
            _ => None,
        })
    }

    pub fn push_error(&mut self, message: impl Into<String>) {
        self.entries.push(Entry::Error(message.into()));
        self.running = false;
    }

    /// Applies one event of the Chat's Conversation.
    ///
    /// Returns: whether the turn just ended (a good moment to save).
    pub fn apply(&mut self, event: ConversationEvent) -> bool {
        self.waiting = None;
        match event {
            ConversationEvent::TextDelta(text) => match self.entries.last_mut() {
                Some(Entry::Agent(reply)) => reply.push_str(&text),
                _ => self.entries.push(Entry::Agent(text)),
            },
            ConversationEvent::ToolActivity { tool, target } => {
                self.entries.push(Entry::Tool { tool, target });
            }
            ConversationEvent::PermissionRequested(PermissionRequest {
                id,
                tool,
                description,
                ..
            }) => self.entries.push(Entry::Permission(Permission {
                request_id: id,
                tool,
                description,
                decision: Decision::Waiting,
            })),
            ConversationEvent::TurnEnded { interrupted } => {
                if interrupted {
                    self.entries.push(Entry::Stopped);
                }
                self.running = false;
                self.lapse_waiting();
                return true;
            }
            ConversationEvent::StateChanged(state) => {
                self.running = state == ConversationState::Running;
            }
            ConversationEvent::Error(message) => self.push_error(message),
            ConversationEvent::Retrying { attempt, of, after } => {
                let seconds = after.as_secs().max(1);
                self.waiting = Some(format!("Connection lost. Trying again in {seconds} s ({attempt} of {of})…"));
            }
            ConversationEvent::RetryOffered => self.can_retry = true,
            // Task-only events; a Chat never receives them.
            ConversationEvent::QuestionsAsked(_) | ConversationEvent::ExpiryWarning { .. } => {}
        }
        false
    }

    /// Records the User's decision on a waiting permission request.
    ///
    /// Returns: false when no such request is waiting.
    pub fn decide(&mut self, request_id: &str, allow: bool) -> bool {
        for entry in &mut self.entries {
            if let Entry::Permission(p) = entry
                && p.request_id == request_id
                && p.decision == Decision::Waiting
            {
                p.decision = if allow { Decision::Approved } else { Decision::Denied };
                return true;
            }
        }
        false
    }

    /// Marks every waiting permission request as no longer answerable.
    pub fn lapse_waiting(&mut self) {
        for entry in &mut self.entries {
            if let Entry::Permission(p) = entry
                && p.decision == Decision::Waiting
            {
                p.decision = Decision::Lapsed;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn request(id: &str) -> ConversationEvent {
        ConversationEvent::PermissionRequested(PermissionRequest {
            id: id.into(),
            tool: "Read".into(),
            description: Some(".env".into()),
            input: json!({}),
        })
    }

    #[test]
    fn text_deltas_join_into_one_reply_and_a_tool_call_starts_a_new_one() {
        let mut t = Transcript::default();
        t.push_user("Why?");
        t.apply(ConversationEvent::TextDelta("Let me ".into()));
        t.apply(ConversationEvent::TextDelta("look.".into()));
        t.apply(ConversationEvent::ToolActivity { tool: "Read".into(), target: Some("src/main.rs".into()) });
        t.apply(ConversationEvent::TextDelta("Because.".into()));
        assert_eq!(
            t.entries,
            [
                Entry::User("Why?".into()),
                Entry::Agent("Let me look.".into()),
                Entry::Tool { tool: "Read".into(), target: Some("src/main.rs".into()) },
                Entry::Agent("Because.".into()),
            ]
        );
    }

    #[test]
    fn running_follows_the_conversation_state_and_ends_with_the_turn() {
        let mut t = Transcript::default();
        t.push_user("Hi");
        assert!(t.running);
        t.apply(ConversationEvent::StateChanged(ConversationState::Running));
        assert!(t.running);
        assert!(t.apply(ConversationEvent::TurnEnded { interrupted: false }));
        assert!(!t.running);
        assert!(!t.entries.contains(&Entry::Stopped));
    }

    #[test]
    fn an_interrupted_turn_is_marked_stopped() {
        let mut t = Transcript::default();
        t.push_user("Hi");
        t.apply(ConversationEvent::TurnEnded { interrupted: true });
        assert_eq!(t.entries.last(), Some(&Entry::Stopped));
    }

    #[test]
    fn a_permission_is_decided_once_and_lapses_when_the_turn_ends() {
        let mut t = Transcript::default();
        t.apply(request("r1"));
        t.apply(request("r2"));
        assert!(t.decide("r1", true));
        assert!(!t.decide("r1", false), "already decided");
        assert!(!t.decide("nope", true));
        t.apply(ConversationEvent::TurnEnded { interrupted: false });
        let decisions: Vec<Decision> = t
            .entries
            .iter()
            .filter_map(|e| match e {
                Entry::Permission(p) => Some(p.decision),
                _ => None,
            })
            .collect();
        assert_eq!(decisions, [Decision::Approved, Decision::Lapsed]);
    }

    #[test]
    fn an_error_is_shown_and_ends_the_turn() {
        let mut t = Transcript::default();
        t.push_user("Hi");
        t.apply(ConversationEvent::Error("the Agent stopped".into()));
        assert_eq!(t.entries.last(), Some(&Entry::Error("the Agent stopped".into())));
        assert!(!t.running);
    }
}
