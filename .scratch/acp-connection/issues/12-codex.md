# 12: Offer Codex

**What to build:** Codex over ACP. It limits writes but not reads, so it probably needs a macOS sandbox around it. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 11

**Status:** ready-for-agent

- [ ] The contract test proves it cannot read outside the Project
- [ ] Chat, Sync conflicts and reconciliation pass the same tests

## Comments

2026-12-28: not started. It is blocked by 11, and neither `codex` nor `codex-acp` is installed on this Mac.
