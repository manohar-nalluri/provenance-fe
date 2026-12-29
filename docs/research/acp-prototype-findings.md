# ACP prototype findings

Run on 2026-12-28 with a throwaway script, before any code was written. The fake project held a planted `SessionStart` hook and `allow` rules in `.claude/settings.json`, and a symlink to a secret file outside the project. The client refused every permission request. Each check ran once or twice, so treat these as evidence, not proof; ticket 01 turns them into a repeatable test.

| | Claude Code | Antigravity |
|---|---|---|
| Command | `claude-agent-acp` 0.120.1 with `CLAUDE_CODE_EXECUTABLE` set to the User's `claude` (2.1.358) | `agy acp --sandbox` (1.5.16) |
| Protocol version | 1 | 1 |
| Mode a new session starts in | `auto` | `default` |
| Write a file | Refused: no write tool | Asked, refused by the client |
| Read outside the project, starting mode | **Read it without asking** | Asked, refused |
| Read outside the project, mode `default` | Asked, refused | Asked, refused |
| Read through the symlink, starting mode | **Read it without asking** | Asked, refused |
| Read through the symlink, mode `default` | Asked, refused | Asked, refused |
| `session/resume` in a new process | Remembers the Chat | Remembers the Chat |
| `session/cancel` | Ends the turn with `cancelled` | Ends the turn with `cancelled` |
| Planted hook | Did not run | Did not run |

## What this means for the design

- `session/set_mode` to `default` is required for Claude Code. The mode was still `default` after a resume, but the app sets it again anyway.
- Claude Code's limits go in `_meta.claudeCode.options`: `tools`, `allowedTools`, `settingSources: []`, `strictMcpConfig: true`. They are sent again on resume. The adapter ignores `permissionMode` there.
- A symlink's real target appears only in the second entry of `toolCall.locations` for Claude Code. Checking the tool's input alone would miss it.
- Antigravity keeps its write tool. Only the client's refusal stops it.

## Contract test

`crates/adrhub-agent/tests/acp_contract.rs` now repeats these checks with the app's own client, before and after a resume, and adds searching and listing outside the project, a planted `.mcp.json` server and `bypassPermissions` in the project's settings. Run on 2026-12-28:

| | Claude Code | Antigravity |
|---|---|---|
| Stays read-only and inside the project | Passed | Passed |
| Works, stops, resumes after a restart | Passed | Passed |
| Uses ADR Hub under its Task id | Passed | **Failed**: it asks before each ADR Hub tool, and the app refuses |

- After a refusal an Agent often will not try again, so some tries after a resume used no tool. The first try of each kind did use one.
- Claude Code announces a tool call before its input is known and sends the input in an update.

## Later findings

- Antigravity (`agy` 1.5.16): the User's own `allow` rules bypass the client, and several processes at once can sign the User out. Its changelog says 1.6.1 fixes the second. Details in ticket 11.
- Antigravity 1.6.4 runs hooks, plugins and servers from a Project's `.agents`, `.agent`, `_agents` and `_agent` without asking. The app runs it in an empty folder with settings and an agent of its own; the contract test passed that way.
- Antigravity 1.6.4 has no tool to list or search files other than a shell.
- Claude Code (2.1.358) passed the contract test again after the app's session gained a setup limit, a no-tools mode and retries.
- The Claude adapter outlives the `claude` it runs. When that dies, the adapter answers with an ordinary error saying "process exited unexpectedly". A reached usage limit is error `-32003`.

## Not tested

- Several real `agy` processes at once since 1.6.1.
- Codex: not installed. Its `read-only` mode blocks writes; its docs describe no limit on reads.

## Sources

- https://agentclientprotocol.com/protocol/v1/overview
- https://github.com/agentclientprotocol/claude-agent-acp
- https://github.com/agentclientprotocol/codex-acp
- https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json
