# 04: Chat over ACP

**What to build:** A Chat with Claude Code over ACP that behaves like today's. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 01, 02, 03

**Status:** ready-for-agent

- [ ] Streams text and tool activity, stops, and resumes after an app restart
- [ ] The safety rules in the spec hold, tested with a fake ACP Agent that misbehaves
- [ ] Nothing is sent if the mode is not confirmed
- [ ] Permission requests inside the Project boundary reach the User; those outside are refused without asking
