# 11: Offer Antigravity

**What to build:** Antigravity over ACP, using the User's installed `agy`. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 07, 08, 09

**Status:** blocked: needs a person to sign Antigravity in again, and an answer to the sign-in race below

- [ ] The contract test proves the User's own Antigravity "always allow" settings cannot bypass the app; if they can, it is not offered until it runs inside a macOS sandbox
- [ ] Detects not installed and not signed in
- [ ] Chat, Sync conflicts and reconciliation pass the same tests
- [ ] The app allows the ADR Hub server's own tools, which Antigravity asks about one by one (`mcp_adrhub_<tool>`), without allowing a look-alike from another server
- [ ] `reaches_adr_hub_as_its_own_task` passes for Antigravity

## Comments

2026-12-28: **not offered yet.** Probed with `agy` 1.5.16 and throwaway settings folders. No code was written.

- **The User's own allow rules do bypass the app.** With `read_file(*)`, `write_file(*)` and similar in `settings.json`, `agy acp` read a file outside the Project and wrote a file without asking, in mode `default`.
- `agy --settings '{"toolPermission":"strict"}' acp` changes nothing, and `agy acp --settings` is not accepted.
- `agy acp --gemini-dir <folder>` uses other settings, so an app-owned folder would keep the User's rules out. In the first run, a fresh folder without settings was signed in through the keychain, asked before reading outside the Project and wrote nothing.
- **But several `agy` processes at once can sign the User out.** They refresh the sign-in together; one failed to save it to the keychain (`exit status 45`) and wrote it to its own settings folder instead, and the keychain entry was gone. The app runs one process per Conversation, so this must be solved first, for example by starting them one at a time and checking that is enough.
- Still to prove, once signed in: that a Project's own `.agents/hooks.json`, `.agents/mcp_config.json` and `.agents/plugins` have no effect. Hooks can run commands and answer `auto_approve`. The contract test only plants Claude Code's files today.
- `mcp_adrhub_` as a prefix is not safe: a server named `adrhub_x` matches it. Allow exact tool names only, and check what a Project's own server named `adrhub` does.
- `agy login --status`, in the online reference, does not exist in 1.5.16. Signed out shows as error `-32000` from `session/new`.
