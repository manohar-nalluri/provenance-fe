# ADR sync with the global hub (both directions)

## Intent
The Local DB (SQLite file, `adrhub-mcp`) and the hub (`provenance-be`) must hold the same ADRs. Changes flow both ways: hub to Local DB (pull) and Local DB to hub (push). A PR merge that changes an ADR's state reaches the hub within one Sync interval.

## Contract used (provenance-be `openapi.json`)
- Pull: `GET /sync?since=<synced_at>` returns `{adrs: [AdrView], synced_at}`. Without `since`, every ADR in the caller's linked Projects. The window overlaps, so upsert by ADR id.
- Push one: `PUT /projects/{project}/adrs/{adr_id}` with `AdrInput` (creates or updates).
- Push all: `POST /projects/{project}/adrs/bulk` (Initial Upload, overwrites by ADR id).
- Auth: Google ID token through `call_with_auth`, as `POST /projects/link`.

## Goals
- One **Sync cycle** that runs at Import, on Refresh, and every 10 minutes while the Main window is open.
- A cycle, per Imported repository then once for the pull:
  1. `git fetch origin` (failure tolerated; the cycle continues).
  2. Merge detection: a Local DB ADR that is `pending` and whose file is now on `origin`'s default branch is set to `Accepted` (`set_status`), which marks it unsent.
  3. Push every unsent record (`pushed_at` null) with `PUT`; on success stamp `pushed_at`.
  4. Pull with `GET /sync?since=<stored synced_at>`; upsert into the Local DB with `pushed_at` set; store the new `synced_at` per signed-in email.
- Import: link (existing), link the Project in the Local DB, full pull (no `since`). The Initial Upload gate's release triggers the bulk upload.
- Replaces the `POST /projects/link` polling of the first Sync version, which broke the rule in Sam-ADR-009.

## Non-goals
- Merging field by field. Specs and Concepts sync (only ADRs).
- Deleting ADRs on either side.
- A backend change.

## Constraints
- Push runs before pull, so an unsent local edit is not overwritten by a pull. On a simultaneous edit the local record wins. (My call; to confirm.)
- One cycle at a time; results from an earlier Session or another email are discarded (generation counter, kept from v1).
- All network and git calls run off the UI thread; none uses `unwrap`/`expect`.
- A failed repository keeps its state and shows one notice; a rejected Session ends the Session.

## Approaches
1. Pull and push through the hub's own `GET /sync` and `PUT` calls, against the Local DB (chosen). Uses the existing `pushed_at` design.
2. Keep re-linking and only refresh the JSON list. Rejected: breaks Sam-ADR-009 and cannot push.
3. Sync from the repo's ADR files only, ignoring the Local DB. Rejected: the Agent and MCP read the Local DB.

## Parts
- `adrhub-sync-client`: `pull`, `push_adr`, `bulk_upload` (+ view/input types).
- `adrhub-mcp` `LocalDb`: `unsent`, `mark_pushed`, `apply_hub_adrs`, `pending_adrs`.
- `adrhub-git`: `fetch`, `files_on_default_branch`.
- `app` `features/sync`: the cycle behind small traits (hub, local store, git) so it is testable without a network; `Root` keeps the timer, Refresh and the generation guard.
- UI: the ADR list is rebuilt from the Local DB after each cycle.

## Left to the builder
Exact module split, retry timeouts, how the default branch is found.
