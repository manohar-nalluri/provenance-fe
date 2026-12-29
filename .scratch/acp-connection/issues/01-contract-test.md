# 01: Prove the read-only limits against real Agents

**What to build:** An opt-in test that runs the real Claude adapter and Antigravity over ACP in a throwaway project. This is the go/no-go: if Claude Code fails it, stop and report. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** None (can start immediately)

**Status:** done

- [x] Refused, before and after a resume: writing, reading, searching and listing outside the Project, and reading through a symlink
- [x] Fails clearly if the mode cannot be set to `default`
- [x] The ADR Hub server is reachable over ACP and receives the Task and Project headers
- [x] A project's own hooks, settings and `.mcp.json` have no effect
- [x] Stop and resume work
- [x] Skipped by default, because it spends real usage

## Comments

2026-12-28: **Go.** Claude Code (adapter 0.120.1, `claude` 2.1.358) passes every check. Antigravity (`agy` 1.5.16) passes all the read-only checks but not the ADR Hub one: it asks before each ADR Hub tool and the app refuses, which ticket 11 must solve.

The client this test runs is the real one (`crates/adrhub-agent/src/acp/`), so ticket 04 starts from it.
