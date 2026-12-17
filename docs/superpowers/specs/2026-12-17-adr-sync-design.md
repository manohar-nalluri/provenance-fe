# ADR sync with the global DB

## Intent
An Imported repository's ADRs must match the global (backend) DB. The local copy is the ADR list stored in the saved-repositories file.

## Goals
- Sync at Import: the Project link response seeds the local ADRs (already true; covered by a test).
- Sync every 10 minutes while signed in, from the global DB.
- A Refresh button in the Main window's middle pane runs the same sync at once.

## Non-goals
- Pushing local changes to the global DB.
- Conflict resolution: the global DB wins; a sync replaces the local ADR list.
- Syncing a repository that is not imported.

## Approaches
1. Re-call `POST /projects/link` per Imported repository (chosen). It is idempotent and already returns the ADRs; no new backend endpoint.
2. A new bulk `GET` endpoint. Rejected: backend change, out of scope.
3. A background process outside the UI. Rejected: more moving parts than a GPUI timer task.

## Design
- `features/sync`: `sync_repositories(linker, repositories)` runs the Project link for each repository one after another and returns updates, a failure count and an optional session rejection. `apply_updates` replaces ADRs of repositories matched by normalized Remote URL and reports whether anything changed.
- `Root` owns one sync at a time. The timer task starts when the Main window opens and is dropped on Sign out. The Refresh button calls the same `sync_now`; a click while syncing is ignored and the button shows `Syncing…`.
- A result is discarded when the signed-in email changed while it ran, or when a sign-out happened since it started (a generation counter).
- A failed repository keeps its old ADRs. A rejected Session ends the Session like Import does. Other failures show one deduplicated notice.
- Updated lists are saved through the existing `persist` path.

## Left to the builder
Timer implementation detail and button styling, within the Theme tokens.
