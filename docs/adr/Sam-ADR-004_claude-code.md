Status: pending

id: Sam-ADR-004

title: Main window is panes: repository list on the left, selected repository in the middle

Affects: crates/adrhub-app/src/features/home/, crates/adrhub-app/src/app.rs, crates/adrhub-app/src/theme/mod.rs

Concepts: Main window, Repository, Selected repository, Repository scan

Problem statement: The Main window must show the Repositories as a list the User picks from, and later show that repository's ADRs and conflicts, with a chat panel beside them. Today every Repository is a card in one column, so nothing can be selected and there is no place for the later panes.

Decisions taken: The Main window has a left panel (brand header on top (gradient badge and the name "Provenance" in the system serif Didot; a missing font falls back to the default), the live Repository list in the middle that scrolls, the User's email and Sign out pinned at the bottom) and a middle area showing the Selected repository (its path and all Remote URLs, without credentials). The Selected repository is stored by path in the app state, so it stays selected while the Repository scan adds more Repositories, and it is cleared when the Session ends. Nothing is selected at first. The ADR list, conflicts and chat panes are not drawn until their own slices provide real data.

Alternate decisions: Drawing empty ADR, conflict and chat panes now was rejected because the UI built in this slice must show only real data. Selecting by list index was rejected because the live scan inserts rows and would move the selection.

Consequences: The chat pane will be added to the right of the middle area later without changing the left panel. The selection lives in the app state, not in the scan model, so the scan stays UI-free.

Superseded: none

Superseded by: none

Rules: A pane appears only when its data is real. Selection is by repository path, never by list position.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-repo-scan-design.md
