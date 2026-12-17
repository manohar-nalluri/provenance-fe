# Hosting Claude Code from a native Rust (GPUI) app

Research date: 2026-12-17. Local versions seen on the dev machine: Claude Code `2.1.351`, tmux `3.7b`.
Labels: **[Doc]** = stated in a primary source (URL given). **[Inferred]** = my reading or design suggestion, not stated anywhere.

## TL;DR

- **Use `claude -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages`**, not the TUI. It is the documented way to drive Claude Code from a language other than Python or TypeScript, and it gives you typed JSON events, token deltas, a `result` event at the end of each turn, a `session_id`, and multiple user turns over stdin from one process. [Doc] https://code.claude.com/docs/en/agent-sdk/overview , https://code.claude.com/docs/en/headless
- **Unattended questions that wait hours or days**: use a `PreToolUse` hook that returns `permissionDecision: "defer"` for `AskUserQuestion`. The run ends with `stop_reason: "tool_deferred"` and a `deferred_tool_use` payload. Later you run `claude -p --resume <id>`, and the hook returns `allow` with the answers in `updatedInput`. "There is no timeout or retry limit." [Doc] https://code.claude.com/docs/en/hooks#defer-a-tool-call-for-later
- **Sessions** are JSONL files under `~/.claude/projects/<encoded-cwd>/<session-id>.jsonl`. They can be resumed by ID across process restarts and from any directory on the same machine, and they are deleted after 30 days by default. [Doc] https://code.claude.com/docs/en/sessions#where-transcripts-are-stored
- **No official Rust SDK.** The official Agent SDKs are Python and TypeScript only, and both run the Claude Code binary as a subprocess. Several community Rust crates exist; none is verified as Anthropic's. [Doc] https://code.claude.com/docs/en/agent-sdk/overview ; crates.io search (see §4)
- **Auth constraint**: a distributed app must not offer claude.ai login itself, or route requests through users' subscriptions. Spawning the *unmodified* `claude` binary that the end user signed into themselves is explicitly allowed. [Doc] https://code.claude.com/docs/en/legal-and-compliance
- **Driving the TUI through tmux** works for "show me the terminal". It is a poor fit for a chat UI: you have to scrape the screen, guess when a turn ends, and answer questions by sending keystrokes. A middle ground for detach/reattach is Claude Code's own background sessions (`claude --bg`, `claude attach`, `claude agents --json`). [Doc + Inferred] §5

---

## 1. Non-interactive bidirectional mode (`-p` + stream-json)

### Flags [Doc] https://code.claude.com/docs/en/cli-reference
| Flag | Documented behaviour |
|---|---|
| `-p`, `--print` | "Print response without interactive mode." |
| `--input-format` | "Specify input format for print mode (options: `text`, `stream-json`)". Example: `claude -p --input-format stream-json --output-format stream-json --verbose` |
| `--output-format` | `text`, `json`, `stream-json` |
| `--include-partial-messages` | "Include partial streaming events in output. Requires `--print` and `--output-format stream-json`" |
| `--verbose` | Used in every stream-json example. The headless page says to stream tokens with "`--output-format stream-json` with `--verbose` and `--include-partial-messages`" (https://code.claude.com/docs/en/headless#stream-responses) |
| `--replay-user-messages` | "Re-emit user messages from stdin back on stdout for acknowledgment. Requires `--input-format stream-json` and `--output-format stream-json`" |
| `--include-hook-events` | Includes hook lifecycle events in the stream |
| `--forward-subagent-text` | Emits subagent text and thinking blocks with `parent_tool_use_id` set |
| `--max-turns` | "With `--input-format stream-json`, a message still queued when the limit ends a turn stays queued and starts a new turn with its own limit" |
| `--bare` | Skips auto-discovery of hooks, skills, MCP, and CLAUDE.md. "recommended mode for scripted and SDK calls that don't need hooks, and will become the default for `-p` in a future release". **Hooks don't run in bare mode, even when passed with `--settings`.** Bare mode also ignores the subscription login and needs `ANTHROPIC_API_KEY` (https://code.claude.com/docs/en/headless#start-faster-with-bare-mode) |

### Input schema: one JSON object per line on stdin
**[Doc]** The documented shape is `SDKUserMessage` (https://code.claude.com/docs/en/agent-sdk/typescript#sdkusermessage):
```jsonc
{"type":"user","message":{"role":"user","content":"Explain X"},"parent_tool_use_id":null}
// optional: "uuid", "session_id", "priority": "now"|"next"|"later", "shouldQuery": false,
//           "client_composed": true, "origin": {"kind":"human"}
```
`content` can be an array of content blocks, including base64 images (https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode).
- `priority`: `next` (the default) means "Claude reads the message in the same turn, as soon as the tool calls it is running finish". `later` waits for the turn to end. `now` interrupts the turn, or moves running work to the background when `origin.kind` is `human`. [Doc] same URL
- `shouldQuery: false` appends the message without starting a turn. [Doc]
- **[Inferred]** The SDK reference is written for the TS SDK. The headless page and the CLI flag table point to the same message objects for raw `--input-format stream-json`. The Python example on the user-input page yields the same dict shape without `parent_tool_use_id`.

### Multiple turns over one process: yes
- [Doc] "Streaming input keeps an Agent SDK session open so your application can send it more than one message while it runs." Each response ends with a `result` message. (https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode)
- [Doc] For raw CLI use, the `--max-turns` note above describes queued stdin messages starting new turns. The headless page describes the run ending once "stdin has closed". Closing stdout as well can kill background work. (https://code.claude.com/docs/en/headless#background-tasks-at-exit)
- [Doc] Use the `result` message to detect when a turn has ended. "Find each `result` message by `type`, because a message such as a task notification can follow a result and start another turn." (https://code.claude.com/docs/en/headless#stream-responses)
- [Doc] To match results to the messages that caused them, set `uuid` on sent messages and read `user_message_uuids` on the result. (streaming-vs-single-mode)

### Output events [Doc]
- `system`/`init` comes first. It carries `session_id`, model, tools, `mcp_servers`, `plugins`, and an optional `capabilities` array (e.g. `interrupt_receipt_v1`) for feature detection. (https://code.claude.com/docs/en/headless#read-session-metadata)
- `assistant` messages arrive one per completed content block (text or tool_use), and share `message.id`. `user` messages carry tool_results. `result` has `subtype` (`success`, `error_during_execution`, `error_max_turns`, …), `result`, `session_id`, `total_cost_usd`, usage, and `permission_denials`. `system`/`api_retry` reports retries, and `system`/`compact_boundary` reports compaction. (https://code.claude.com/docs/en/agent-sdk/streaming-output , https://code.claude.com/docs/en/headless#handle-api-retries)
- **Token-level streaming: yes.** With `--include-partial-messages`, `stream_event` lines wrap raw Messages API events: `message_start`, `content_block_start`, `content_block_delta` (`text_delta` / `input_json_delta`), `content_block_stop`, `message_delta`, `message_stop`. Documented order: deltas → the complete `assistant` block → `content_block_stop`. Subagent token deltas are **not** forwarded. (https://code.claude.com/docs/en/agent-sdk/streaming-output)
  ```bash
  claude -p "Write a poem" --output-format stream-json --verbose --include-partial-messages | \
    jq -rj 'select(.type == "stream_event" and .event.delta.type? == "text_delta") | .event.delta.text'
  ```
- If a stream is cut off, you still get `message_stop` (v2.1.290+). (streaming-output)
- Signals: SIGTERM exits with code 143 and leaves the turn unfinished. "To end the turn instead, send SIGINT, or call the Agent SDK's `interrupt()`." (https://code.claude.com/docs/en/headless#stop-a-run-with-sigterm)

### The SDK control channel (permission callbacks over stdio)
- [Doc] The SDK's `canUseTool` is carried as a `control_request` envelope with a `request_id`, and answered with a `control_response`. "permission prompts don't time out." (https://code.claude.com/docs/en/agent-sdk/typescript#canusetool)
- **[Inferred / gap]** I found no page that specifies this envelope's wire format, including the request subtypes and the `initialize` handshake. A Rust host that speaks it directly would be reimplementing an undocumented protocol, as the community Rust crates do. For a documented path from Rust, use `--permission-prompt-tool` (MCP) and/or hooks (§3).

## 2. Session identity and resume

| Flag | [Doc] https://code.claude.com/docs/en/cli-reference |
|---|---|
| `--session-id <uuid>` | "Use a specific session ID for the conversation (must be a valid UUID)". This lets the app choose the ID up front. |
| `--resume`, `-r <id\|name\|path.jsonl>` | Resumes by ID, name, or absolute transcript path. Searches the current project and its worktrees, "then every other project on this machine" (v2.1.223+). |
| `--continue`, `-c` | Most recent session in the current directory. Interactive `-c` **skips** sessions created by `-p` or the SDK. `claude -p --continue` includes them. |
| `--fork-session` | "When resuming, create a new session ID instead of reusing the original" |
| `--no-session-persistence` | Print mode only. Nothing is written to disk. |
| `--name`, `-n` | Display name. Resumable with `--resume <name>`. |

- **Storage** [Doc]: `~/.claude/projects/<project>/<session-id>.jsonl`. `<project>` is the cwd with non-alphanumeric characters replaced by `-`; names over 200 characters are truncated and a hash is appended. Retention is 30 days by default (`cleanupPeriodDays`). `CLAUDE_CONFIG_DIR` moves the storage, and `CLAUDE_CODE_PROJECT_DIR_NAME` pins the project folder name. "The entry format is internal to Claude Code and changes between versions." **Do not parse the JSONL as an API.** (https://code.claude.com/docs/en/sessions#where-transcripts-are-stored)
- **Across process restarts**: yes. Resuming is listed as the way to "Restart your process. You captured the ID before shutdown and want to restore the conversation." (https://code.claude.com/docs/en/agent-sdk/sessions)
- **Between `-p` and interactive**: `-p` and SDK sessions don't appear in the interactive picker or in interactive `--continue`, but "You can still resume one by passing its session ID to `claude --resume <session-id>`." (https://code.claude.com/docs/en/sessions#loop--p-agent-sdk-and-background-sessions) **[Inferred]** The reverse direction, `claude -p --resume <id-of-interactive-session>`, works because resume is keyed only by ID/path. That page shows `claude -p --resume <session-id>` against an "existing session".
- **What resume does not restore** [Doc]: `--mcp-config`, `--plugin-dir`, `--add-dir`, `--settings`, `--allowedTools`/`--tools`/`--disallowedTools`. Pass them again. With `-p`, the permission mode is **not** restored (except plan mode, under conditions). (https://code.claude.com/docs/en/sessions#flags-to-pass-again-when-you-resume)
- **Concurrency** [Doc]: "If you resume the same session in two terminals or two `claude -p` runs at the same time, both write to one transcript… messages from one of them can be missing." **Host rule: at most one live process per session ID.**
- Interrupted turns stay as they were on resume unless `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1` is set. [Doc] https://code.claude.com/docs/en/headless#stop-a-run-with-sigterm
- Cross-machine: copy the `.jsonl`, or use the SDK `SessionStore` adapter (TS/Python only). [Doc] https://code.claude.com/docs/en/agent-sdk/sessions#resume-across-hosts

## 3. How Claude asks the user questions, and how a host answers later

### AskUserQuestion
- Input [Doc] (https://code.claude.com/docs/en/agent-sdk/user-input#question-format): `{"questions":[{"question","header"(≤12 chars),"options":[{"label","description"}] (2–4),"multiSelect"}]}`, with 1–4 questions per call. **Not available in subagents.**
- Answer [Doc]: allow the call with `updatedInput = {"questions": <original>, "answers": {"<question text>": "<label>" | ["a","b"] | "free text"}}`, plus an optional `response` for a free-form reply that isn't tied to one question.
- In `-p` [Doc]: "A `-p` run offers `AskUserQuestion` only when it has a permission host, such as an MCP tool you pass with `--permission-prompt-tool`." With `--permission-prompts none`, `AskUserQuestion` is removed, and `dontAsk` mode denies it. (https://code.claude.com/docs/en/hooks#defer-a-tool-call-for-later , https://code.claude.com/docs/en/headless#turn-off-permission-prompts-in-unattended-runs)
- Interactive-only timeout: the `askUserQuestionTimeout` setting (`60s`/`5m`/`10m`) auto-continues an unanswered **TUI** dialog. By default questions "stay open until you answer them". (https://code.claude.com/docs/en/tools-reference#askuserquestion-tool-behavior)

### Mechanisms compared
| Mechanism | Waits how long | Process must stay alive? | Available from Rust |
|---|---|---|---|
| SDK `canUseTool` callback | "can stay pending indefinitely" [Doc, user-input] | Yes | Only via the undocumented control protocol, or a community crate |
| `--permission-prompt-tool mcp__srv__tool` | The tool's reply is the decision. Return one text block `{"behavior":"allow","updatedInput":{…}}` or `{"behavior":"deny","message":"…"}` [Doc] https://code.claude.com/docs/en/errors#permission-prompt-tool-returned-an-invalid-result | Yes | Yes: the Rust app (or a helper) is an MCP server. **[Gap]** Whether an MCP tool-call timeout caps how long it can block was not confirmed. The errors page lists an "MCP tool … timed out after Ns" error. |
| `PreToolUse` hook → `"defer"` | **"There is no timeout or retry limit."** The session stays until the retention sweep (30 days default) [Doc] https://code.claude.com/docs/en/hooks#defer-a-tool-call-for-later | **No**: the process exits and you resume later | Yes: a command hook (any executable), passed with `--settings` (not in `--bare`) |
| `PermissionRequest` hook | Returns `decision.behavior` allow/deny with `updatedInput`. "`AskUserQuestion` and `ExitPlanMode` need this field." [Doc] https://code.claude.com/docs/en/hooks#permissionrequest-decision-control | Yes. Command hooks default to a **600 s** timeout [Doc, hooks] | Yes |
| `Notification` hook | Informational only. In SDK sessions it fires `permission_prompt` after about 6 s of waiting [Doc] https://code.claude.com/docs/en/agent-sdk/hooks#forward-notifications-to-slack | — | Yes |
| `Stop` hook | Fires "When Claude finishes responding". Can block stopping (`decision:"block"`) [Doc, hooks] | — | Yes |

### Documented defer round trip [Doc] https://code.claude.com/docs/en/hooks#defer-a-tool-call-for-later
1. Claude calls `AskUserQuestion` and `PreToolUse` fires.
2. The hook returns `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"defer"}}`. The turn ends with
   ```json
   {"type":"result","subtype":"success","stop_reason":"tool_deferred","session_id":"abc123",
    "deferred_tool_use":{"id":"toolu_01abc","name":"AskUserQuestion","input":{"questions":[…]}}}
   ```
3. The host stores the question and shows it in its UI. The process can exit.
4. Later: `claude -p --resume <session-id>` **with the same permission host** (and the same `--permission-mode` and other flags). The same tool call fires `PreToolUse` again.
5. The hook returns `permissionDecision:"allow"` with `updatedInput` containing the answers. The tool runs and Claude continues.
- If no answer is ready yet, the hook can defer again. Resume **without a prompt**: if you send one, Claude answers it without running the call. [Doc]
- At most one call stays deferred per response, and others are refused and retried (v2.1.349+). `stop_reason:"tool_deferred_unavailable"` means the tool is missing on resume. [Doc]
- `"defer"` in an *interactive* session falls back to the normal prompt. It is meant for `-p`. [Doc]
- Decision precedence across multiple hooks: deny > defer > ask > allow. [Doc] https://code.claude.com/docs/en/agent-sdk/hooks#outputs
- **[Inferred design]** The hook is a small executable, possibly the app binary run in a `hook` subcommand mode. It reads stdin JSON (`session_id`, `tool_use_id`, `tool_input`) and checks the app's store (SQLite or a file keyed by `tool_use_id`): no answer yet → `defer`, answer present → `allow` with `updatedInput`. This also covers permission prompts for other tools. Because a separate MCP permission host is still required for `AskUserQuestion` to exist in `-p`, a minimal MCP server is needed (it can deny everything, or relay to the UI).

## 4. Claude Agent SDK and Rust

- [Doc] Languages: "programmable in Python and TypeScript". The SDK is "A library that runs the Claude Code binary". "To drive the same agent loop from a language other than Python or TypeScript, run the CLI as a subprocess with the `-p` flag." (https://code.claude.com/docs/en/agent-sdk/overview)
- [Doc] Both SDKs bundle a native Claude Code binary pinned to the SDK version. "Patch releases can include breaking changes." (https://code.claude.com/docs/en/agent-sdk/hosting#runtime-dependencies)
- [Doc] Streaming input: TS uses an async generator of `SDKUserMessage`; Python uses `ClaudeSDKClient.query()`. `interrupt()` is available in both. Session options are `resume`, `continue`, `forkSession`, `persistSession:false` (TS), and `listSessions()`/`getSessionMessages()`. (https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode , https://code.claude.com/docs/en/agent-sdk/sessions)
- **Rust**: no Anthropic Rust SDK appears in the docs. A crates.io search (2026-12-17) returned community crates that wrap the CLI, e.g. `claude-agent-sdk-rs` (tyrchen, ~40k downloads), `claude-code-agent-sdk` (soddygo), and `claude-code-sdk-rust`. The crate named `claude-agent-sdk` lists `github.com/anthropics/claude-agent-sdk-rust` as its repository, but that URL returns **404** and the crate owner is an individual (`dhuseby`), so **treat it as unofficial**. These crates reimplement the undocumented control protocol, and Claude Code versions may break them. [Inferred]
- Possible bridge [Inferred]: ship a small Node/Python sidecar that uses the official SDK and speaks JSON to the Rust app. You get `canUseTool` and `SessionStore`, at the cost of bundling a runtime.

### Licensing and auth [Doc] https://code.claude.com/docs/en/legal-and-compliance
- "Anthropic does not permit third-party developers to offer Claude.ai login into their own applications, or to route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users… may not collect, store, or intermediate Claude.ai credentials or session tokens."
- "Nor does it prevent an end user from signing in to the unmodified Claude Code binary with their own Claude subscription."
- Running Claude Code inside products: "The Claude Code binary must not be modified… may not remove, disable, or restrict any authentication method". "Each end user must authenticate with their own Anthropic API key, Claude subscription plan credentials, or 3P inference provider credential." Commercial Terms apply.
- Agent SDK: "Unless previously approved, Anthropic does not allow third party developers to offer claude.ai login or rate limits for their products, including agents built on the Claude Agent SDK." (https://code.claude.com/docs/en/agent-sdk/overview)
- Branding: you may say your product "runs Claude Code" in plain text. You may not use "Claude Code" as part of your product or feature name. (legal page)
- **[Inferred]** For an app that spawns the user's own installed `claude`, which the user logged into themselves, the documented allowance appears to cover it. Do not read, copy, or forward the OAuth token, and do not use `--bare` (bare mode ignores the subscription login). Confirm with Anthropic before distributing commercially.

## 5. Driving the interactive TUI instead

### Tools (facts)
- **tmux** (`man tmux`, 3.7b): `send-keys -l` sends literal UTF-8, and `-H` takes hex. `capture-pane -p` prints to stdout; `-e` keeps escape sequences; `-J` joins wrapped lines; `-S -`/`-E` select history. `-F` adds line flags including 'P' (prompt) and 'O' (output) marks. `pipe-pane -O` sends pane output to a command. The `monitor-silence` option and `alert-silence` hook catch silence. The `pane-exited` hook, `remain-on-exit`, and `wait-for` channels are also available. https://man7.org/linux/man-pages/man1/tmux.1.html
- **tmux control mode** (https://github.com/tmux/tmux/wiki/Control-Mode): `-CC` "is intended for applications" (iTerm2 uses it). Commands answer in `%begin`/`%end`/`%error` blocks. Pane bytes arrive as `%output %<pane-id> <octal-escaped bytes>`, which "may contain escape sequences". Flow control uses `pause-after`, `%extended-output`, and `%pause`/`%continue`. The tmux server keeps sessions alive when clients detach.
- **Rust crates (docs.rs)**: `portable-pty` 0.9.0 is a "cross platform API for working with the psuedo terminal (pty)", part of wezterm (https://docs.rs/portable-pty). `vt100` 0.18.1 "parses a terminal byte stream and provides an in-memory representation of the rendered contents", intended for hosts "such as screen or tmux" (https://docs.rs/vt100). `alacritty_terminal` 0.26.0 provides `Term`/`Grid`/`tty`/`event_loop` and re-exports `vte` (https://docs.rs/alacritty_terminal).
- **Zellij**: `action write-chars`, `dump-screen --full [--ansi]`, `watch-pane` notifications, `detach`, and session resurrection. There is no streaming subscription for pane output. https://zellij.dev/documentation/cli-actions.html
- **Claude Code's own detach/reattach** [Doc] https://code.claude.com/docs/en/agent-view: `claude --bg "<prompt>"` (the prompt is positional; `--bg` is rejected with `-p`). "A separate supervisor process runs them, so you can close… your shell." Commands: `claude attach|logs|stop|respawn <id>`. "`claude agents --json` is the supported way to read session state from outside Claude Code", with fields `state` (working/blocked/done/failed/stopped), `status`, `waitingFor`, `sessionId`. The page documents no programmatic send-prompt API; `claude --resume <id> --bg "<prompt>"` starts a new turn. Files under `~/.claude/jobs/` are "not a stable interface". Note the 2026 `-p --resume` caveat: when a session is still running in the background, a `-p --resume` typed at a terminal attaches instead, but piped I/O or `--output-format` makes it exit 1. (https://code.claude.com/docs/en/sessions#resume-a-running-background-session)

### Pros and cons [Inferred unless marked]
| | TUI via tmux/PTY | `-p` stream-json |
|---|---|---|
| Output | ANSI screen; you re-parse a redrawn UI (spinners, boxes, wrapping), and the layout changes between versions | Typed JSON; schema documented in the SDK reference |
| Token streaming | Visual only | `stream_event` deltas [Doc] |
| Turn end | Heuristics (silence, prompt glyph, tmux 'P' line flag), or a `Stop` hook writing a marker file | `result` event [Doc] |
| Questions | Detect the dialog on screen and send arrow/Enter keys | `AskUserQuestion` input JSON, `defer`/`canUseTool`/permission tool [Doc] |
| Survive app quit | tmux server or `claude --bg` supervisor keeps it alive [Doc] | The process dies with the app, but `--resume <id>` restores the conversation. Deferred questions survive indefinitely [Doc] |
| User can "drop into the terminal" | Yes | Yes: `claude --resume <id>` opens the same session interactively [Doc] |
| Fragility | High: depends on the screen layout | Low/medium: depends on documented JSON, plus version-gated fields |

**Recommendation [Inferred]**: build both (a) the chat UI and (b) unattended ADR conflict runs on `-p` stream-json, with an app-chosen `--session-id`. For (b), use a `PreToolUse` defer hook plus an MCP permission host, and keep one process per session ID. Keep tmux, or `claude attach` for `--bg` sessions, only as an optional "open in terminal" escape hatch, via `claude --resume <id>`.

## 6. Permissions for unattended runs [Doc]
- `--permission-mode`: `default` (alias `manual`), `acceptEdits`, `plan`, `auto`, `dontAsk`, `bypassPermissions`. `-p` runs start in Manual when nothing sets a mode (v2.1.302+). In Manual `-p`, a call needing approval "is denied unless something approves it, such as a `PermissionRequest` hook or a `--permission-prompt-tool`." (https://code.claude.com/docs/en/cli-reference , https://code.claude.com/docs/en/headless#auto-approve-tools)
- `dontAsk` denies anything that would prompt, including `AskUserQuestion` even if allow-listed. `auto` uses a classifier. `acceptEdits` auto-approves file writes and `mkdir`/`touch`/`mv`/`cp`. (headless)
- `--allowedTools "Read,Edit,Bash(git commit *)"` uses rule syntax, where the space before `*` matters. `--disallowedTools` holds deny rules; a bare name removes the tool. `--tools` restricts the set of built-in tools. (cli-reference, headless)
- `--dangerously-skip-permissions` is equivalent to `--permission-mode bypassPermissions`. Some "actions no mode auto-approves" still apply, and deny rules still apply. (cli-reference, https://code.claude.com/docs/en/agent-sdk/permissions#how-permissions-are-evaluated)
- `--permission-prompts none` (v2.1.259+): do not wait on the host; deny instead. It also **removes `AskUserQuestion`**, so don't use it for runs that should ask. The persistent equivalent is the `permissions.denyInsteadOfPrompting` setting. (headless)
- Evaluation order: hooks → deny rules → ask rules → mode → allow rules → `canUseTool`/prompt tool. (agent-sdk/permissions)
- Security note: without `--bare`, `-p` runs the project's `.claude/settings.json` hooks and `.mcp.json` servers "even in a folder you've never trusted". (headless) For the merge-conflict runs, prefer an explicit `--settings`/`--mcp-config`.
- Permission mode isn't restored on `-p --resume`, so pass it again. (sessions)

## Open questions / not verified
1. The exact `control_request`/`control_response` wire schema for raw-CLI `canUseTool`. It is referenced in the docs but not specified.
2. Whether an MCP tool-call timeout limits how long a `--permission-prompt-tool` call may block.
3. I did not run anything locally. All behaviour above is from the docs for current versions, and the local CLI is 2.1.351. Many features are version-gated (e.g. defer-multiple v2.1.349, `--permission-prompts` v2.1.259), so check `claude --version` at startup and the `system/init` `capabilities`.
