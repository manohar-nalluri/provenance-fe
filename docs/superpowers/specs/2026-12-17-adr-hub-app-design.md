# ADR Hub Mac app: design decisions so far

Status: draft, decisions recorded as agreed in conversation on 2026-12-17. Not yet approved as a whole.

## Architecture and data

- Cargo workspace, one app process that lives in the menu bar (see `2026-12-17-initial-folder-structure-design.md` and `docs/adr/Sam-ADR-001_claude-code.md`).
- The app follows the existing backend, repo `provenance-be` (branch `develop`, contract in its `openapi.json`): `GET /health`, `GET /projects`, `POST /projects/link` (by git remote URL), `DELETE /projects/{project}/link`, `POST /projects/{project}/adrs/bulk` (initial upload, overwrites by ADR id), `PUT /projects/{project}/adrs/{adr_id}` (create or update), `GET /sync` (every ADR in the caller's linked projects changed since the previous sync). This replaces the earlier plan for a `sync-api` crate in this repo. No hub credentials on laptops.
- Local ADR DB is a `mongod` bundled and supervised by the app. MongoDB's server license (SSPL) needs a check before distribution beyond the organization.
- Local and global databases both hold three kinds of document: specs, ADRs and the glossary.
- Access is the caller's project links on the backend. The earlier HR mock file is dropped. The backend authenticates with a Google ID token (`google_id_token` security scheme), so the app needs a sign-in step: see Open.
- Merge detection: `git fetch` on every repo every 10 minutes. The ADR on the default branch means merged. A deleted remote branch with the ADR absent from the default branch means closed unmerged, with a confirm step before the push.
- Hub changes arrive by polling `GET /sync` every few seconds. The backend tracks the previous sync position per caller.
- Repo matching: the app posts each scanned repo's git remote URL to `POST /projects/link`, and the backend links the caller, creating the project if needed. The manual "Link" case therefore becomes even rarer.
- Rejected ADRs are pushed to the hub when their PR closes, even if the feature is dropped.
- Breaking from an accepted ADR needs no approval; PR review is the approval. A developer resolves a conflict alone, with a required written reason.
- Two merges on one ADR are treated as rare. Fallback: keep both, flag both developers, a person picks.

## ADR model

- Format, statuses (`pending`, `accepted`, `rejected`, `superseded`), naming, links and timing rules are in the repo `CLAUDE.md` (section "ADRs"). The format is final as drawn on the team whiteboard. There is no version-number field.
- ADR files are in `docs/adr/`, the glossary at `docs/adr/GLOSSARY.md` (fields `Term` and `Description`), specs in `docs/superpowers/specs/`. Only Superpowers is supported for specs.
- Finding ADRs for code: code tag `// ADR: <id>`, then `Affects` (file names and folders, no patterns), then fallback search of `Concepts` (exact words, over `Term` and `Description` text of the glossary too).

## MCP server

- Streamable HTTP on `127.0.0.1`, protected by a local auth token. Reads only the local DB. Tools and skills as in the brief, with `Effects` renamed `Affects`.
- ADRs are created only by agents in the drill (interview) session, and in review, through the MCP server.

## Chat bot

- Runs Claude Code headless (`claude -p`, stream-json) as a child process, under each developer's own Claude subscription login (Pro or Team seat). No API key.
- Caveat: Anthropic's documentation does not allow routing a product through plan credentials on users' behalf. This relies on each end user running their own unmodified Claude Code. Check with Anthropic before any wider distribution.
- Not always available: it needs the network and the developer's usage quota, and shows an offline or limit-reached state. The ADR browser, MCP server and local DB work offline.
- Scope: answers about ADRs only, read-only, citing what it used. It does not answer general questions and does not write ADRs. It searches all ADRs of the selected repo, and "this" means the ADR or conflict currently open.
- The code-check warning offers "Show line" and "Open conflict". There is no "Draft new ADR".
- Layout is one stream, in chatbot style: user bubbles on the right, bot replies on the left with an avatar and citation chips, the warning as a card inside a reply, suggestion chips above a pinned input bar with a send button. When chat is unavailable (offline, usage limit, not signed in to Claude Code) the input is disabled and a notice with Retry replaces it. No Chat | Checks tabs.

## UI decisions

- Three columns: repositories sidebar, middle pane, chat pane. Status bar: "MCP server running · Claude Code, Cursor connected" and "ADRs work offline".
- Sidebar rows are one line: name and state icon (conflict count, synced, syncing, no access, "Link"). The last-sync time shows on hover.
- Middle pane is stacked: the conflict card above the filter tabs and ADR list.
- The conflict card shows both ADRs with all fields side by side, differences highlighted, named by id. A required reason box sits above the buttons "Keep mine", "Take theirs" and "Ask the chat". A conflict only arises when two ADRs cover the same area, for example both replace the same accepted ADR. "Keep mine" keeps the pending ADR and re-points its `Superseded` field to the ADR that won, so the history stays in order. It creates no ADR and writes no decision text; any rewrite is done by an agent in a drill session. "Take theirs" marks the pending ADR `rejected`, keeps it, and stores the reason.
- An opened ADR replaces the middle pane, with a back link. It shows the chain of replaced ADRs, the PR, and all fields. It has no "Draft a new ADR" button, because ADRs are created only by agents.
- Cmd+K search opens over the window. Results are grouped by repository, each row shows the status pill and why it matched (code tag, Affects or Concepts). Keys: up and down to move, Enter to open, Esc to close.
- A repo with no matching project is a rare case (fork or renamed repo). Selecting it shows an empty state in the middle pane with a project picker (only projects the developer can access), "Link" and "Ignore this repo".
- On open, a full-window startup screen shows a checklist: repositories found, matched to projects, access checked, ADRs pulled from the hub (with a count), MCP server and chat started. It then switches to the main window. If the hub is unreachable it offers "continue offline".
- No "+ New ADR" button. No account, sign-up, invite or workspace screens: parked in `docs/future/accounts-and-workspaces.md`.

## Sign-in and ADR fields (decided)

- **Sign-in is part of the front-end work**, following the backend, which verifies a Google ID token. The app has a minimal "Sign in with Google" step (a browser window) before the startup screen. This is the one exception to "no account screens" and nothing else about accounts or workspaces is built; the rest stays in `docs/future/accounts-and-workspaces.md`. Built and merged (PR #1): see `2026-12-17-signin-and-startup-design.md`.
- **`supersedes`:** the backend field is a list, but it holds only the latest ADR being replaced, not the whole chain. It maps to the whiteboard's single `Superseded` field.
- **Glossary and spec files** are updated on the hub only when the PR merges, like ADRs.
- **Removed from the design:** the `sync-api` crate, the `adrhub-hr` crate and the HR mock data, because the app follows the existing backend.

## Open

- **`superseded_by` is server-owned**, and a new ADR can only be created as `pending` or `accepted`; `rejected` and `superseded` arrive by update. The sync flow must follow that order.
- **Glossary and spec documents** have no endpoint in the backend yet (only a `spec` path on each ADR). The rule is decided (see Sign-in and ADR fields below), but the backend needs an endpoint for them before they can sync.


## Sign-in details (decided, built)

- The app gets the Google ID token through the system browser (PKCE, loopback redirect) and keeps Google's refresh token in the macOS Keychain, renewing the ID token silently. The client secret is compiled in at build time and never committed. Details: `2026-12-17-signin-and-startup-design.md` and `README.md`.

## Not yet designed

Menu bar and background behavior, error handling, testing, the MCP tools in detail, and the sync flow against the backend contract.
