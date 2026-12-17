// ADR: Sam-ADR-010
//! Placeholder text for the conflicts card until its data source exists. Every
//! visible string starts with `Mock:`.

pub const MOCK_CONFLICTS_TAB: &str = "Mock: Conflicts 3";

pub const MOCK_CONFLICTS_TITLE: &str = "Mock: 3 conflicts need you";

pub const MOCK_CONFLICTS: [&str; 3] = [
    "Mock: ADR-012 and ADR-019 both decide where sessions are stored",
    "Mock: ADR-007 is accepted but its affected folder was removed",
    "Mock: ADR-021 contradicts the caching rule in ADR-004",
];

pub const MOCK_VISIBLE_STRINGS: &[&str] = &[
    MOCK_CONFLICTS_TAB,
    MOCK_CONFLICTS_TITLE,
    MOCK_CONFLICTS[0],
    MOCK_CONFLICTS[1],
    MOCK_CONFLICTS[2],
];
