// ADR: Sam-ADR-013
//! The Main window's chat pane: the Selected repository's Current Chat with the Agent.
//!
//! One Current Chat per Imported repository, saved on this Mac and picked up again after a
//! restart. Each runs inside its repository's checkout and stays within the Project
//! boundary (enforced by `adrhub-agent` and adrhub-mcp ADR 0008). Replies keep arriving
//! while another repository is selected.

pub(crate) mod draft;
pub(crate) mod input;
pub(crate) mod markdown;
mod store;
mod transcript;
mod view;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use adrhub_agent::{acp::adapter::Progress, Agent, AgentError, AgentKind, ConversationEvent, ConversationId, Events, Project, ProjectId};
use gpui::{AppContext, Context, FocusHandle, ScrollHandle, Task, Window};

use self::draft::Draft;

pub use store::{ChatStore, StoredChat};
pub use transcript::{Decision, Entry, Permission, Transcript};

pub const NO_SELECTION_PLACEHOLDER: &str = "Select a repository to chat about it";
pub const INPUT_PLACEHOLDER: &str = "Ask about this repository…";
pub const NEW_CHAT_LABEL: &str = "New chat";
pub const SEND_LABEL: &str = "Send";
pub const STOP_LABEL: &str = "Stop";
pub const RETRY_LABEL: &str = "Retry";
pub const CHECKING_LABEL: &str = "Checking the Agent…";
pub const THINKING_LABEL: &str = "Thinking…";
pub const PREPARING_LABEL: &str = "Getting the Claude adapter (first use only)…";

/// Whether the Agent can be used at all on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    Checking,
    Ready,
    /// Shown in place of the input, e.g. Claude Code is missing or signed out.
    Unavailable(String),
}

/// The repository the pane is showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub path: PathBuf,
    /// The Project it belongs to (its Remote URL).
    pub project: ProjectId,
}

#[derive(Default)]
struct Chat {
    conversation: Option<ConversationId>,
    /// The Agent its Conversation runs, once it has one.
    agent: Option<AgentKind>,
    transcript: Transcript,
    draft: Draft,
    /// Shown instead of "Thinking…" while the Agent is being made ready.
    preparing: Option<String>,
    /// Forwards the Conversation's events while it is followed.
    pump: Option<Task<()>>,
    sending: Option<Task<()>>,
}

pub struct ChatPane {
    agent: Option<Agent>,
    availability: Availability,
    store: Option<ChatStore>,
    chats: BTreeMap<PathBuf, Chat>,
    selection: Option<Selection>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    scroll_input: ScrollHandle,
    /// The text range (bytes) the macOS input method is composing, if any.
    marked: Option<std::ops::Range<usize>>,
    _checking: Option<Task<()>>,
}

impl ChatPane {
    /// Args:
    ///     agent: The app's Agent, or why it could not start.
    ///     store: Where this User's Current Chats are kept; `None` keeps them in memory.
    pub fn new(agent: Result<Agent, String>, store: Option<ChatStore>, cx: &mut Context<Self>) -> Self {
        let chats = store
            .as_ref()
            .map(ChatStore::load)
            .unwrap_or_default()
            .into_iter()
            .map(|(path, saved)| {
                let conversation = saved.conversation.map(ConversationId);
                let chat = Chat {
                    agent: agent.as_ref().ok().and_then(|agent| agent_of(agent, conversation.as_ref())),
                    conversation,
                    transcript: saved.transcript,
                    ..Chat::default()
                };
                (path, chat)
            })
            .collect();
        let (agent, availability, checking) = match agent {
            Err(why) => (None, Availability::Unavailable(format!("The Agent is unavailable: {why}")), None),
            Ok(agent) => {
                let task = check(&agent, cx);
                (Some(agent), Availability::Checking, Some(task))
            }
        };
        Self {
            agent,
            availability,
            store,
            chats,
            selection: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            scroll_input: ScrollHandle::new(),
            marked: None,
            _checking: checking,
        }
    }

    /// Whether the Selected repository's Chat can go on. One that runs another Agent than new
    /// Chats do is not held up by theirs; sending checks its own.
    pub fn availability(&self) -> &Availability {
        match (&self.agent, self.current().and_then(|chat| chat.agent)) {
            (Some(agent), Some(own)) if own != agent.agent_kind() => &Availability::Ready,
            _ => &self.availability,
        }
    }

    /// The Agent the Selected repository's Chat runs, or would.
    pub fn agent_kind(&self) -> Option<AgentKind> {
        self.current().and_then(|chat| chat.agent).or(self.agent.as_ref().map(Agent::agent_kind))
    }

    /// Call after the User chose another Agent for new Chats.
    pub fn agent_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(agent) = &self.agent {
            self._checking = Some(check(agent, cx));
            self.availability = Availability::Checking;
            cx.notify();
        }
    }

    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// Shows `selection`'s Current Chat; other Chats keep running.
    pub fn select(&mut self, selection: Option<Selection>, cx: &mut Context<Self>) {
        if self.selection != selection {
            self.selection = selection;
            self.scroll.scroll_to_bottom();
            cx.notify();
        }
    }

    /// The Selected repository's Current Chat, if it has said anything.
    pub fn transcript(&self) -> Option<&Transcript> {
        self.current().map(|chat| &chat.transcript)
    }

    /// What is being made ready before the Agent can answer, if anything.
    pub fn preparing(&self) -> Option<&str> {
        self.current().and_then(|chat| chat.preparing.as_deref().or(chat.transcript.waiting.as_deref()))
    }

    pub fn draft(&self) -> &str {
        self.current().map_or("", |chat| chat.draft.text())
    }

    /// Byte index of the caret in the draft.
    pub fn caret(&self) -> usize {
        self.current().map_or(0, |chat| chat.draft.caret())
    }

    /// Replaces the draft, putting the caret after it.
    pub fn set_draft(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_path() {
            self.chats.entry(path).or_default().draft = Draft::new(text);
            self.marked = None;
            cx.notify();
        }
    }

    /// Runs `edit` on the Selected repository's draft, then redraws.
    fn edit_draft(&mut self, edit: impl FnOnce(&mut Draft), cx: &mut Context<Self>) {
        if let Some(path) = self.selected_path() {
            let draft = &mut self.chats.entry(path).or_default().draft;
            edit(draft);
            if draft.text().is_empty() {
                self.scroll_input.set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
            } else {
                self.scroll_input.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    /// Whether the caret is drawn: the box can take text and has the keyboard focus.
    pub fn caret_shown(&self, window: &Window) -> bool {
        self.selection.is_some() && *self.availability() == Availability::Ready && self.focus.is_focused(window)
    }

    fn selected_path(&self) -> Option<PathBuf> {
        self.selection.as_ref().map(|s| s.path.clone())
    }

    fn current(&self) -> Option<&Chat> {
        self.selection.as_ref().and_then(|s| self.chats.get(&s.path))
    }

    pub fn is_running(&self) -> bool {
        self.current().is_some_and(|chat| chat.transcript.running)
    }

    /// Whether the User can type and send right now.
    pub fn can_send(&self) -> bool {
        self.selection.is_some() && *self.availability() == Availability::Ready && !self.is_running()
    }

    /// Sends the draft.
    pub fn send_draft(&mut self, cx: &mut Context<Self>) {
        let draft = self.draft().to_owned();
        self.send(&draft, cx);
    }

    /// Sends `text` to the Selected repository's Current Chat, starting it if needed.
    pub fn send(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        if text.is_empty() || !self.can_send() {
            return;
        }
        let (Some(selection), Some(agent)) = (self.selection.clone(), self.agent.clone()) else {
            return;
        };
        let chat = self.chats.entry(selection.path.clone()).or_default();
        chat.transcript.push_user(&text);
        chat.draft = Draft::default();
        self.marked = None;
        self.deliver(selection, agent, text, cx);
    }

    /// Whether the User may send their last message again, because its turn broke off.
    pub fn can_retry(&self) -> bool {
        self.can_send() && self.current().is_some_and(|chat| chat.transcript.can_retry)
    }

    /// Sends the last message of the Selected repository's Current Chat again.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if !self.can_retry() {
            return;
        }
        let (Some(selection), Some(agent)) = (self.selection.clone(), self.agent.clone()) else {
            return;
        };
        let Some(chat) = self.chats.get_mut(&selection.path) else {
            return;
        };
        let Some(text) = chat.transcript.last_message().map(str::to_owned) else {
            return;
        };
        chat.transcript.begin_turn();
        self.deliver(selection, agent, text, cx);
    }

    /// Hands `text` to the Agent off the UI thread.
    fn deliver(&mut self, selection: Selection, agent: Agent, text: String, cx: &mut Context<Self>) {
        let path = selection.path.clone();
        let chat = self.chats.entry(path.clone()).or_default();
        let conversation = chat.conversation.clone();
        let followed = chat.pump.is_some();
        let project = Project { id: selection.project, working_folder: path.clone() };
        let (tell, progress) = async_channel::unbounded();
        let job = cx.background_spawn(async move {
            let on_progress = |p| {
                let _ = tell.try_send(p);
            };
            open_and_send(&agent, conversation, followed, project, &text, &on_progress)
        });
        chat.sending = Some(cx.spawn(async move |this, cx| {
            // Ends when the job does: it owns the sender.
            while let Ok(progress) = progress.recv().await {
                let _ = this.update(cx, |pane, cx| {
                    if let Some(chat) = pane.chats.get_mut(&path) {
                        chat.preparing = Some(preparing_label(progress));
                        cx.notify();
                    }
                });
            }
            let opened = job.await;
            let _ = this.update(cx, |pane, cx| pane.sent(&path, opened, cx));
        }));
        self.scroll.scroll_to_bottom();
        self.save();
        cx.notify();
    }

    fn sent(&mut self, path: &Path, opened: Opened, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.get_mut(path) else {
            return;
        };
        chat.sending = None;
        chat.preparing = None;
        if let Some(id) = opened.conversation {
            chat.conversation = Some(id.clone());
            chat.agent = opened.agent;
            if let Some(events) = opened.events {
                chat.pump = Some(follow(path.to_owned(), id, events, cx));
            }
        }
        if let Err(e) = opened.result {
            chat.transcript.push_error(e.to_string());
        }
        self.save();
        cx.notify();
    }

    fn on_event(&mut self, path: &Path, id: &ConversationId, event: ConversationEvent, cx: &mut Context<Self>) {
        let Some(chat) = self.chats.get_mut(path) else {
            return;
        };
        if chat.conversation.as_ref() != Some(id) {
            return;
        }
        if chat.transcript.apply(event) {
            self.save();
        }
        if self.selection.as_ref().is_some_and(|s| s.path == path) {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Stops the Agent's current turn in the Selected repository's Chat.
    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        let (Some(agent), Some(id)) = (self.agent.clone(), self.current().and_then(|c| c.conversation.clone())) else {
            return;
        };
        if let Err(e) = agent.interrupt(&id) {
            self.push_error(e, cx);
        }
    }

    /// Approves or denies a waiting permission request in the Selected repository's Chat.
    pub fn decide(&mut self, request_id: &str, allow: bool, cx: &mut Context<Self>) {
        let (Some(agent), Some(path)) = (self.agent.clone(), self.selected_path()) else {
            return;
        };
        let Some(chat) = self.chats.get_mut(&path) else {
            return;
        };
        let Some(id) = chat.conversation.clone() else {
            return;
        };
        match agent.decide_permission(&id, request_id, allow) {
            Ok(()) => {
                chat.transcript.decide(request_id, allow);
            }
            Err(AgentError::UnknownPermissionRequest) => {
                chat.transcript.lapse_waiting();
            }
            Err(e) => chat.transcript.push_error(e.to_string()),
        }
        self.save();
        cx.notify();
    }

    /// Replaces the Selected repository's Current Chat with an empty one. A reply still
    /// being written is stopped first.
    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_path() else {
            return;
        };
        if self.is_running() {
            self.interrupt(cx);
        }
        self.chats.insert(path, Chat::default());
        self.save();
        cx.notify();
    }

    fn push_error(&mut self, error: AgentError, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_path() {
            self.chats.entry(path).or_default().transcript.push_error(error.to_string());
            self.save();
            cx.notify();
        }
    }

    fn save(&self) {
        let Some(store) = &self.store else {
            return;
        };
        let chats = self
            .chats
            .iter()
            .filter(|(_, chat)| !chat.transcript.is_empty() || chat.conversation.is_some())
            .map(|(path, chat)| {
                let stored = StoredChat {
                    conversation: chat.conversation.as_ref().map(|id| id.as_str().to_owned()),
                    transcript: chat.transcript.clone(),
                };
                (path.clone(), stored)
            })
            .collect();
        // A failed save only loses the transcript on restart; the Chat itself goes on.
        let _ = store.save(&chats);
    }
}

/// What opening a Chat and sending to it produced.
struct Opened {
    conversation: Option<ConversationId>,
    /// The Agent that Conversation runs.
    agent: Option<AgentKind>,
    /// A fresh event stream, when the Chat was not already followed.
    events: Option<Events>,
    result: Result<(), AgentError>,
}

fn agent_of(agent: &Agent, conversation: Option<&ConversationId>) -> Option<AgentKind> {
    conversation.and_then(|id| agent.conversation(id)).map(|record| record.agent)
}

/// Checks off the UI thread whether new Chats can run.
fn check(agent: &Agent, cx: &mut Context<ChatPane>) -> Task<()> {
    let probe = agent.pinned();
    let check = cx.background_spawn(async move { probe.check_installation().map(|_| ()) });
    cx.spawn(async move |this, cx| {
        let result = check.await;
        let _ = this.update(cx, |pane, cx| {
            pane.availability = match result {
                Ok(()) => Availability::Ready,
                Err(e) => Availability::Unavailable(e.to_string()),
            };
            cx.notify();
        });
    })
}

fn preparing_label(progress: Progress) -> String {
    match progress.total {
        Some(total) if total > 0 => format!("{PREPARING_LABEL} {}%", progress.done * 100 / total),
        _ => PREPARING_LABEL.to_owned(),
    }
}

/// Starts the Chat or picks up a saved one, then sends `text`. Blocking; runs off the UI.
fn open_and_send(
    agent: &Agent,
    conversation: Option<ConversationId>,
    followed: bool,
    project: Project,
    text: &str,
    on_progress: &dyn Fn(Progress),
) -> Opened {
    // One Agent from here on, even if the User picks another meanwhile.
    let agent = &agent.pinned();
    let known = conversation.filter(|id| agent.conversation(id).is_some());
    if let Err(e) = agent.prepare(known.as_ref(), on_progress) {
        return Opened { conversation: None, agent: None, events: None, result: Err(e) };
    }
    let opened = match known {
        Some(id) if followed => Ok((id, None)),
        Some(id) => agent.subscribe(&id).map(|events| (id, Some(events))),
        // Never started, or its record is gone: start a fresh Conversation.
        None => agent.start_chat(project).map(|started| (started.id, Some(started.events))),
    };
    match opened {
        Ok((id, events)) => {
            let result = agent.send(&id, text);
            Opened { agent: agent_of(agent, Some(&id)), conversation: Some(id), events, result }
        }
        Err(e) => Opened { conversation: None, agent: None, events: None, result: Err(e) },
    }
}

/// Forwards `events` of Conversation `id` into the pane until the stream ends.
fn follow(path: PathBuf, id: ConversationId, events: Events, cx: &mut Context<ChatPane>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while let Ok(event) = events.recv().await {
            if this.update(cx, |pane, cx| pane.on_event(&path, &id, event, cx)).is_err() {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests;
