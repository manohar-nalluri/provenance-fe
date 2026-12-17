# ADR Hub is enforced by Claude Code hooks, on top of the instructions

Amends ADR 0001. Every developer who works Spec first on a Project must keep its Decision Records, Specs and Concept Glossary in ADR Hub. Telling the Agent so (the server's instructions, its guides, a note in the repo's `CLAUDE.md`, and a `SessionStart` hook that repeats the rule at the start of each session and after compaction) is the soft layer: it works when the Agent listens. Claude Code hooks are the hard layer. Claude Code runs them, not the model, so the Agent cannot skip them. A `PreToolUse` hook denies any Read, Write, Edit, MultiEdit, NotebookEdit or Bash call that touches a Blocked Path, and the reason it gives names the ADR Hub tool to use instead (`get_adr`, `get_adrs_by_concept`, `get_spec`, `get_concepts`, `create_adr`, `create_spec`, `create_concept`). A blocked attempt therefore steers the Agent to the server, the same way the soft layer does.

The hooks are served by the running ADR Hub server at `/hooks/<event>` on `127.0.0.1`. The Mac app installs them once, in the user's `~/.claude/settings.json`; an organisation can put the same entries in Claude Code's managed settings so developers cannot remove them. A hook does nothing in a repo that is not a Reconciled Project (ADR 0013), and nothing inside the app's own Tasks. If the server is not running, the hook fails open: the ADR Hub tools are unavailable then too, so blocking would only stop all work.

Other Agents (Cursor) get only the soft layer.

## Considered Options

- **Instructions only** (server instructions and `CLAUDE.md`): rejected; a skill or a long session can override them, and nothing stops a write to `docs/adr/`.
- **Hooks in each repo's `.claude/settings.json`**: rejected; it writes to every repo and every teammate's clone, and a developer edits it as easily as the user settings.
- **A separate hook binary that reads the Local DB**: rejected; it would duplicate Project resolution and need its own DB access, which the running server already has.
- **Fail closed when the server is down**: rejected; with the tools gone too, the Agent could do nothing at all.
