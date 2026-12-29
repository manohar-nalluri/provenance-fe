# 09: Retry failures on ACP

**What to build:** The retry rules in the spec. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 04, 07, 08

**Status:** done

- [x] Retries only crashes and connection errors, at most 3 times
- [x] Chat never resends after part of a reply has arrived; it offers Retry
- [x] Reconciliation continues without repeating a decided file
- [x] Settles how retries fit the Sync conflict resolver's 120-second limit
- [x] Never switches to headless

## Comments

2026-12-28:

- **The 120-second limit stays and covers every try**, waits included, so Sync never waits longer than it did before. A try whose wait would pass the limit is not waited for, so in practice a Sync conflict gets two more tries (after 5 and 30 seconds), not three.
- An API connection error that Claude Code reports counts as a lost connection. "Overloaded" and other service errors do not: Claude Code already retries those itself.
- The Reconciliation card now says why a Task stopped and offers to reconcile again, on both Connections. Before, a failed Task left it at "Reconciling…" with no way on.
- After review: a turn the User stopped is never retried, a tool call that has only been announced counts as part of the reply, and an Agent that cannot be started at all is not retried.
