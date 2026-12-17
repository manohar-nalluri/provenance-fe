# Bitbucket Repo Import Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the whole-disk repo list with an Import popup that lists only Bitbucket repositories the User can push to, links each chosen one once through `POST /projects/link`, remembers them locally, and restyle the app after the product screenshot.

**Architecture:** `adrhub-git` filters Bitbucket remotes during the background scan and probes push access with `git push --dry-run`. `adrhub-sync-client` gets `link_project`. The app stores imported repositories in a JSON file, shows them in a three-pane Main window, and opens the Import popup from a `+ Import` pill.

**Tech Stack:** Rust, `gpui` 0.3.0, `ureq` 3, `serde`/`serde_json`, `tempfile` (dev).

**Spec:** `docs/superpowers/specs/2026-12-17-bitbucket-repo-import-design.md`. Screenshot: `/var/folders/wq/gwqjb93j3txftndx8w20734c0000gp/T/TemporaryItems/NSIRD_screencaptureui_9EYdAB/Screenshot 2026-12-17 at 6.12.48 PM.png` (copy it to `docs/superpowers/specs/assets/` in Task 1 so the path survives).

## Global Constraints

- Do not touch `crates/adrhub-app/src/features/auth/`. `rustfmt` only the files you changed, never `cargo fmt` the workspace.
- No `unwrap()`/`expect()` outside tests. GPUI executors only (`cx.spawn`, `cx.background_spawn`).
- Remote URLs are shown, saved, sent and logged with credentials removed (`redact_credentials`).
- Backend base URL: `option_env!("PROVENANCE_API_URL")`; unset gives the visible error "Backend URL is not configured". No default.
- Request body: `{ "remote_url": "<origin>" }`. Response `LinkResponse { project: { id, identifier }, adrs: [AdrView] }`.
- Every mock string shown in the UI starts with `Mock:`. Mock constants are named `MOCK_*` and live only in `features/home/mock.rs`.
- Left out entirely: invite, avatars, search, Live sync, MCP footer, lock/link icons, "N projects with access".
- Code following an ADR carries one line per ADR: `// ADR: Sam-ADR-0NN`.
- Gates, output shown: `cargo check`, `cargo test --workspace`, `cargo clippy --all-targets --all-features --locked -- -D warnings` (the known `auth/service.rs:132` error is reported, not fixed; verify the rest with `-A clippy::redundant_closure`). Use `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`.
- Never commit, stage or push; there are no commit steps. Do not touch the user's stashes. Accepted ADRs `Sam-ADR-001` to `005` and `Manohar-ADR-*` are not edited.

## Review Focus

- A repo with `bitbucket` only in its path or name, not its host (for example `github.com/acme/bitbucket-tools`): not a Bitbucket repo. Task 2.
- The same repo cloned twice, or an SSH and an HTTPS URL for it: listed once, and an already imported one is left out. Tasks 2 and 6.
- `git` missing, or the probe hangs on a credential prompt: visible error or "denied", never a hang. Task 3.
- 401/403 during a batch import: Session ends, nothing half-saved. Tasks 4 and 8.
- A saved file that is corrupt, or belongs to another email: empty list plus a message, no crash, no mixing. Task 5.
- A saved repo whose folder was deleted: shown dimmed "Folder not found". Task 9.

---

### Task 1: ADRs, glossary and screenshot asset

**Files:**
- Create: `docs/adr/Sam-ADR-006_claude-code.md` to `Sam-ADR-011_claude-code.md`
- Modify: `docs/adr/GLOSSARY.md` (add terms only)
- Create: `docs/superpowers/specs/assets/main-window-screenshot.png` (copy of the screenshot)

**Interfaces:**
- Produces: ADR ids used in code tags by later tasks.

- [ ] **Step 1: Write the six ADRs** in the project's field order (Status `pending`, all fields, `none` when empty; `Project: provenance-fe (.git)`; `Spec:` the new spec path):
  - `Sam-ADR-006` Bitbucket-only early filter. Affects `crates/adrhub-git/`. Superseded: `Sam-ADR-002`. Concepts: Repository, Repository scan, Remote URL.
  - `Sam-ADR-007` Write access probe by `git push --dry-run`, run when the Import popup opens. Affects `crates/adrhub-git/`. Alternates: backend endpoint, Bitbucket OAuth, probe during the scan. Consequence: branch protection is not detected.
  - `Sam-ADR-008` Import popup replaces the First batch gate. Affects `features/repo_import/`, `features/repo_scan/`, `features/startup/`, `app.rs`, `theme/mod.rs`. Superseded: `Sam-ADR-003`.
  - `Sam-ADR-009` Link each chosen repository once at import, remember them in a local JSON file per email; `+ Import` reopens the popup minus imported repositories. Affects `crates/adrhub-sync-client/`, `features/saved_repositories/`, `features/repo_import/`. Alternates: `GET /projects`, the empty `adrhub-store` crate.
  - `Sam-ADR-010` Three-pane Main window; ADR list is real, conflicts and chat are `Mock:`-prefixed. Affects `features/home/`, `app.rs`. Superseded: `Sam-ADR-004`.
  - `Sam-ADR-011` Light warm theme from the screenshot, brand badge restyled. Affects `crates/adrhub-app/src/theme/mod.rs`, `features/home/`, `features/startup/`, `features/repo_import/`. Superseded: none (note in Consequences that it replaces the dark theme and violet brand header from `Sam-ADR-004`'s accepted text only after merge).
- [ ] **Step 2: Add glossary terms** (Term / Description): Bitbucket repository, Write access probe, Import, Imported repository (also "Saved repository"), Project link, Mock data, Theme tokens.
- [ ] **Step 3: Copy the screenshot** into `docs/superpowers/specs/assets/`. Run `ls docs/adr docs/superpowers/specs/assets`. Expected: six new ADR files and the PNG listed.

### Task 2: Bitbucket filter and URL normalization (`adrhub-git`)

**Files:**
- Modify: `crates/adrhub-git/src/lib.rs`, `crates/adrhub-git/src/scan.rs`
- Create: `crates/adrhub-git/src/remote.rs`
- Test: unit tests inside `remote.rs` and `scan.rs`

**Interfaces:**
- Produces: `pub fn is_bitbucket_remote(url: &str) -> bool`, `pub fn normalize_remote_url(url: &str) -> String` (lowercase `host/owner/repo`, no scheme, user, port, trailing `.git` or `/`), `ScanOptions::keep_only_bitbucket: bool` (default `true`).

- [ ] **Step 1: Write failing tests** in `remote.rs`: `git@bitbucket.org:acme/app.git`, `https://user:tok@bitbucket.org/acme/app.git`, `ssh://git@bitbucket.example.com:7999/acme/app.git` are Bitbucket; `https://github.com/acme/bitbucket-tools.git` and `git@gitlab.com:bitbucket/x.git` are not. `normalize_remote_url` maps the SSH and HTTPS forms of `acme/app` to the same `bitbucket.org/acme/app`. In `scan.rs`: a temp tree with one Bitbucket and one GitHub repo yields only the Bitbucket one when `keep_only_bitbucket` is on, both when off.
- [ ] **Step 2: Run** `cargo test -p adrhub-git`. Expected: FAIL (items undefined).
- [ ] **Step 3: Implement** both functions in `remote.rs` (host test only, case-insensitive, host contains `bitbucket`), re-export them, and apply the filter in `scan` before `on_found`, dropping a repo with no Bitbucket remote URL. Add `// ADR: Sam-ADR-006`.
- [ ] **Step 4: Run** `cargo test -p adrhub-git`. Expected: all pass, including the 18 existing tests (adjust their options to `keep_only_bitbucket: false` where they use non-Bitbucket fixtures).

### Task 3: Write access probe (`adrhub-git`)

**Files:**
- Create: `crates/adrhub-git/src/write_access.rs`
- Modify: `crates/adrhub-git/src/lib.rs`
- Test: unit tests in `write_access.rs`

**Interfaces:**
- Produces: `pub enum WriteAccess { Writable, Denied(String), Unavailable(String) }`; `pub trait GitRunner: Send + Sync { fn run(&self, repository: &Path, args: &[&str], env: &[(&str, &str)], timeout: Duration) -> Result<RunOutput, RunError>; }`; `pub struct SystemGit` (implements `GitRunner` with `std::process::Command`, kills on timeout); `pub fn check_write_access(repository: &Path, runner: &dyn GitRunner) -> WriteAccess`.

- [ ] **Step 1: Write failing tests with a fake runner**: exit 0 gives `Writable`; non-zero exit gives `Denied` carrying stderr; timeout gives `Denied("timed out")`; `RunError::NotFound` (git missing) gives `Unavailable`; the runner receives args `["push","--dry-run","origin","HEAD"]` and env `GIT_TERMINAL_PROMPT=0`, `GIT_SSH_COMMAND=ssh -o BatchMode=yes`, `timeout == 10 s`.
- [ ] **Step 2: Run** `cargo test -p adrhub-git write_access`. Expected: FAIL.
- [ ] **Step 3: Implement** the types and `check_write_access`; `SystemGit::run` spawns the child, polls `try_wait` until the timeout, kills it, and captures stderr. `// ADR: Sam-ADR-007`.
- [ ] **Step 4: Verify the hook question** on a scratch repo: create a temp repo with a `pre-push` hook that writes a marker file and a local bare remote as `origin`; run `check_write_access` with `SystemGit` in a `#[test]` and assert the marker is absent. If the hook ran, add `--no-verify` to the args and update the fake-runner test. Report which happened.
- [ ] **Step 5: Run** `cargo test -p adrhub-git`. Expected: all pass.

### Task 4: `link_project` (`adrhub-sync-client`)

**Files:**
- Modify: `crates/adrhub-sync-client/Cargo.toml` (add `ureq = { version = "3", features = ["json"] }`, `serde`/`serde_json` if missing), `crates/adrhub-sync-client/src/lib.rs`
- Create: `crates/adrhub-sync-client/src/link.rs`
- Test: `link.rs` unit tests against a `tokio` or `std::net::TcpListener` stub server

**Interfaces:**
- Consumes: `call_with_auth`, `TokenProvider`, `ApiFailure`, `CallError`.
- Produces: `pub struct LinkedProject { pub project_id: String, pub identifier: String, pub adrs: Vec<AdrSummary> }`; `pub struct AdrSummary { pub adr_id: String, pub title: String, pub status: String, pub affects: Vec<String> }` (serde, `Clone`, `PartialEq`); `pub fn link_project(base_url: &str, provider: &dyn TokenProvider, remote_url: &str) -> Result<LinkedProject, CallError>`.

- [ ] **Step 1: Write failing tests** with a local stub server: 200 body parses into `LinkedProject` and the request was `POST /projects/link` with `Authorization: Bearer <token>` and body `{"remote_url": ...}`; 422 gives `CallError::Api` with code from the body; 401 `token_expired` retries once through `call_with_auth`; an unreachable server gives a network error, not a panic.
- [ ] **Step 2: Run** `cargo test -p adrhub-sync-client link`. Expected: FAIL.
- [ ] **Step 3: Implement** `link_project` with `ureq`, mapping non-2xx bodies through `ApiFailure::from_body`. `// ADR: Sam-ADR-009`.
- [ ] **Step 4: Run** `cargo test -p adrhub-sync-client`. Expected: all pass.

### Task 5: Saved repositories store (app)

**Files:**
- Create: `crates/adrhub-app/src/features/saved_repositories/mod.rs`
- Modify: `crates/adrhub-app/src/features/mod.rs`, `crates/adrhub-app/Cargo.toml` (`tempfile` dev-dependency if missing)
- Test: unit tests in the module

**Interfaces:**
- Consumes: `adrhub_sync_client::AdrSummary`.
- Produces: `pub struct SavedRepository { pub path: PathBuf, pub remote_url: String, pub project_id: String, pub identifier: String, pub adrs: Vec<AdrSummary> }` (serde); `pub struct Loaded { pub repositories: Vec<SavedRepository>, pub warning: Option<String> }`; `pub fn load(directory: &Path, email: &str) -> Loaded`; `pub fn save(directory: &Path, email: &str, repositories: &[SavedRepository]) -> Result<(), String>`; `pub fn app_data_directory() -> Option<PathBuf>` (`~/Library/Application Support/provenance`).

- [ ] **Step 1: Write failing tests**: round trip; missing file gives empty and no warning; corrupt file gives empty plus a warning; two emails use two files and do not mix; `save` leaves no partial file when interrupted (temp file renamed); a remote URL with credentials is stored redacted.
- [ ] **Step 2: Run** `cargo test -p adrhub-app saved_repositories`. Expected: FAIL.
- [ ] **Step 3: Implement** with one JSON file per email (file name is a hex or sanitized form of the email), atomic temp-and-rename write. `// ADR: Sam-ADR-009`.
- [ ] **Step 4: Run** the same command. Expected: PASS.

### Task 6: Import model (app, no UI)

**Files:**
- Create: `crates/adrhub-app/src/features/repo_import/mod.rs`, `crates/adrhub-app/src/features/repo_import/model.rs`
- Modify: `crates/adrhub-app/src/features/repo_scan/mod.rs` (remove `FIRST_BATCH`, `is_ready`; keep streaming; start only when asked), `crates/adrhub-app/src/features/mod.rs`
- Test: `model.rs` tests with `gpui` test-support and fake `GitRunner`/link function

**Interfaces:**
- Consumes: `check_write_access`, `GitRunner`, `normalize_remote_url`, `link_project`, `SavedRepository`.
- Produces: `ImportModel` entity with `new(already_imported: Vec<String> /* normalized urls */, runner: Arc<dyn GitRunner>, linker: Arc<dyn Linker>, scan_root: Option<PathBuf>, cx)`, `candidates() -> &[Candidate]` (`Candidate { path, remote_url, access: Checking|Writable|Denied|Unavailable(String), link: Idle|Linking|Linked|Failed(String), selected: bool }`), `toggle(path)`, `select_all()`, `selected_count()`, `confirm(cx)`, `retry(path, cx)`, `imported() -> Vec<SavedRepository>`, `ImportEvent::{Linked(SavedRepository), SessionEnded(RejectReason)}`; `trait Linker: Send + Sync { fn link(&self, remote_url: &str) -> Result<LinkedProject, CallError>; }`.

- [ ] **Step 1: Write failing tests**: a candidate already imported (any URL form) is never listed; only `Writable` candidates are selectable; probes run at most 4 at a time; `confirm` calls the linker exactly once per selected candidate and never for unselected or already linked ones; a 422 marks that row `Failed` and the others still link; `retry` re-calls only that row; an `AuthRejected` emits `SessionEnded` and links no further rows; the remote URL sent has credentials removed.
- [ ] **Step 2: Run** `cargo test -p adrhub-app repo_import`. Expected: FAIL.
- [ ] **Step 3: Implement** the model: scan in `cx.background_spawn` streaming Bitbucket repos, a bounded probe pool, link calls off the UI thread, state updates through `cx.notify()`. `// ADR: Sam-ADR-007`, `// ADR: Sam-ADR-008`, `// ADR: Sam-ADR-009`.
- [ ] **Step 4: Run** `cargo test -p adrhub-app`. Expected: all pass.

### Task 7: Theme tokens from the screenshot

**Files:**
- Modify: `crates/adrhub-app/src/theme/mod.rs`
- Test: contrast unit test in the same file

**Interfaces:**
- Produces: the existing token functions keep their names (`bg`, `surface`, `border`, `text`, `muted`, `accent`, `danger`, `danger_bg`, `success`, `warning`) with light values, plus `surface_selected()`, `pill()` (near-black), `pill_text()`, `success_bg()`, `warning_bg()`, `badge_tint(letter: char) -> Rgba`. `brand_start/brand_end` are removed.

- [ ] **Step 1: Sample the screenshot colors** (Read the PNG; take background about `0xF6F3F0`, accent about `0xC0432A`, text about `0x1A1A1A`, then refine by eye against the image). Record the final values in the spec's Design section.
- [ ] **Step 2: Write a failing test**: `text()` on `bg()` and `muted()` on `bg()` both reach contrast ratio of at least 4.5 (helper computes WCAG luminance).
- [ ] **Step 3: Implement the tokens.** `// ADR: Sam-ADR-011`.
- [ ] **Step 4: Run** `cargo check && cargo test -p adrhub-app theme`. Expected: pass; fix compile errors in views still using `brand_*` in Tasks 8 and 9.

### Task 8: Import popup view

**Files:**
- Create: `crates/adrhub-app/src/features/repo_import/view.rs`
- Modify: `crates/adrhub-app/src/features/repo_import/mod.rs`
- Test: gpui test-support rendering tests

**Interfaces:**
- Consumes: `ImportModel`, theme tokens.
- Produces: `ImportView::new(model: Entity<ImportModel>, cx)`, `ImportViewEvent::Close`.

- [ ] **Step 1: Write failing tests**: with candidates `[Checking, Writable, Writable]` the view shows a spinner row and two checkable rows; button label is `Import 0 repositories` and disabled until a row is toggled, then `Import 2 repositories`; empty states show exactly "No Bitbucket repositories found", "No repositories you can push to", "All your writable Bitbucket repositories are already imported"; a `Failed(message)` row shows the message and a Retry control; `Close` is emitted only after no row is `Linking`.
- [ ] **Step 2: Run** `cargo test -p adrhub-app repo_import::view`. Expected: FAIL.
- [ ] **Step 3: Implement** the popup as in the spec mockup: warm `bg`, white rounded cards, "REPOSITORIES  N" label, letter badge rows with check or spinner, "Select all", near-black pill primary button, red-tinted error card, about 480 px wide. Colors only from `theme/`. `// ADR: Sam-ADR-008`, `// ADR: Sam-ADR-011`.
- [ ] **Step 4: Run** the same command. Expected: PASS.

### Task 9: Three-pane Main window and mock data

**Files:**
- Create: `crates/adrhub-app/src/features/home/mock.rs`
- Modify: `crates/adrhub-app/src/features/home/mod.rs`
- Test: unit tests in `home/mod.rs`

**Interfaces:**
- Consumes: `SavedRepository`, `AdrSummary`, theme tokens.
- Produces: `pub fn repository_rows(repositories: &[SavedRepository], home: Option<&Path>) -> Vec<RepositoryRow>` where `RepositoryRow` gains `missing_folder: bool`; `pub fn status_counts(adrs: &[AdrSummary]) -> StatusCounts { all, accepted, proposed, rejected }`; `pub fn view(email, repositories, selected, home, on_select, on_import, on_sign_out)`; `MOCK_CONFLICTS`, `MOCK_CHAT` in `mock.rs`.

- [ ] **Step 1: Write failing tests**: `status_counts` over a mixed list; `repository_rows` marks a deleted folder `missing_folder` (use a temp dir); rows sorted by name; every string exported from `mock.rs` starts with `Mock:` (iterate the constants); the view builds without an Import-less header, with no text containing "Invite" or "New ADR".
- [ ] **Step 2: Run** `cargo test -p adrhub-app home`. Expected: FAIL.
- [ ] **Step 3: Implement** the layout from the spec: left panel (brand badge, "REPOSITORIES N", rows, email and Sign out), middle (title, origin URL, `+ Import` pill, tabs All/Conflicts/Accepted/Proposed/Rejected with real counts and a `Mock:` conflicts count, real ADR rows, `Mock:` conflict card), right (`Mock:` chat). Empty list: only the pill and "Import a repository to get started". Remove the old `brand_start/brand_end` header. `// ADR: Sam-ADR-010`, `// ADR: Sam-ADR-011`.
- [ ] **Step 4: Run** `cargo test -p adrhub-app`. Expected: all pass.

### Task 10: Startup and app wiring

**Files:**
- Modify: `crates/adrhub-app/src/features/startup/mod.rs`, `crates/adrhub-app/src/app.rs`, `crates/adrhub-app/src/lib.rs` (only if exports change)
- Test: `app.rs` tests with gpui test-support

**Interfaces:**
- Consumes: Tasks 4 to 9.

- [ ] **Step 1: Write failing tests**: sign-in loads saved repositories for the email and opens the Main window with no scan and no link call; `+ Import` opens the popup and starts the scan only then; `ImportEvent::Linked` appends to the list and saves; `SessionEnded` returns to sign-in and leaves the saved file unchanged; a store warning is shown; with `PROVENANCE_API_URL` unset the link rows show "Backend URL is not configured".
- [ ] **Step 2: Run** `cargo test -p adrhub-app app`. Expected: FAIL.
- [ ] **Step 3: Implement**: `StartupView` shows only "Loading saved repositories" then hands over; `Root` holds `saved: Vec<SavedRepository>` and the open popup; popup window opened with the About 480 px size; the real `Linker` wraps `link_project` with the `Auth` token provider and base URL; the real `GitRunner` is `SystemGit`. `// ADR: Sam-ADR-008`, `// ADR: Sam-ADR-009`.
- [ ] **Step 4: Run** `cargo test --workspace`. Expected: all pass.

### Task 11: Gates, visual check, reviews

- [ ] **Step 1:** Run `cargo check`, `cargo test --workspace`, `cargo clippy --all-targets --all-features --locked -- -D warnings`; show output. Only the known `auth/service.rs:132` error may remain, reported.
- [ ] **Step 2:** Run coverage on changed code with the repo's tool (`cargo llvm-cov` if installed; otherwise say so) and report against the 85% standard.
- [ ] **Step 3:** Sweep for scaffolding: `rg 'dbg!|println!|todo!|TODO|FIXME' crates` on changed files; remove any found.
- [ ] **Step 4:** Run the app (`run` skill) with `PROVENANCE_API_URL` set to a stub or the dev backend; confirm the popup in each state and the three panes against the screenshot. Report what could not be captured.
- [ ] **Step 5:** Run the `pr-reviewer` agent and `/security-review`; fix real findings.
