# 06: Settle Import conflicts in the app

**What to build:** A card for each Import conflict in the Reconciliation view. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 05

**Status:** done

- [x] Shows the file, the Agent's reason and, when there is one, both decisions side by side
- [x] Offers only the choices that fit the kind
- [x] The Initial Upload stays held until none are open, including after a restart
- [x] Settling the last one marks the Project Reconciled if nothing else is undecided

## Comments

2026-12-28: the Initial Upload gate has a new saved state, `AwaitingUser`. If the Import conflicts cannot be read, the upload stays held and is checked again at the next launch. Settling goes through the ADR Hub server, so it needs the server running.
