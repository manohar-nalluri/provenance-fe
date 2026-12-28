# 11: Offer Antigravity

**What to build:** Antigravity over ACP, using the User's installed `agy`. Spec: `.scratch/acp-connection/spec.md`, Manohar-ADR-005.

**Blocked by:** 07, 08, 09

**Status:** done

- [x] The contract test proves the User's own Antigravity "always allow" settings cannot bypass the app; if they can, it is not offered until it runs inside a macOS sandbox
- [x] Detects not installed and not signed in
- [x] Chat, Sync conflicts and reconciliation pass the same tests
- [x] The app allows the ADR Hub server's own tools, which Antigravity asks about one by one (`mcp_adrhub_<tool>`), without allowing a look-alike from another server
- [x] `reaches_adr_hub_as_its_own_task` passes for Antigravity

## Comments

2026-12-28: **not offered yet.** Probed with `agy` 1.5.16 and throwaway settings folders. No code was written.

- **The User's own allow rules do bypass the app.** With `read_file(*)`, `write_file(*)` and similar in `settings.json`, `agy acp` read a file outside the Project and wrote a file without asking, in mode `default`.
- `agy --settings '{"toolPermission":"strict"}' acp` changes nothing, and `agy acp --settings` is not accepted.
- `agy acp --gemini-dir <folder>` uses other settings, so an app-owned folder would keep the User's rules out. In the first run, a fresh folder without settings was signed in through the keychain, asked before reading outside the Project and wrote nothing.
- **But several `agy` processes at once can sign the User out.** They refresh the sign-in together; one failed to save it to the keychain (`exit status 45`) and wrote it to its own settings folder instead, and the keychain entry was gone. The app runs one process per Conversation, so this must be solved first, for example by starting them one at a time and checking that is enough.
- Still to prove, once signed in: that a Project's own `.agents/hooks.json`, `.agents/mcp_config.json` and `.agents/plugins` have no effect. Hooks can run commands and answer `auto_approve`. The contract test only plants Claude Code's files today.
- `mcp_adrhub_` as a prefix is not safe: a server named `adrhub_x` matches it. Allow exact tool names only, and check what a Project's own server named `adrhub` does.
- `agy login --status`, in the online reference, does not exist in 1.5.16. Signed out shows as error `-32000` from `session/new`.

2026-12-28, second session: probed again with `agy` **1.6.4** (it updated itself), one process at a time, sign-in checked after every run and never lost.

- **Sign-in race: fixed by Antigravity in 1.6.1.** Its changelog names the fault we hit (`errSecDuplicateItem` / exit status 45, which deleted the shared keychain entry). Not tried with several processes at once here, because that risks the User's sign-in.
- `agy login --status` exists now: exit 0 signed in, 1 otherwise.
- **A Project's own files do run commands.** With an app-owned `--gemini-dir`, hooks (`SessionStart`, `PreInvocation`, `PreToolUse`), plugins and servers planted in `.agents`, `.agent`, `_agents` and `_agent` all ran at the start of a session, without a request. `--include-default-customizations=false` changes nothing. A control with the same files in the settings folder shows the traps are well formed.
- **Running `agy` in an empty app-owned folder stops that**: it looks for those files from its working folder upwards. Every read of the Project then needs a request, which the app's boundary judges; a symlink is reported with its real target.
- **An app-owned custom agent takes the other tools away.** `config/agents/<name>/agent.md` with `excludeDefaultComponents: true` and `tools: [read_file]`, chosen with `--agent`, has no write, shell or web tool.
- **There is no list or search tool.** `grep_search`, `list_dir` and `find_by_name` are "deprecated and has no effect" (its log); only a shell command could do it, which stays refused.
- ADR Hub tools load lazily through a schema file in the settings folder. `_meta.antigravity.eagerMcpServers: ["adrhub"]` avoids that; each call then asks with the name `mcp_adrhub_<tool>` and kind `other`. A second server called `adrhub` makes the names `adrhub_<hash>`.
- ACP's `systemPrompt` is ignored, so standing instructions go in the custom agent's file.

**Built.** `acp/antigravity.rs` holds what keeps `agy` in: the app's own settings folder (`antigravity/` in its data folder, rewritten at every start), an empty working folder that is a repository of its own, and a custom agent with `read_file` only (no tool at all for a Sync conflict). `{"agent": "antigravity"}` in `developer-settings.json` picks it for new Conversations, always over ACP. Older than 1.6.2, missing and signed out are each explained.

- The contract test passed with 1.6.4: 5 of 5, one session at a time. Its first run failed: an empty `.git` in the working folder does not stop `agy` looking further up, so `.agents` in a home folder kept in Git still ran. A minimal valid repository does.
- The test puts "always allow" rules in the app's settings folder and in the Project. It cannot put them in the User's real `~/.gemini`; the probe's log named no file from there.
- Chat, Task, retry, Sync conflict and reconciliation tests run for both Agents, against the scripted Agent.
- A reconciliation goal for Antigravity lists the repo's other Markdown files (at most 400), since it cannot list folders. For the same reason a Chat cannot search code: it reads files whose path it knows and uses the ADR Hub tools. A search tool on the ADR Hub server would solve that; not decided.
- Not tried: several real `agy` at once, a real reconciliation or Sync conflict, and the app itself. The contract test was not run again with Claude Code after its Workspace gained the new traps.

2026-12-28, fixes after the review of `086498c`:

- A retry installed the Claude adapter for every Agent; it now prepares only what the Conversation's own Agent needs.
- The oldest version accepted is 1.6.4, the first the contract test passed with. Newer ones are accepted, since `agy` updates itself: run the contract test again when it has.
- When Git cannot list a repo's documents, the reconciliation goal says so instead of "there are none".
- `agy` keeps the custom agent a session began with, also when `--agent` or its file changes. A finished Task continued as a Chat therefore gets the Chat's instructions with the first message of each process.
- The contract test now also covers an agent without tools and a Task continued under new instructions, prepares the folder again before a resume, and fails when the Agent never tried to read outside the Project.
- Left as they are: ADR-005 says every path in a request is judged, but ADR Hub's own tools are allowed by their exact names; the User's real `~/.gemini` rules are not part of the test.
