# 08: Reconciliation over ACP

**What to build:** A reconciliation Task that never asks and marks what it cannot decide. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 04, 05, 06

**Status:** done

- [x] Has no question tool, and its goal tells it to use `mark_conflict` when unsure
- [x] The headless Task's goal and tools are unchanged
- [x] Its changes are logged under its Task id
- [x] One running Task per Project, across both Connections

## Comments

2026-12-28: tested end to end with a scripted ACP Agent against the real ADR Hub server. The goal's wording for `mark_conflict` has not been tried with a real Agent on a real repo.
