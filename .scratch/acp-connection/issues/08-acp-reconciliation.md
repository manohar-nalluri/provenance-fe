# 08: Reconciliation over ACP

**What to build:** A reconciliation Task that never asks and marks what it cannot decide. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 04, 05, 06

**Status:** ready-for-agent

- [ ] Has no question tool, and its goal tells it to use `mark_conflict` when unsure
- [ ] The headless Task's goal and tools are unchanged
- [ ] Its changes are logged under its Task id
- [ ] One running Task per Project, across both Connections
