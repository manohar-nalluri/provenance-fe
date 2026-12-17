# 01: Blocked Paths and the Reconciled mark on a Project

**What to build:** The Local DB state the hooks read: `blocked_paths[]` and `reconciled_at` on a Project, and `LocalDb::blocked_paths`, `set_blocked_paths` and `mark_reconciled` for the app. See `../spec.md` (Implementation Decisions → Project state, `LocalDb::mark_reconciled`).

**Blocked by:** none

**Status:** done

Spec: user stories 6, 19.

- [x] Blocked Path shape and matching rule (same as Affects: a path covers itself and everything under it; trailing `/` ignored)
- [x] `mark_reconciled` refuses, naming the unaccounted files, while any file under the Blocked Paths lacks an import or skip in the log
- [x] `mark_reconciled` sets `reconciled_at` once everything is accounted for
- [x] `set_blocked_paths` replaces the list (source `manual` for added entries)
- [ ] Existing `detected`/`learned` entries keep their source and reason when the app saves the list: moved to ticket 02 (nothing can create them before it)

## Comments

- 2026-12-18: Done. `LocalDb::set_blocked_paths`, `blocked_paths`, `mark_reconciled(repo_path)` (refuses with `LocalDbError::Unaccounted`) and `is_reconciled`; tests in `crates/adrhub-mcp/tests/blocked_paths.rs`, passing on the file DB and Mongo. The matching rule follows Affects, not the "trailing `/` = folder" wording the spec first had.
