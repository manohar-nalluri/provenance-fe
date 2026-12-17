# Design: import Bitbucket repositories with write access, link once, remember

Status: approved by the user in conversation (2026-12-17); written down before the plan. Supersedes `2026-12-17-repo-scan-design.md` for the scan hand-over, the First batch gate and the Main window layout (that document stays as written, with a one-line header note). ADRs: `Sam-ADR-006` to `Sam-ADR-011`.

## Intent

The app must not list every git folder on the disk. It finds repositories whose origin is on Bitbucket, checks that the User can push to them, and lists only those in an **Import** popup. Each repository the User imports is linked to the backend once (`POST /projects/link`) and remembered by the app, so later launches open straight into the Main window. The Main window follows the product screenshot (`Screenshot 2026-12-17 at 6.12.48 PM.png`, light warm theme, three panes).

## Goals

- Scan `~` in the background as before (hidden folders skipped) but keep only Repositories with a Bitbucket Remote URL (host `bitbucket.org`, or a host containing `bitbucket`). Non-Bitbucket repositories are never stored.
- Write access probe: when the Import popup opens, run `git push --dry-run origin HEAD` per Bitbucket candidate (4 at a time, 10 s timeout, `GIT_TERMINAL_PROMPT=0`, SSH `BatchMode=yes`). Only passing repositories are listed. Each appears as soon as it passes.
- Import popup: multi-select list, "Select all", primary button "Import N repositories". Repositories already imported are left out (matched by normalized origin URL, not by path).
- On confirm, call `POST /projects/link` once per newly chosen repository with `{ "remote_url": "<origin, credentials removed>" }` (4 at a time). Per-row spinner, check or error with "Retry". A repository that failed is not saved. The popup stays open while any call is running or failed.
- Remember imported repositories (path, origin URL, project id, the ADRs from the link response) in a local file. Later launches open the Main window from it with no scan and no link call.
- Main window (three panes, from the screenshot):
  - Left: brand header, "REPOSITORIES  N" with the imported list, email and Sign out.
  - Middle: repository name, origin URL, a `+ Import` pill in the slot of the screenshot's "+ New ADR" button, status tabs and the ADR list.
  - Right: "Ask ADR Hub" chat pane.
- Theme: the screenshot's light warm theme applied to the Startup screen, the Import popup and the Main window, through `theme/` tokens only.

## Data: real and mock

| Area | Source |
|---|---|
| Imported repository list, repository name, origin URL | Real |
| User email, Sign out | Real |
| ADR list (`adr_id`, `title`, `status`, `affects`) and the All / Accepted / Proposed / Rejected counts | Real, from `LinkResponse.adrs` |
| Conflicts card and the "Conflicts N" tab | Mock, every visible string prefixed `Mock:` |
| Chat pane, messages and suggested prompts | Mock, every visible string prefixed `Mock:` |

Mock constants in code are named `MOCK_*`, live in one file (`features/home/mock.rs`), and carry a doc line saying they are placeholders.

## Non-goals

- Invite, team avatars, workspaces, `+ New ADR` behaviour, search, Live sync, the MCP status footer, link and lock icons, "N projects with access". Left out of the UI entirely.
- ADR refresh after the link (`GET /sync`), conflict detection, a working chat: later slices.
- No `GET /projects` use. The saved file is the source of the list.

## Anti-goals

- No scan result or probe must block the UI thread.
- No remote URL with credentials is shown, saved, sent or logged.
- No second link call for an already imported repository, and none on launch.
- No mock text without the `Mock:` prefix.

## Constraints

- Rust, `gpui` 0.3.0. GPUI executors only. No `unwrap()` or `expect()` outside tests. Do not touch `features/auth/` (the known `auth/service.rs:132` clippy error is reported, not edited). `ureq` (already a dependency) is the HTTP client.
- Backend base URL comes from `option_env!("PROVENANCE_API_URL")`. Unset means the link call fails with a visible "Backend URL is not configured" error; no guessed default.
- Code that follows an ADR carries `// ADR: <id>`, one line per ADR.
- Gates, output shown: `cargo check`, `cargo test --workspace`, `rustfmt` on changed files only, `cargo clippy --all-targets --all-features --locked -- -D warnings`.
- No commit, stage or push. The user's stashes are not touched.

## Approaches

1. **Two-stage pipeline: filter during the scan, probe when the popup opens (chosen).** Cheap scan, network cost only when the User imports.
2. Probe during the scan: instant dropdown but network from sign-in whether or not it is used. Rejected by the User.
3. Backend returns writable repositories: cleanest but the backend has no such endpoint and the User ruled it out.

Remembering: **a JSON file in the app data folder (chosen).** `crates/adrhub-store` is an empty folder with no `Cargo.toml`, so it is not usable; a small `saved_repositories` module in the app is enough. Alternative: a database, rejected as more than a list needs.

## Design

- `adrhub-git`: `is_bitbucket_remote(url)`; `ScanOptions` gains `keep_only_bitbucket` (default on) applied before `on_found`; new module `write_access` with `check_write_access(path, runner) -> WriteAccess { Writable, Denied(String), Unavailable(String) }` where `runner` is a trait so tests use a fake; `normalize_remote_url(url)` shared by the already-imported check.
- `adrhub-sync-client`: `link_project(base_url, token, remote_url) -> Result<LinkedProject, ApiFailure>` and `LinkedProject { project_id, identifier, adrs: Vec<AdrSummary> }`, always called through `call_with_auth`.
- `features/saved_repositories`: `SavedRepository { path, remote_url, project_id, identifier, adrs }`, `load(dir, email)`, `save`, one file per signed-in email. A missing file is an empty list; a corrupt file is an empty list plus a visible message. Writes are atomic (temp file, then rename).
- `features/repo_import`: `ImportModel` entity (candidates, probe state per candidate, selection, link state per candidate), `ImportView` popup (window styled from `theme/`). States: checking, list, empty ("No Bitbucket repositories found", "No repositories you can push to", "All your writable Bitbucket repositories are already imported"), error with retry.
- `features/repo_scan`: First batch gate removed; `RepositoryScan` keeps streaming Bitbucket repositories only. The scan starts when the popup opens, not at sign-in.
- `features/startup`: reports only real steps (loading saved repositories); no scan step.
- `features/home`: three panes. Imported rows show a letter badge and name; a repository whose folder no longer exists is dimmed with "Folder not found". The selected repository is stored by path.
- `app.rs`: on sign-in loads the saved list for the email, opens the Main window, and opens the popup from the `+ Import` pill. 401 or 403 from the link call ends the Session (existing path).
- `theme/mod.rs`: light warm tokens (background about `0xF6F3F0`, white surface, near-black text, accent about `0xC0432A`, pale tints for conflict, success and warning, near-black pill). Values are sampled from the screenshot during implementation and recorded in the spec by the implementer.

## Failure handling

- Probe: `git` missing → visible error row; timeout or non-zero exit → repository hidden (denied); the probe never prompts.
- Link: 401/403 end the Session; 422 shows "Backend could not recognize this remote URL" on that row; network error shows a retryable error on that row; other rows continue.
- Store: write failure shows an error and keeps the in-memory list.

## Left to the builder

- Exact spacing, shadows and radii within the screenshot's look.
- Whether `git push --dry-run` runs `pre-push` hooks: verify in Task 1; if it does, add `--no-verify` to the probe.
