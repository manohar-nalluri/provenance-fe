# 07: Sync conflicts over ACP

**What to build:** The conflict resolver runs on ACP with no tools and no server. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 04

**Status:** done

- [x] Any tool request is refused
- [x] Gives the same verdicts as headless for the same replies
- [x] Any failure leaves the Conflict open for the User

## Comments

2026-12-28: the resolver now waits for the Task to be Done, on both Connections, instead of taking the reply at the end of the turn. Without this the next conflict could be refused because the last Task had not ended yet, and a Task that failed after its reply still settled the conflict.
