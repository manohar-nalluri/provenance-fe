# 02: Reconciliation records Blocked Paths

**What to build:** A Task-only `record_blocked_paths` tool, logged in `reconciliation_log`, and reconciliation guidance that tells the Task to detect the repo's framework and record where it keeps decisions, Specs and glossaries, with known frameworks (Matt Pocock, Spec Kit, Kiro, OpenSpec, Superpowers, BMAD) as hints.

**Blocked by:** 01

**Status:** done

Spec: user stories 1, 2, 5.

- [x] Refused without the `x-adrhub-task` header
- [x] Each path stored with source `detected` and its reason; duplicates ignored
- [x] `LocalDb::set_blocked_paths` keeps the source and reason of entries already on the list (only new paths become `manual`)
- [x] Reconciliation guidance lists the hints and says unfamiliar layouts must be detected too

## Comments

- 2026-12-18: Done. `record_blocked_paths` (Task-only; logs each new path with outcome `blocked`, which does not count as a decision about a file), `get_guide` topic `reconciliation` (and prompt `adr-reconciliation`) with the framework hints. `set_blocked_paths` keeps how existing entries were found. Tests: `tests/blocked_paths.rs`, `tests/guidance.rs`.
