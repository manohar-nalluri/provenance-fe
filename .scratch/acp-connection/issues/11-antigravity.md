# 11: Offer Antigravity

**What to build:** Antigravity over ACP, using the User's installed `agy`. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 07, 08, 09

**Status:** ready-for-agent

- [ ] The contract test proves the User's own Antigravity "always allow" settings cannot bypass the app; if they can, it is not offered until it runs inside a macOS sandbox
- [ ] Detects not installed and not signed in
- [ ] Chat, Sync conflicts and reconciliation pass the same tests
- [ ] The app allows the ADR Hub server's own tools, which Antigravity asks about one by one (`mcp_adrhub_<tool>`), without allowing a look-alike from another server
- [ ] `reaches_adr_hub_as_its_own_task` passes for Antigravity
