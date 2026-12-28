Status: ready-for-agent

# ACP Connection: run Agents over the Agent Client Protocol, beside headless

Vocabulary follows `GLOSSARY.md` (Agent, Connection, Access level, Conversation, Chat, Task, Import conflict, Project boundary) and `crates/adrhub-mcp/GLOSSARY.md` (Decision Record, Supersede, Reconciled, Local DB). Decisions: Manohar-ADR-005, adrhub-mcp ADR 0015. Evidence: `docs/research/acp-prototype-findings.md`.

## Problem Statement

The app runs only Claude Code, through its headless mode. A User who prefers Codex or Antigravity cannot use Chat, Sync conflict resolution or reconciliation. When a reconciliation Task is unsure, it may ask a Question that nothing in the app can answer.

## Solution

- A second Connection, ACP, sits behind the existing Agent interface. A switch in Settings picks it for new Conversations with Claude Code; Headless stays the default. The User also picks the Agent there (ticket 14).
- Chat, Sync conflicts and reconciliation work the same on both.
- Over ACP, reconciliation never asks. What it cannot decide becomes an Import conflict that the User settles on a card.
- Headless is retired once ACP meets the bar below.

## User Stories

1. As a developer, I want one setting that picks the Connection for new Conversations, so that I can compare the two.
2. As a User, I want an existing Chat to stay on the Connection it started with, so that I never lose its history.
3. As a User, I want an Agent to be unable to change files or read outside the Project, whichever Agent I use.
4. As a User, I want to be told when an Agent is not installed or not signed in and what to do, so that I can fix it myself.
5. As a User, I want Chat to stream, stop, and resume after a restart, as it does today.
6. As a User, I want each file the Agent was unsure about shown with its reason, so that I can decide quickly.
7. As a User, I want to choose Keep ADR Hub's, Use the repo's or Keep both when a file clashes with a record, and Import or Leave out when it stands alone.
8. As a User, I want the Initial Upload held until I have settled every Import conflict, so that undecided records do not reach my team.
9. As a User, I want short failures retried for me and lasting ones explained, so that my usage is not spent without a result.
10. As a developer, I want a local log of how each Conversation went, so that "stable" is a measurement.

## Implementation Decisions

### Safety
- Before the first message, and after every resume, the app sets the mode to `default` and confirms it. If it cannot, the Conversation fails and nothing is sent.
- The app answers every permission request. It resolves symlinks in every path in the request's input and locations, and refuses if any is outside the Project. A Chat may ask the User about anything else, but never about a write while the Access level is Read-only. A Task refuses everything not allowed in advance.
- Claude Code gets only Read, Grep and Glob, no setting files, and only the ADR Hub server. Sync conflicts get no tools and no server.
- The app offers no file system or terminal capability to the Agent.

### Conversations
- A record gains the Agent, the Connection, the Access level and the Agent's own session id. Records without them load as Claude Code, Headless, Read-only.
- One Agent process per Conversation.

### Retries
- Up to 3, after about 5 seconds, 30 seconds and 2 minutes, for crashes and connection errors.
- Never for: not signed in, usage limit reached, a failed safety check.
- Chat: only if no part of the reply has arrived; otherwise the User gets a Retry button.
- Reconciliation: continues with only the files that have no decision yet.
- Sync conflict: left open for the User after the last retry. Retries and the resolver's current 120-second limit must be reconciled in ticket 09.

### Experiment log
- One line per Conversation on this Mac: Agent, Connection, kind, start, duration, retries, outcome, error type. No message text, file paths or record contents. Never uploaded.

## When headless can be retired

All three:
1. ACP passes the same behaviour tests as headless for Chat, Sync conflicts and reconciliation.
2. The team has used ACP as the default for two weeks without switching back.
3. No unfinished Tasks remain on Headless.

## Testing Decisions

- Feature tests run against the Agent interface with a fake ACP Agent, like the existing fake driver.
- An opt-in contract test runs the real Agents. It must pass before an Agent is offered, and again whenever its pinned version changes.

## Out of Scope

- Ticket work: sandboxes, editing files, any Access level besides Read-only.
- Answering Questions in the app.
- Changing headless behaviour, including its Tasks that can wait on a Question.
- Guardrails and Enforcement Hooks for Agents other than Claude Code.
- ACP version 2.

## Scope of Import conflicts

`mark_conflict` covers ADR files only (confirmed by the User on 2026-12-28). Spec and glossary files are still imported or left out by the Agent, with its reason in the change log.
