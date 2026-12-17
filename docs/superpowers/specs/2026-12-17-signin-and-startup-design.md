# Scope: sign-in and the startup screen

Status: sign-in (screen 1) is built and merged (PR #1 `feat/auth`, plus PR #2 for the build-time secret). The startup screen (screen 2) now runs a real background Repository scan and hands over to the Main window after the first 10 repositories (`features/startup`, `features/repo_scan`, `features/home`; see `2026-12-17-repo-scan-design.md`). Its other steps (match, access, ADR pull, MCP and chat) appear when their own slices make them real, and "continue offline" is not built. This document deliberately covers only these two screens. Everything else (conflicts, chat, search, MCP, menu bar, error handling, testing) is out of scope here; the wider decisions are in `2026-12-17-adr-hub-app-design.md` and are not needed to build this.

## Goal

A Mac app (Rust, GPUI) where the developer signs in with Google, and the app then shows a startup screen whose steps show real progress (today: the background Repository scan), then the Main window.

## Context that matters

- Backend: repo `provenance-be`, branch `develop`, contract in its `openapi.json`. Its auth scheme is a Google ID token sent as `Authorization: Bearer <token>`.
- The backend checks: RS256 signature against Google's keys, issuer `accounts.google.com`, audience equal to the Mac app's OAuth client id, the `hd` claim against an allowed list of Workspace domains, and a verified email. The user is identified by their lowercased email, and is created on first request.
- The OAuth client id of the Mac app comes from the Google Cloud Console and is configured on the backend as `GOOGLE_CLIENT_ID`. The app needs the same client id. Do not commit it or any secret.
- Stack: Rust, `gpui` 0.3.0 and `gpui-component` 1.0.0 (they resolve together in one Cargo build; a full compile is not yet verified).
- The Cargo workspace and the `adrhub-app` crate exist. Sign-in lives in `crates/adrhub-app/src/features/auth/`; the post-sign-in placeholder is `crates/adrhub-app/src/features/home/`.

## Screen 1: sign-in (built)

- A minimal "Sign in with Google" screen. Pressing it opens the system browser for Google sign-in (PKCE, short-lived listener on `127.0.0.1`) and receives the ID token back.
- The app keeps the signed-in state across restarts. Decided and built: Google's refresh token is stored in the macOS Keychain (`features/auth/store.rs`) and exchanged for a fresh ID token at launch and whenever the ID token is near expiry (`features/auth/service.rs`). The backend has no refresh endpoint; refresh goes from the app to Google only.
- Signed in: go to the startup screen. Not allowed (wrong domain, unverified email, token rejected): show a clear message and let the user try again.
- No sign-up, invite or workspace screens. Those are parked in `docs/future/accounts-and-workspaces.md`.

## Screen 2: startup screen (scan step real; other steps pending their slices)

- Full-window, shown right after sign-in. Centered app name and a checklist that ticks off:
  - Found N repositories (shown as "Scanning repositories…" while running; each step reads in present tense until done)
  - Matched N to projects
  - Checked your access (N projects)
  - Pulling ADRs from the hub… X of Y
  - Starting the MCP server and chat
- It switches to the main window when done. If the hub is unreachable it offers "continue offline".
- Only the repository scan step is real, and it runs in the background (see `2026-12-17-repo-scan-design.md`). The other steps are not shown until they are real: the UI built here shows no fake data.

## Done when

- Signing in with Google works against the backend's token check (or against a stub that checks the same claims, if the backend is not reachable), and a rejected sign-in shows the message.
- After sign-in the startup screen shows the real scan progress and opens the Main window after the first 10 repositories (or when the scan ends), and the window keeps filling while the scan runs. The remaining checklist steps are added by their own slices.
- `cargo check`, `cargo test`, `cargo fmt` and `cargo clippy --all-targets --all-features --locked -- -D warnings` are clean, with the output shown.

## Process

Follow the Superpowers flow: this scope, then the design approval, then `writing-plans`, then execution. Do not commit, stage or push unless asked.

## Decided during the sign-in build

- Token storage and refresh: Keychain refresh token, see Screen 1.
- Flow: system browser, PKCE, loopback redirect.
- Google's token endpoint requires the OAuth client secret even for desktop apps. It is compiled in at build time from `PROVENANCE_GOOGLE_CLIENT_SECRET` or the git-ignored `.env.local` (`crates/adrhub-app/build.rs`, see `README.md`). It is never committed.
- Only `foxsense.io` accounts can sign in.

## Open for the plan

- How the startup screen hands over to the main window, and where the "continue offline" path lives.
- Whether the backend reachable on the local network can be used during development.
