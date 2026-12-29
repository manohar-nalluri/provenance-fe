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
    #[error("Antigravity is not installed. Install its command line tool `agy` from https://antigravity.google and try again.")]
    AntigravityNotInstalled,
    #[error("Antigravity is installed but not signed in. Run `agy login` in a terminal to sign in, then try again.")]
    AntigravitySignedOut,
    #[error("Antigravity {found} is too old; version {minimum} or newer is needed. Run `agy update` in a terminal.")]
    AntigravityTooOld { found: String, minimum: String },
    #[error("could not check the installed Antigravity: {0}")]
    AntigravityInstallation(String),
    #[error("could not download the Claude adapter: {0}. Check your internet connection and try again.")]
    AdapterDownload(String),
    #[error("the downloaded Claude adapter is not the expected one, so it was deleted and not run. Try again later.")]
    AdapterChecksum,
    #[error("no such Conversation")]
    UnknownConversation,
    #[error("this Conversation already has an Agent running; only one may run at a time")]
    AlreadyRunning,
    #[error("no such permission request is waiting for a decision")]
    UnknownPermissionRequest,
    #[error("a Task is already running in this Project; wait for it to end or cancel it")]
    TaskAlreadyRunning,
    #[error("this Task is not waiting for Answers")]
    NotWaitingForAnswers,
    #[error("that Question is not among the Task's unanswered Questions")]
    UnknownQuestion,
    #[error("this Task waited too long and is Expired; start a new one")]
    Expired,
    #[error("this Task is still in progress; it can be continued as a Chat once it ends")]
    TaskInProgress,
    #[error("only Tasks can be cancelled; interrupt a Chat instead")]
    NotATask,
    #[error("this Task has already ended")]
    Finished,
    #[error("could not start the Agent: {0}")]
    Spawn(String),
    #[error("could not read or save Conversations: {0}")]
    Store(String),
    #[error("could not talk to the Agent: {0}")]
    Io(String),
}
