Status: pending

id: Manohar-ADR-001

title: Drive Claude Code in headless stream-json mode behind a narrow Agent interface, not by scripting the terminal through tmux

Affects: crates/adrhub-agent/, crates/adrhub-app/src/features/chat/, crates/adrhub-app/src/features/conflicts/

Concepts: Agent, Conversation, Chat, Task, Question, Answer, stream-json, session resume

Problem statement: The app must run Claude Code both as a live Chat that streams into its own UI and as unattended Tasks (reconciling Conflicts before an Initial Upload) that can stop to ask Questions, wait days for Answers, and then continue. In May 2026 Anthropic announced that headless (`claude -p`) and Agent SDK usage would leave subscription limits and be billed at API rates, while interactive use would not; that change was paused on 15 June 2026 and, as of October 2026, headless usage still draws from the subscription.

Decisions taken: Run the User's installed `claude` with `-p --input-format stream-json --output-format stream-json --include-partial-messages`, one process per Conversation, with the app choosing the id up front (`--session-id`) and resuming with `--resume`. All of this sits behind one GPUI-free crate exposing start / send / events / answer / resume and a single typed event stream (text, tool activity, turn ended, Questions, state changes). Questions in a Task use `AskUserQuestion` deferred by a `PreToolUse` hook, so the process exits while waiting and is resumed when every Answer in the batch is in. The app stores each Conversation's id, working folder and permission setup, because resuming does not restore tool rules or permission mode.

Alternate decisions: Scripting the interactive TUI through tmux (send-keys, capture-pane, control mode) or a PTY crate was rejected for now: it means scraping a screen whose layout changes between versions, guessing when a turn ends and answering dialogs with keystrokes, and it is not clear it would stay outside any future billing change. Building both drivers up front was rejected as unneeded work. The Python and TypeScript Agent SDKs were rejected because the app is Rust; they spawn the same CLI anyway.

Consequences: Structured events, clean turn boundaries and a documented resume path. If headless billing does change, a terminal driver can be added behind the same interface. Saved history is deleted by Claude Code after 30 days by default, so a Task waiting longer is marked Expired. Only one Agent process may run per Conversation. The defer flow is documented but must be confirmed with a throwaway test before building on it. "Claude Code" must not appear in a feature or product name.

Superseded: none

Superseded by: none

Rules: Never drive the Agent by reading terminal screens. Never pass `--bare` (it ignores the User's own sign-in) and never read or store the User's Claude credentials. Always pass explicit settings and MCP config to a Task so a Project's own hooks and `.mcp.json` do not run.

Project: provenance-fe (.git)

Spec: docs/research/claude-agent-hosting.md
