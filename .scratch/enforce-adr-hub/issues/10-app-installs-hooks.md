# 10: Mac app installs the hooks

**What to build:** In `crates/adrhub-app`, write the `SessionStart` and `PreToolUse` hook entries (an HTTP POST to the server, fail-open) into `~/.claude/settings.json` without disturbing other entries, set `ADRHUB_TASK` when launching Tasks, and document the managed-settings equivalent in the README.

**Blocked by:** 05, 09

**Status:** done

Spec: user stories 16, 17.

- [x] Idempotent install; an existing user hook is kept
- [x] Port taken from the server's configuration
- [x] README section for managed settings (`/Library/Application Support/ClaudeCode/managed-settings.json`)
- [x] `ADRHUB_TASK` set when launching Tasks

## Comments

- 2026-12-18: Done with Claude Code's HTTP hooks (`type: "http"`) rather than a shell command: a failed request is a non-blocking error by default, which gives fail-open. The installer is `adrhub_mcp::claude_settings::install_hooks` (tests: `crates/adrhub-mcp/tests/claude_settings.rs`). The app calls it from `AgentServices::start`, not `start_with`, so tests never touch the real settings file. Not done: setting `ADRHUB_TASK` when launching Tasks. Tasks run with `--setting-sources ""`, so user-level hooks never fire in them; it only matters once the hooks are in managed settings. Follow-up in `adrhub-agent`'s driver.
- 2026-12-18: Follow-up done. `AgentConfig.task_env` puts `ADRHUB_TASK=<task id>` in each Task's environment; Chats get none. The app sets it to `claude_settings::TASK_ENV`. Test: `a_task_process_carries_its_id_in_the_task_env_var_and_a_chat_does_not` (adrhub-agent `tests/tasks.rs`).
