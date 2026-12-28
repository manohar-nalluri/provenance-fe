# 05: Import conflicts in the ADR Hub server

**What to build:** `mark_conflict`, its storage, and settling it from the app. Spec: adrhub-mcp ADR 0015. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** None (can start immediately)

**Status:** ready-for-agent

- [ ] Records the file, reason, prepared record and optional clashing record; refuses anything outside a reconciliation Task
- [ ] Only the app can settle one: keep ADR Hub's, use the repo's, keep both, import, leave out
- [ ] Deciding a file twice changes nothing and says so, including import, leave out and mark
- [ ] A Project with an open Import conflict is not marked Reconciled
- [ ] Every outcome is in the change log
