# Design: startup screen after sign-in

Status: superseded for the fake-data steps by `2026-12-17-repo-scan-design.md` (real background scan, real-only UI). Kept as the record of the first, fake-data version. Originally approved by the user in conversation (happy path only). Parent scope: `2026-12-17-signin-and-startup-design.md` (screen 2).

## Intent

After sign-in the developer sees a full-window startup screen with a checklist that ticks off, then lands on the main window. Everything is fake data on a timer, so the UI and the hand-over can be built and judged before any scan, match, access check or sync exists.

## Goals

- One full-window screen: centered app name and five steps that complete in order:
  - Found N repositories
  - Matched N to projects
  - Checked your access (N projects)
  - Pulling ADRs from the hub... X of Y (counts up)
  - Starting the MCP server and chat
- When the last step completes, switch to the existing placeholder home (`features/home`).
- A Session that ends during startup (sign-out, expiry, backend rejection) returns to the login screen, as it does everywhere else.

## Non-goals

- No scanning, matching, syncing, MCP or backend call. All numbers are fixed.
- No "continue offline" button in this slice (my call, agreed): nothing can fail, so the path could not be exercised honestly. Offline means "local store only, no sync"; it belongs to the sync slice. The spec line stays marked not built.
- No changes to `features/auth`.

## Anti-goals

- Fake numbers must not leak into code paths real features will reuse. The fake source stays in one place and is clearly labelled as placeholder data.

## Constraints

- Rust, `gpui` 0.3.0, `gpui-component` 1.0.0. Async through GPUI executors (`cx.spawn`), no `unwrap()` or `expect()` in non-test code.
- `cargo check`, `cargo test`, `cargo fmt` and `cargo clippy --all-targets --all-features --locked -- -D warnings` clean, with output shown.
- No commit, stage or push.

## Approaches

1. **Pure progress model plus a thin GPUI view (chosen).** A `StartupProgress` type with no GPUI dependency owns the steps and the advance logic; `StartupView` renders it and a timer task advances it. Tests run without a window. Costs one extra type.
2. Timer logic inside the view. Less code, but the order and completion logic can only be tested through GPUI.
3. Fake "reporter" trait that real features implement later. Ahead of need: the real shape of scan and sync progress is not known yet.

## Design

- New folder `crates/adrhub-app/src/features/startup/` with `mod.rs` (public surface `StartupView`, `StartupEvent::Finished`) and `progress.rs` (`StartupProgress`, `StepState`).
- `StartupProgress` holds five steps, each Pending, Running or Done, plus the pull counter (X of Y). `advance()` moves one tick and reports whether startup is finished.
- `StartupView` spawns a timer with `cx.spawn`, advances progress on each tick, calls `cx.notify()`, and emits `Finished` at the end. Dropping the view stops the timer.
- `app.rs`: `Screen::SignedIn` becomes `Screen::Starting` (holding the view and the email) then `Screen::SignedIn`; `SessionEvent::SignedOut` still routes to the login screen from any state.
- Theme colors come from `theme`. Step text uses the five sentences above with the fixed numbers as constants.

## Tests

- Steps complete in order and never skip; progress is Done after the last tick; `advance()` after done is a no-op.
- The pull counter rises monotonically to Y.
- Session ended during startup shows the login screen (app-level test, if GPUI test support allows; otherwise the routing function is tested directly).

## Left to the builder

- Tick durations and the fixed numbers, and exact layout spacing within the existing theme.
- Whether the Session-ended test runs through GPUI test support or a routing function.
