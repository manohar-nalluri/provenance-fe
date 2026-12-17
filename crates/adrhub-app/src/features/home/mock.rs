// ADR: Sam-ADR-010
//! Placeholder text for the conflicts card and the chat pane until their data
//! sources exist. Every visible string starts with `Mock:`.

pub const MOCK_CONFLICTS_TAB: &str = "Mock: Conflicts 3";

pub const MOCK_CONFLICTS_TITLE: &str = "Mock: 3 conflicts need you";

pub const MOCK_CONFLICTS: [&str; 3] = [
    "Mock: ADR-012 and ADR-019 both decide where sessions are stored",
    "Mock: ADR-007 is accepted but its affected folder was removed",
    "Mock: ADR-021 contradicts the caching rule in ADR-004",
];

pub const MOCK_CHAT_TITLE: &str = "Mock: Ask ADR Hub";

/// Alternating messages, the User's question first.
pub const MOCK_CHAT: [&str; 2] = [
    "Mock: Why do we sign requests on the client?",
    "Mock: ADR-003 decided it so the server never sees the raw token.",
];

pub const MOCK_CHAT_SUGGESTIONS: [&str; 2] = [
    "Mock: Which ADRs affect this folder?",
    "Mock: Summarise the open conflicts",
];

pub const MOCK_CHAT_INPUT: &str = "Mock: Ask about your decisions…";

pub const MOCK_VISIBLE_STRINGS: &[&str] = &[
    MOCK_CONFLICTS_TAB,
    MOCK_CONFLICTS_TITLE,
    MOCK_CONFLICTS[0],
    MOCK_CONFLICTS[1],
    MOCK_CONFLICTS[2],
    MOCK_CHAT_TITLE,
    MOCK_CHAT[0],
    MOCK_CHAT[1],
    MOCK_CHAT_SUGGESTIONS[0],
    MOCK_CHAT_SUGGESTIONS[1],
    MOCK_CHAT_INPUT,
];
