#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentError {
    #[error("Claude Code is not installed. Install it from https://claude.com/claude-code and try again.")]
    NotInstalled,
    #[error("Claude Code is installed but not signed in. Run `claude` in a terminal to sign in, then try again.")]
    SignedOut,
    #[error("Claude Code {found} is too old; version {minimum} or newer is needed. Please update it.")]
    TooOld { found: String, minimum: String },
    #[error("could not check the installed Claude Code: {0}")]
    Installation(String),
    #[error("no such Conversation")]
    UnknownConversation,
    #[error("this Conversation already has an Agent running; only one may run at a time")]
    AlreadyRunning,
    #[error("no such permission request is waiting for a decision")]
    UnknownPermissionRequest,
    #[error("could not start the Agent: {0}")]
    Spawn(String),
    #[error("could not read or save Conversations: {0}")]
    Store(String),
    #[error("could not talk to the Agent: {0}")]
    Io(String),
}
