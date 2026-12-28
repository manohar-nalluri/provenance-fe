# 01: Prove the read-only limits against real Agents

**What to build:** An opt-in test that runs the real Claude adapter and Antigravity over ACP in a throwaway project. This is the go/no-go: if Claude Code fails it, stop and report. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] Refused, before and after a resume: writing, reading, searching and listing outside the Project, and reading through a symlink
- [ ] Fails clearly if the mode cannot be set to `default`
- [ ] The ADR Hub server is reachable over ACP and receives the Task and Project headers
- [ ] A project's own hooks, settings and `.mcp.json` have no effect
- [ ] Stop and resume work
- [ ] Skipped by default, because it spends real usage
