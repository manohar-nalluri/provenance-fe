Status: pending

id: Sam-ADR-012

title: Imported repositories sync ADRs both ways with the hub through GET /sync and PUT, at import, on Refresh and every 10 minutes

Affects: crates/adrhub-app/src/app.rs, crates/adrhub-app/src/features/sync/, crates/adrhub-app/src/features/home/mod.rs, crates/adrhub-sync-client/, crates/adrhub-mcp/src/reconciliation.rs, crates/adrhub-git/

Concepts: Imported repository, Project link, Sync, Refresh, Sync interval, Main window

Problem statement: ADRs of an Imported repository are copied once, at Import. The Local DB and the hub drift apart, and a merged PR never reaches the hub. The first version of Sync re-called the Project link, which Sam-ADR-009 forbids, and updated only the saved list, not the Local DB.

Decisions taken: A Sync cycle runs at Import, on Refresh and every 10 minutes. Per Imported repository it runs `git fetch`, marks a `pending` ADR `Accepted` when its file is on the default branch of origin, pushes every unsent Local DB record with `PUT /projects/{project}/adrs/{adr_id}` and stamps `pushed_at`. Then it pulls with `GET /sync?since=<synced_at>`, upserts the records into the Local DB with `pushed_at` set and stores the new `synced_at` per signed-in email. Push runs before pull, so a local unsent edit wins. The Initial Upload gate's release triggers `POST /projects/{project}/adrs/bulk`. One cycle runs at a time; a result from an earlier Session or another email is discarded; a rejected Session ends the Session; a failed repository keeps its state and shows one notice.

Alternate decisions: Re-calling `POST /projects/link` was rejected because Sam-ADR-009 forbids it and it cannot push. Syncing from the repo's ADR files only was rejected because the Agent and MCP server read the Local DB.

Consequences: Sync now writes to the Local DB, so `adrhub-mcp` gets write paths for pulled records. The app runs `git fetch` every 10 minutes per repository. Specs and Concepts are not synced yet. A simultaneous edit resolves to the local record.

Superseded: none

Superseded by: none

Rules: Sync never calls `POST /projects/link` for an Imported repository. Sync never adds or removes Imported repositories. Sync calls and git commands run off the UI thread. A Sync result from a previous Session is discarded.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-adr-sync-design.md
