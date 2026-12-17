# 05: Hook endpoints and the Blocked Path guard

**What to build:** `POST /hooks/pre-tool-use` on the server, taking Claude Code's hook JSON and denying Read, Write, Edit, MultiEdit and NotebookEdit on a Blocked Path of a Reconciled Project, with a reason naming the ADR Hub tool to use. See `../spec.md` (Hook endpoints, Path guard, Tasks).

**Blocked by:** 01

**Status:** done

Spec: user stories 7, 10, 11.

- [x] Project resolved from `cwd`; unlinked or not Reconciled → empty answer
- [x] `x-adrhub-task` header (from `ADRHUB_TASK`) → empty answer
- [x] Absolute and relative paths both matched; paths outside the repo ignored
- [x] Redirect reason per kind (decision / Spec / glossary) and per direction (read / write)
- [x] Malformed input → empty answer (never blocks by accident)

## Comments

- 2026-12-18: Done. `POST /hooks/pre-tool-use` in `src/hooks.rs`, merged into the server's router. Relative paths are read from the session's `cwd`, as Claude Code does. One redirect message per direction (read / write) naming the tools for all three kinds, since a Blocked Path does not record which kind it holds. An empty Task header (what an HTTP hook sends outside a Task) is not a Task. Tests: `tests/enforcement_hooks.rs`.
