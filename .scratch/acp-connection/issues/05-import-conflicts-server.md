# 05: Import conflicts in the ADR Hub server

**What to build:** `mark_conflict`, its storage, and settling it from the app. Spec: adrhub-mcp ADR 0015. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** None (can start immediately)

**Status:** done

- [x] Records the file, reason, prepared record and optional clashing record; refuses anything outside a reconciliation Task
- [x] Only the app can settle one: keep ADR Hub's, use the repo's, keep both, import, leave out
- [x] Deciding a file twice changes nothing and says so, including import, leave out and mark
- [x] A Project with an open Import conflict is not marked Reconciled
- [x] Every outcome is in the change log

## Comments

2026-12-28: `mark_conflict` is listed and accepted only when a Task also sends `x-adrhub-import-conflicts`, which only ACP Tasks do, so Headless Tasks keep their tools. The "decided once" rule applies to every Connection and to Spec and glossary files too. A mark naming a record or Spec that does not exist is refused, because the User could not settle it.
