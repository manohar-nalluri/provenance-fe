Status: pending

id: Sam-ADR-010

title: Main window has three panes; the ADR list is real, conflicts and chat are mock

Affects: crates/adrhub-app/src/features/home/, crates/adrhub-app/src/app.rs

Concepts: Main window, Imported repository, Selected repository, Import, Mock data, Project link

Problem statement: Sam-ADR-004 gives the Main window a repository list and a middle pane, with a chat panel left for later. The product screenshot shows three panes with an ADR list, a Conflicts card and an "Ask ADR Hub" chat. The backend has no conflict or chat source yet, but the layout must be built now.

Decisions taken: The Main window has three panes. Left: brand header, "REPOSITORIES N" with the Imported repositories, the User's email and Sign out. Middle: repository name, origin URL, a `+ Import` pill in the slot of the screenshot's "+ New ADR" button, status tabs (All, Accepted, Proposed, Rejected, Conflicts) and the ADR list. Right: the "Ask ADR Hub" chat pane. The ADR list (`adr_id`, `title`, `status`, `affects`) and the status counts are real, taken from the Project link response stored with the Imported repository. The Conflicts card, the Conflicts tab and the whole chat pane are Mock data: every visible string starts with `Mock:` and the constants are named `MOCK_*` in one file, `features/home/mock.rs`, with a doc line saying they are placeholders. The selected repository is stored by path. Invite, avatars, workspaces, search, Live sync, the MCP footer and `+ New ADR` behaviour are left out of the UI.

Alternate decisions: Hiding the Conflicts and chat panes until their backends exist was rejected because the User wants the layout from the screenshot. Mock text without a prefix was rejected because it could be mistaken for real data. Drawing the screenshot's extra controls as inert widgets was rejected as misleading.

Consequences: Counts for Conflicts and all chat content are fake until later slices replace them. The ADR list can be stale after the link. The mock file is a single place to delete when real data arrives.

Superseded: Sam-ADR-004

Superseded by: none

Rules: No mock text without the `Mock:` prefix. Mock constants live only in `features/home/mock.rs`. Real and mock data are never mixed in one count.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-bitbucket-repo-import-design.md
