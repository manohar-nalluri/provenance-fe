# 02: Put a Connection behind the Agent interface

**What to build:** Chat, Sync conflicts and reconciliation call one interface with Headless as its only implementation. No behaviour changes. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** None (can start immediately)

**Status:** done

- [x] Conversation records hold the Agent, Connection, Access level and the Agent's session id; old records load as Claude Code, Headless, Read-only
- [x] A Conversation always resumes on its own Connection
- [x] A developer setting picks the Connection for new Conversations and defaults to Headless
- [x] Every existing Agent, Chat and conflict test still passes unchanged

## Comments

2026-12-28: the setting is `{"connection": "acp"}` in `~/Library/Application Support/Provenance/developer-settings.json`, read at launch. Until ticket 04, starting a Conversation with it on fails with a clear error. A Connection is a `Link` in `crates/adrhub-agent/src/agent/link.rs`; Headless is `headless.rs` beside it.
