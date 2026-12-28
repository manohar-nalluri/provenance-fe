# 06: Settle Import conflicts in the app

**What to build:** A card for each Import conflict in the Reconciliation view. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 05

**Status:** ready-for-agent

- [ ] Shows the file, the Agent's reason and, when there is one, both decisions side by side
- [ ] Offers only the choices that fit the kind
- [ ] The Initial Upload stays held until none are open, including after a restart
- [ ] Settling the last one marks the Project Reconciled if nothing else is undecided
