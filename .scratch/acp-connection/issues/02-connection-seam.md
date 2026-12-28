# 02: Put a Connection behind the Agent interface

**What to build:** Chat, Sync conflicts and reconciliation call one interface with Headless as its only implementation. No behaviour changes. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] Conversation records hold the Agent, Connection, Access level and the Agent's session id; old records load as Claude Code, Headless, Read-only
- [ ] A Conversation always resumes on its own Connection
- [ ] A developer setting picks the Connection for new Conversations and defaults to Headless
- [ ] Every existing Agent, Chat and conflict test still passes unchanged
