# 07: Sync conflicts over ACP

**What to build:** The conflict resolver runs on ACP with no tools and no server. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 04

**Status:** ready-for-agent

- [ ] Any tool request is refused
- [ ] Gives the same verdicts as headless for the same replies
- [ ] Any failure leaves the Conflict open for the User
