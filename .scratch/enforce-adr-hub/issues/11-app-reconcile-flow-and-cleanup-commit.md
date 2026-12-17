# 11: Mac app: Reconciled mark, Blocked Paths editor and clean-up commit

**What to build:** After the reconciliation Task is Done, the app calls `mark_reconciled` and shows any unaccounted files; a Blocked Paths editor per Project; and a developer-confirmed commit that deletes the imported files and adds the ADR Hub note to `CLAUDE.md`.

**Blocked by:** 01, 02, 03, 04

**Status:** done

Spec: user stories 6, 18, 19.

- [x] Unaccounted files shown with a way to re-run reconciliation
- [x] Commit deletes only imported files; left-out files stay
- [x] `CLAUDE.md` note added or appended, never replacing existing content
- [x] Blocked Paths editor screen
- [x] Confirm button that runs the clean-up commit

## Comments

- 2026-12-18: Logic done, screens not.
  - The reconciliation goal now asks for Blocked Paths and every kind of file.
  - A Done Task calls `LocalDb::mark_reconciled` through `HubRecords::mark_reconciled`, including Tasks resumed after a restart. `Reconciliation::undecided(project)` keeps the files left undecided; an empty list means the Project is Reconciled.
  - `conflicts::imported_files(log)` and `conflicts::cleanup_commit(repo, files)` delete only the imported files, add the ADR Hub note to `CLAUDE.md` once, and commit only those paths, so the developer's other staged work is left alone.
  - Tests: `crates/adrhub-app/src/features/conflicts/tests.rs`.
  - Still to build (GPUI screens): show the undecided files with a way to re-run reconciliation; the Blocked Paths editor (backed by `LocalDb::blocked_paths` and `set_blocked_paths`); the confirm button that runs the clean-up commit.
- 2026-12-18: Screens done. The Reconciliation card replaces the mock Conflicts card in the Main window for the Selected repository.
  - `conflicts/card.rs`: the pure model (status, tone, labels, clean-up question).
  - `conflicts/card_view.rs`: the `ReconciliationCard` entity, behind the `CardBackend` seam (the app's is `AppCardBackend`).
  - The card shows the undecided files and Reconcile / Reconcile again. It re-reads every 2s while the Task runs.
  - Blocked Paths are listed with how each was found, with Remove and "Add path…". Add path opens the file picker, and paths outside the repo are refused.
  - The clean-up commit is two steps: offer, then "Delete and commit", or Cancel.
  - `LocalDbRecords::enforcement` and `set_blocked_paths` read and edit the Local DB; `AgentServices.hub` exposes it.
  - Tests: `card.rs` (7), `card_view.rs` (6), `hub.rs` (3).
