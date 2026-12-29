# 04: Chat over ACP

**What to build:** A Chat with Claude Code over ACP that behaves like today's. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 01, 02, 03

**Status:** done

- [x] Streams text and tool activity, stops, and resumes after an app restart
- [x] The safety rules in the spec hold, tested with a fake ACP Agent that misbehaves
- [x] Nothing is sent if the mode is not confirmed
- [x] Permission requests inside the Project boundary reach the User; those outside are refused without asking

## Comments

2026-12-28: `crates/adrhub-agent/src/agent/acp.rs`. An Agent that is not ready within 60 seconds is stopped; if its mode was all that was missing, that counts as a failed safety check.
