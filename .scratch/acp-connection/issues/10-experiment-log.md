# 10: Log how each Conversation went

**What to build:** The local experiment log in the spec, for both Connections. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 02

**Status:** done

- [x] One entry per Conversation with the fields in the spec
- [x] Contains no message text, file paths or record contents
- [x] A failure to write it never affects the Conversation

## Comments

2026-12-28: `experiment-log.jsonl` in the app's data folder.

- `duration` is how long the Agent worked, because a Chat has no end. Waits before new tries count; waiting for the User does not.
- A Chat counts as `failed` if any of its turns failed; `error` is the latest kind.
- A Conversation that could not start at all, for example because the adapter did not download, is not in the log.
- On Headless a usage limit is logged as `agent`: Claude Code gives the reason only in words there.
