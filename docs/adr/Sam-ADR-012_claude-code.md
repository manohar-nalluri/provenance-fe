Status: pending

id: Sam-ADR-012

title: Imported repositories sync their ADRs from the global DB at import, every 10 minutes and on Refresh

Affects: crates/adrhub-app/src/app.rs, crates/adrhub-app/src/features/sync/, crates/adrhub-app/src/features/home/mod.rs

Concepts: Imported repository, Project link, Sync, Refresh, Sync interval, Main window

Problem statement: The ADRs of an Imported repository are copied once, at Import. They go stale when the global DB changes, and the User has no way to update them.

Decisions taken: A Sync re-runs the Project link for each Imported repository and replaces its ADRs, project id and identifier with the response; the global DB wins. It runs at Import (the Project link itself), every 10 minutes while the Main window is open, and when the User clicks Refresh. One Sync runs at a time. A repository that fails keeps its old ADRs. A rejected Session ends the Session. A result for a different signed-in email, or from an earlier Session, is discarded.

Alternate decisions: A new bulk endpoint was rejected because it needs a backend change. Merging local and global ADRs was rejected because the app cannot edit ADRs locally, so there is nothing to merge.

Consequences: One backend call per Imported repository every 10 minutes. Local ADR edits, if ever added, need a new ADR for conflict handling.

Superseded: none

Superseded by: none

Rules: A Sync result from a previous Session is discarded. Sync never adds or removes Imported repositories. Sync calls run off the UI thread.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-adr-sync-design.md
