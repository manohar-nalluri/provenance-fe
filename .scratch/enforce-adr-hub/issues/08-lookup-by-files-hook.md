# 08: Lookup by Files as a hook

**What to build:** The `pre-tool-use` endpoint, for Write/Edit/MultiEdit/NotebookEdit on a file not on the Blocked Paths, finds the Default Results covering it and denies once with those whose ADR IDs are not in the transcript since its last compaction boundary. See ADR 0014.

**Blocked by:** 05

**Status:** done

Spec: user stories 12, 13.

- [x] Check first whether the targeted Claude Code supports `additionalContext` on `PreToolUse`; if so, add context instead of denying
- [x] No governing records → allow
- [x] All IDs in the transcript → allow; some missing → deny with only the missing ones rendered
- [x] IDs seen only before a compaction boundary count as missing
- [x] Unreadable transcript → treat every record as missing

## Comments

- 2026-12-18: Done. Claude Code does support `additionalContext` on `PreToolUse`, but shows it next to the tool result, after the edit ran, so the hook denies once instead (ADR 0014 updated). The deny carries the missing records in full (as `get_adr` renders them). Tests: `tests/lookup_by_files_hook.rs`.
