# 09: Retry failures on ACP

**What to build:** The retry rules in the spec. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 04, 07, 08

**Status:** ready-for-agent

- [ ] Retries only crashes and connection errors, at most 3 times
- [ ] Chat never resends after part of a reply has arrived; it offers Retry
- [ ] Reconciliation continues without repeating a decided file
- [ ] Settles how retries fit the Sync conflict resolver's 120-second limit
- [ ] Never switches to headless
