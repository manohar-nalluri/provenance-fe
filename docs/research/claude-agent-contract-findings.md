# Contract test findings: Claude Code 2.1.351

Run: 2026-12-17, `crates/adrhub-agent/tests/contract.rs` (opt-in; see its module docs), model `haiku`.
Compared against `claude-agent-hosting.md`. **Verdict: go.** The deferred-question flow works as documented, so tickets 06 and 08 can build on it.

## Confirmed as documented

- One `-p --input-format stream-json` process takes several user turns over stdin. Each turn ends with a `result` line, and a fresh `system`/`init` line is emitted at the start of **every** turn, not only the first.
- With `--include-partial-messages`, text arrives as `stream_event` → `content_block_delta` → `text_delta`. The complete `assistant` message (one per content block) follows the deltas. Tool calls appear as `tool_use` blocks in `assistant` messages, and results come back as `tool_result` blocks in `user` lines.
- `--session-id <uuid>` makes the app-chosen id the session id (`init.session_id`), and `--resume <id>` continues the history after the process has exited.
- Deferred questions: with `--permission-prompt-tool mcp__provenance__permission_prompt` configured, `AskUserQuestion` is offered. A `PreToolUse` command hook (passed through `--settings` as a JSON string) that returns `permissionDecision: "defer"` ends the run with `result.subtype: "success"`, `stop_reason: "tool_deferred"` and `deferred_tool_use: {id, name, input}`. Closing stdin then exits with code 0. `--resume <id>` with **no prompt** (stdin closed at once) fires the hook again with the **same `tool_use_id`**, and `allow` plus `updatedInput: {questions, answers}` is accepted. Claude sees `Your questions have been answered: "Q"="A"`.
- Resume does **not** restore `--tools` or `--permission-mode`: without them the default tool set and mode come back. When they are passed again, they are honoured.

## Differences from the docs, and things the docs did not cover

1. **Notice alongside Answers.** The research mentioned an optional `response` field in `updatedInput`. Claude Code 2.1.351 **ignores** it. `hookSpecificOutput.additionalContext` on the `allow` reply does reach the Agent as a system reminder, so the changed-files notice (ticket 08) uses that. Sending the notice as a prompt is not an option: per the docs, a prompt on resume makes Claude answer the prompt and skip the deferred call.
2. **Interrupt over stdin.** A stdin line `{"type":"control_request","request_id":"…","request":{"subtype":"interrupt"}}` interrupts the turn. The reply is a `control_response` (`still_queued: []`), then a `user` line `[Request interrupted by user]`, then `result` with `subtype: "error_during_execution"`, `is_error: true` and `terminal_reason: "aborted_streaming"`. The process stays alive and takes the next turn. The `init` line advertises `capabilities: ["interrupt_receipt_v1", …]`. No SIGINT is needed.
3. **Live permission prompts (ticket 04)** work with `--permission-prompt-tool stdio`. When a tool is not allowed, Claude writes `{"type":"control_request","request_id":R,"request":{"subtype":"can_use_tool","tool_name","display_name","input","description","permission_suggestions","tool_use_id"}}` and waits. The host answers with `{"type":"control_response","response":{"subtype":"success","request_id":R,"response":{"behavior":"allow","updatedInput":{…}}}}` or `{"behavior":"deny","message":"…"}`. A deny shows up as an `is_error` `tool_result` carrying the message, and the turn ends normally. No `initialize` handshake was needed.
4. **Hook events in the stream.** On a resumed run, a line with a top-level `attachment` object (`hookEvent: "PreToolUse"`, the hook's `stdout`) can come **before** `init`. Parsers must not assume that `init` is first.
5. **MCP probe.** Claude Code first sends `server/discover`. Answering it with JSON-RPC "method not found" is fine, and it falls back to `initialize`. The permission prompt tool is not listed among the Agent's tools, but the ADR tools are (`mcp__provenance__*`).
6. **`--setting-sources ""`** together with explicit `--settings`/`--strict-mcp-config --mcp-config` works with the subscription sign-in. The User's own hooks and settings did not run.
7. **Installation checks.** `claude --version` prints `2.1.351 (Claude Code)`. `claude auth status --json` prints an object whose `loggedIn` boolean is all the app reads (the object also holds account details, which the app must not store or log).
8. Other line types seen that the app ignores: `system`/`status`, `system`/`thinking_tokens`, `rate_limit_event`.

## Fixtures recorded

In `crates/adrhub-agent/tests/fixtures/`, sanitised: paths become `/project` and `/tmp`, the home directory becomes `/Users/user`, session ids become `00000000-0000-4000-8000-000000000001`, signatures are blanked, and the init line is trimmed. Files: `chat_turn`, `chat_interrupted_turn`, `chat_permission_request` / `chat_permission_allowed`, `chat_permission_request_2` / `chat_permission_denied`, `task_deferred_question`, `task_resumed_with_answers`.
