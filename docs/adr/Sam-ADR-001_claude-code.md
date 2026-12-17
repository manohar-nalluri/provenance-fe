Status: pending

id: Sam-ADR-001

title: Cargo workspace with one app process and feature folders in the app crate

Affects: Cargo.toml, crates/, crates/adrhub-app/src/features/, .gitignore

Concepts: Cargo workspace, crate per boundary, feature folders, one process in the menu bar

Problem statement: The Mac app needs a layout where the ADR domain types are shared by the app and the Sync API, logic can be tested without GPUI, and syncing keeps running after the window closes.

Decisions taken: Use a Cargo workspace under `crates/` with `adrhub-domain`, `adrhub-store`, `adrhub-git`, `adrhub-hr`, `adrhub-sync-client`, `adrhub-mcp`, `sync-api` and `adrhub-app`. UI features live as folders under `crates/adrhub-app/src/features/`. The app is one process that stays in the menu bar. Zed and `gpui-component` both use a flat `crates/` workspace.

Alternate decisions: A single app crate with a `features/` folder was rejected because domain and MCP code would be tangled with the UI and `sync-api` could not share types cleanly. A workspace with a separate background daemon was rejected because it needs two processes and an IPC protocol that the spec does not ask for.

Consequences: More `Cargo.toml` files up front, but GPUI-free tests and shared types. Background sync stops if the app quits. A daemon could be pulled out later. MongoDB's server license (SSPL) needs a check before the bundled `mongod` is distributed beyond the organization.

Superseded: none

Superseded by: none

Rules: Domain types never perform I/O. Only the app talks to the hub, through the Sync API. The chat bot reads only the local DB. The MCP server also writes ADRs to the local DB, as decided in Manohar-ADR-002.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-initial-folder-structure-design.md
