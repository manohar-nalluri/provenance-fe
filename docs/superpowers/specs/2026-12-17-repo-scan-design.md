# Design: real repository scan in the background, real-only UI

> Superseded for the scan hand-over, the First batch gate and the Main window layout by `2026-12-17-bitbucket-repo-import-design.md`.

Status: revised on the user's instruction ("load a few first, scan in the background to avoid a hang") and approved to implement. Supersedes, for the startup screen, the fake-data parts of `2026-12-17-startup-screen-design.md` (that document stays as written). ADRs: `Sam-ADR-002` (scanner), `Sam-ADR-003` (background scan, First batch), `Sam-ADR-004` (pane layout).

## Intent

The startup screen must show only real data. The first real step is a scan of the developer's home folder for git repositories that have a remote. The remote URLs are kept because the next slice links each one to a backend project (`POST /projects/link`, by remote URL). The scan can be slow, so the app must not wait for it: the Main window opens after the first few repositories and keeps filling in.

## Goals

- Scan `~` with no depth limit (hidden folders are skipped: they hold tool caches and plugin clones such as `~/.cache/pre-commit` and `~/.claude/plugins`) and find every folder that contains a `.git` directory and at least one remote URL. Keep its path and all remote URLs.
- Scan on a background executor. The UI thread never walks the disk.
- The startup screen shows one real step: "Scanning repositories… N found", then "Found N repositories".
- The Main window opens when the First batch (10 repositories) is found, or when the scan ends with fewer, or when it fails. It lists the repositories found so far, updates live, and shows "Scanning in the background… N found so far" while the scan runs.
- The fake ADR samples and the non-functional sidebar items in `features/home` are deleted. User email and Sign out stay.

## Non-goals

- No matching, access check, ADR sync, local store, MCP server or chat in this slice. Their startup steps appear when their slices make them real.
- No fake or placeholder numbers anywhere in the UI built here.
- No "continue offline" path; the scan needs no network.
- No setting for the First batch size (a constant for now).

## Anti-goals

- The UI must not freeze or look hung while scanning a large home folder.
- The scan must not follow symlinks into loops or outside `~`.
- No remote URL is shown or logged with embedded credentials (`user:password@` is removed).

## Constraints

- Rust, `gpui` 0.3.0. GPUI executors only (`cx.background_spawn`, `cx.spawn`), no `unwrap()`/`expect()` outside tests. Do not touch `features/auth`.
- Code that follows an ADR carries `// ADR: <id>`, one line per ADR.
- Gates, output shown: `cargo check`, `cargo test --workspace`, `rustfmt` on changed files only, `cargo clippy --all-targets --all-features --locked -- -D warnings`. The known `auth/service.rs:132` clippy error is reported, not edited.
- No commit, stage or push.

## Approaches

1. **Walk folders and read `.git/config` directly (chosen, Sam-ADR-002).** `std::fs` plus a small parser. Fast, no git dependency, testable on temp folders.
2. `git2`: more robust for odd configs, heavy C dependency.
3. `git remote -v` per repo: accurate, hundreds of processes.

Hand-over to the Main window:

1. **Shared scan model observed by both screens, open after the First batch (chosen, Sam-ADR-003).**
2. Wait for the whole scan: can look hung.
3. Open immediately with an empty list: nothing real to see at first.

## Design

- Crate `adrhub-git` (now a workspace member). Public surface: `Repository { path, remote_urls }`, `ScanOptions` (default skips every hidden folder at any depth, `node_modules` and `target` anywhere, `Library` and `.Trash` at the root), `scan(root, options, on_found) -> ScanSummary { repositories, unreadable_folders }`, `parse_remote_urls`, `redact_credentials`. Rules: do not descend into any repository, do not follow symlinks, skip a `.git` file, count unreadable folders and continue. (Built and tested: 18 tests.)
- `features/repo_scan`: `RepositoryScan` entity with `new(root: Option<PathBuf>, cx)`, `repositories()`, `unreadable_folders()`, `state() -> &ScanState { Running, Done, Failed(String) }`, `label()`, `is_ready()` (First batch reached, or not running). `pub const FIRST_BATCH: usize = 10`. `scan` runs in `cx.background_spawn` and sends `ScanMessage::Found(Repository)` per repository and `ScanMessage::Done { unreadable_folders }`; a listener task applies them and calls `cx.notify()`. A `None` root ends as `Failed("Could not find your home folder")`.
- `features/startup`: `StartupView::new(scan: Entity<RepositoryScan>, cx)` renders the scan's label and a state marker, observes the scan, and emits `StartupEvent::Ready` once when `is_ready()` first becomes true.
- `app.rs`: `Root` holds `scan_root` (the home folder). On sign-in it creates the scan and the startup view; `Ready` moves to `Screen::SignedIn { email, scan }`. `Root` observes the scan so the Main window re-renders as repositories arrive. Ending the Session drops the scan, which stops the work.
- `features/home`: `repository_rows(repositories, home) -> Vec<(path, first redacted remote)>` sorted by path, with `$HOME` shown as `~` (only on a path boundary). `view(email, scan, home, on_sign_out)` renders the rows, the empty state "No git repositories with a remote found" (when the scan is done and nothing was found), the running note, "N folders could not be read", and a scan failure message.

## Left to the builder

- Exact UI spacing within the existing theme.

## Layout revision (Sam-ADR-004)

The Main window is panes, not one column:

```
| logo            |  Selected repository            | (chat, later) |
| Repositories    |  path, all remote URLs          |               |
|  > repo-a  <    |  ADRs, conflicts (later)        |               |
|    repo-b       |                                 |               |
| (scrolls)       |                                 |               |
| email, Sign out |                                 |               |
```

- Left panel (about 300 px): logo on top; the live repository list in the middle (scrolls; each row shows the folder name and the path with `~`); the scan notes (running, failure, empty, unreadable count) under the list heading; the User's email and Sign out pinned at the bottom.
- Middle area: the Selected repository (path with `~`, every remote URL with credentials removed). Nothing selected leaves it empty (no placeholder text).
- Selection is stored in `Screen::SignedIn { selected: Option<PathBuf> }` by path, so it survives new repositories arriving, and it is cleared when the Session ends.
- Not drawn yet: ADR list, conflicts and the chat pane. They appear when their slices make them real (no fake or empty panes).
- Functions: `repository_rows(repositories, home) -> Vec<RepositoryRow { key: PathBuf, name: String, location: String }>` sorted by path; `selected_repository(repositories, selected) -> Option<&Repository>`; `repository_detail(repository, home) -> RepositoryDetail { location: String, remote_urls: Vec<String> }`; `Root::select(path, cx)`.

### Brand header (user-approved style)

Top of the left panel: a 40 px rounded badge with a violet-to-blue gradient (`theme::brand_start/brand_end`), a soft white ring and shadow, holding a bold "P"; beside it the name "Provenance" in bold italic Didot (a macOS system serif; one constant, `BRAND_FONT`, to change). No tagline. Static brand text, no data.
