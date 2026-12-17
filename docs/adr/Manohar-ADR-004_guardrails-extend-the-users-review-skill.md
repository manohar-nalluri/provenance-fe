Status: pending

id: Manohar-ADR-004

title: Guardrails extend the User's own review skill with a marked block that the app re-inserts

Affects: crates/adrhub-app/src/features/

Concepts: Guardrails, Decision Review

Problem statement: Decision Review should run whenever the User reviews code, through whatever review skill they already use, found globally or in the repository. Text in `CLAUDE.local.md` is only context. Nothing makes a running skill act on it.

Decisions taken: In the Add Guardrails dialog the User picks their review skill from the skills the app finds, and can type to filter. The app appends a block between `<!-- provenance:guardrails -->` markers to that skill. The block says: if this repository has `.provenance/guardrails.md`, follow it; otherwise skip. This keeps an edited global skill harmless in every other repository. On each launch the app checks that the block is still there. If a plugin update removed it, the app inserts it again, and until then the repository header shows Guardrails as out of date. If the User picks None, the app installs its own `decision-review` skill in the repository's `.claude/skills` and lists it in `.git/info/exclude`.

Alternate decisions: An instruction in `CLAUDE.local.md` was rejected because a review skill does not reliably act on it. Copying the User's skill into the repository was rejected because the copy would drift from their updates.

Consequences: The app writes to files it does not own, including plugin caches that updates overwrite. It must touch only the text between its markers and must remove the block on Remove Guardrails.

Superseded: none

Superseded by: none

Rules: The app changes a User's skill only between its own markers. The block does nothing in a repository without Guardrails.

Project: provenance-fe (.git)

Spec: none
