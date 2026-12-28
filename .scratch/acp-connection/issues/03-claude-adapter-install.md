# 03: Install the pinned Claude adapter

**What to build:** The app downloads one pinned version of `claude-agent-acp`, checks its SHA-256 and runs it with the User's own `claude`. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 02

**Status:** ready-for-agent

- [ ] A wrong checksum is refused and nothing is run
- [ ] Downloads only when ACP is first used, with progress and a clear failure message
- [ ] Checks for the lowest `claude` version the adapter supports
- [ ] Tells apart: not installed, too old, not signed in
- [ ] Never reads or stores credentials
