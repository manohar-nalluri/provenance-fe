Status: pending

id: Sam-ADR-008

title: Import popup replaces the First batch gate

Affects: crates/adrhub-app/src/features/repo_import/, crates/adrhub-app/src/features/repo_scan/, crates/adrhub-app/src/features/startup/, crates/adrhub-app/src/app.rs, crates/adrhub-app/src/theme/mod.rs

Concepts: Import, First batch, Repository scan, Startup screen, Main window, Write access probe, Bitbucket repository

Problem statement: Sam-ADR-003 opens the Main window after the First batch of Repositories and lists whatever the Repository scan finds. With the Bitbucket filter and the Write access probe the User must choose which repositories to bring in, and the Main window must not wait for a scan the User may never need.

Decisions taken: The First batch gate is removed. The Startup screen reports only real steps (loading the Imported repositories) and has no scan step. The Repository scan starts when the User opens the Import popup, not at sign-in, and streams Bitbucket repositories only. `features/repo_import` adds an `ImportModel` entity (candidates, probe state, selection, link state) and an `ImportView` popup styled from Theme tokens, with a multi-select list, "Select all" and a primary button "Import N repositories". The popup has states for checking, list, empty ("No Bitbucket repositories found", "No repositories you can push to", "All your writable Bitbucket repositories are already imported") and error with retry. Opening the Main window never waits for a scan.

Alternate decisions: Keeping the First batch gate and filtering the list was rejected because the gate counts repositories the User cannot import. Starting the scan at sign-in was rejected because it spends disk work on every launch even when nothing new is imported. A full-window import screen instead of a popup was rejected because the screenshot shows the Main window behind a popup.

Consequences: The First batch term is no longer used by code and stays in the glossary for Sam-ADR-003 until it is superseded after merge. The first open of the popup shows a checking state while the scan and probes run. A User who never opens Import never scans the disk.

Superseded: Sam-ADR-003

Superseded by: none

Rules: Nothing outside the Import popup starts the Repository scan. No scan or probe result is handled on the UI thread; work runs on GPUI background executors.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-bitbucket-repo-import-design.md
