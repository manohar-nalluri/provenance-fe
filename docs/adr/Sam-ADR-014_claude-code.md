Status: pending

id: Sam-ADR-014

title: Sync conflicts: a hub ADR that overrides a local ADR is resolved by the Agent first, otherwise the User chooses Theirs or Superseded

Affects: crates/adrhub-mcp/src/conflict.rs, crates/adrhub-mcp/src/reconciliation.rs, crates/adrhub-mcp/src/store.rs, crates/adrhub-mcp/src/db/schema.sql, crates/adrhub-sync-client/src/sync.rs, crates/adrhub-app/src/features/sync/, crates/adrhub-app/src/features/conflicts/, crates/adrhub-app/src/features/home/, crates/adrhub-mcp/src/seed_local.rs, crates/adrhub-mcp/src/bin/seed_local.rs

Concepts: Sync, Refresh, Conflict, Theirs, Superseded choice, Main window

Problem statement: Sync replaced the local ADRs with the global DB's ADRs and the global DB always won, so a pull could overwrite an unsent local ADR. The Conflicts card and tab showed only Mock data, and the User had no way to decide.

Decisions taken: After each pull, in the app and before `apply_hub_adrs` writes, every hub ADR is compared with the local ADR. A Conflict is the same ADR id with different content, or different ADRs whose Affects overlap and whose Rules contradict. The Agent (a headless Task, as in reconciliation) tries first; a resolved Conflict is applied and logged with the Agent's reason. An unresolved Conflict is stored in the Local DB `conflicts` table and shown in the Conflicts card and tab. The User chooses Theirs (the hub ADR is kept, the local one is not applied) or Superseded choice (the local ADR is kept as a new ADR that supersedes the hub's). Records are never edited or deleted (Sam-ADR-004). A resolved pair is not flagged again unless the hub ADR changes. Specs and Concepts sync pull-only through the existing `GET /sync` call (`specs`, `concepts`), upserted into the Local DB, and the hub wins; they never conflict. The hub already serves them on `provenance-be` `develop`, so the only backend change is a seed binary in `provenance-be` that fills the Docker Mongo with mock ADRs, specs and concepts, including ADRs built to conflict with the local mock ADRs.

Alternate decisions: Detection on the server in `GET /sync` was rejected because it cannot see unsent local data and changes the contract. Asking the User about every Conflict was rejected because it ignores Agent-first. Conflict handling for specs and concepts was rejected: a pull overwrites the local copy.

Consequences: The Glossary's Sync entry line "The global DB wins" no longer holds for an ADR that has a Conflict. That line is a Glossary entry, not an ADR, so no ADR is superseded. Pulled specs and concepts overwrite local edits. The Agent can misjudge a Conflict; the logged reason lets the User see why.

Superseded: none

Superseded by: none

Rules: A pull never overwrites an unsent local ADR. A Conflict is resolved by the Agent or by the User's choice of Theirs or Superseded choice. Records are never edited.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-18-sync-conflicts-design.md
