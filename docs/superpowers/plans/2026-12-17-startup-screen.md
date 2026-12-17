# Startup Screen Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** After sign-in, show a full-window startup checklist on fake data, then switch to the existing placeholder home.

**Architecture:** A GPUI-free `StartupProgress` model owns the five steps and the tick logic. A thin `StartupView` renders it and a `cx.spawn` timer advances it, emitting `StartupEvent::Finished`. `app.rs` gains a `Screen::Starting` state between sign-in and home.

**Tech Stack:** Rust, `gpui` 0.3.0 (confirm APIs with `cargo check` / docs.rs/gpui 0.3.0), existing `theme` module.

**Spec:** `docs/superpowers/specs/2026-12-17-startup-screen-design.md` (parent scope: `docs/superpowers/specs/2026-12-17-signin-and-startup-design.md`).

## Global Constraints

- Work only in `crates/adrhub-app/` (plus docs at the end). Do not touch `features/auth/`.
- No `unwrap()` / `expect()` in non-test code. Async via GPUI executors (`cx.spawn`, `cx.background_executor()`), no `std::thread` for the timer.
- Names are full words, no abbreviations. Comments only where logic is non-obvious (code-comments skill).
- Step sentences are exactly: "Found N repositories", "Matched N to projects", "Checked your access (N projects)", "Pulling ADRs from the hub… X of Y", "Starting the MCP server and chat".
- All numbers are fixed placeholder constants in one place, labelled as placeholder data.
- Gates, output shown: `cargo check`, `cargo test`, `cargo fmt`, `cargo clippy --all-targets --all-features --locked -- -D warnings` (run with `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`).
- Never commit, stage or push (the user's rule overrides the "commit" step in the skill template; there are no commit steps below).

## Review Focus

- Session ends (sign-out, expiry, rejection) while startup is running: must show the login screen, and the timer must stop. Pinned in Task 2.
- Window closed mid-startup: timer task must end without panicking (view dropped). Pinned in Task 2.
- `advance()` called after completion: no-op, no counter overflow. Pinned in Task 1.
- Pull counter must never exceed Y and never go down. Pinned in Task 1.
- Sign-out pressed on home after startup: returns to login, and the next sign-in runs startup again. Pinned in Task 2.

---

### Task 1: Progress model

**Files:**
- Create: `crates/adrhub-app/src/features/startup/progress.rs`
- Modify: `crates/adrhub-app/src/features/mod.rs` (add `pub mod startup;`)
- Create: `crates/adrhub-app/src/features/startup/mod.rs` (declare `mod progress;` and re-export `StartupProgress`, `StepState`; the view arrives in Task 2)

**Interfaces:**
- Produces:
  - `pub enum StepState { Pending, Running, Done }` (`Clone, Copy, PartialEq, Eq, Debug`)
  - `pub struct StartupProgress` with `pub fn new() -> Self`
  - `pub fn advance(&mut self) -> bool`: one tick; returns `true` once every step is Done (and on every later call).
  - `pub fn steps(&self) -> [(String, StepState); 5]`: label text with numbers filled in, in order.
  - `pub fn is_finished(&self) -> bool`
- Placeholder constants (private, in `progress.rs`, doc-commented as fake data): repositories = 3, matched = 2, projects with access = 2, ADRs to pull (Y) = 12.

Tick rule: the first tick sets step 1 to Running; each later tick finishes the Running step and starts the next. Step 4 stays Running for Y ticks, its label counting `0 of Y` up to `Y of Y`, then Done. Step 5 runs one tick, then Done.

- [ ] **Step 1: Write failing tests in `progress.rs` (`#[cfg(test)]`)**
  - `new_should_start_with_all_steps_pending`
  - `advance_should_finish_steps_in_order_without_skipping`: after each tick, assert no step is Done unless all earlier ones are Done.
  - `labels_should_match_spec_sentences`: after finishing, assert exactly `"Found 3 repositories"`, `"Matched 2 to projects"`, `"Checked your access (2 projects)"`, `"Pulling ADRs from the hub… 12 of 12"`, `"Starting the MCP server and chat"`.
  - `pull_counter_should_rise_monotonically_and_stop_at_total`: record X over every tick; assert non-decreasing, max 12.
  - `advance_after_finished_should_stay_finished_and_not_change_labels`: call `advance()` 50 extra times.
  - `advance_should_return_true_only_when_everything_is_done`: loop until `true`, assert `is_finished()` and every state Done at that moment.
- [ ] **Step 2: Run `cargo test -p adrhub-app progress` and confirm they fail** (compile error: type not defined).
- [ ] **Step 3: Implement `StartupProgress` per the Interfaces and tick rule.** Store a tick count and derive state and labels from it, so a no-op after finish is trivially safe.
- [ ] **Step 4: Run `cargo test -p adrhub-app progress`; expect all six PASS.**
- [ ] **Step 5: Run `cargo check`, `cargo fmt`, and clippy (command in Global Constraints); expect clean.**

---

### Task 2: View and app wiring

**Files:**
- Modify: `crates/adrhub-app/src/features/startup/mod.rs` (add `StartupView`, `StartupEvent`)
- Modify: `crates/adrhub-app/src/app.rs` (`Screen`, `Root::apply`, `Render for Root`)

**Interfaces:**
- Consumes: `StartupProgress` from Task 1; `theme::{bg, surface, text, muted, accent, success}`; `home::view(email, on_sign_out)` as used today in `app.rs`.
- Produces:
  - `pub enum StartupEvent { Finished }`, implementing `EventEmitter<StartupEvent>` on `StartupView`.
  - `pub struct StartupView`; `pub fn new(cx: &mut Context<Self>) -> Self` starts the timer task (one tick every 400 ms for the first three steps and the last, 150 ms per pull tick; builder may tune) and holds the `Task` so dropping the view cancels it.
  - `app.rs`: `Screen::Starting { view: Entity<StartupView>, email: SharedString }` added; `SessionEvent::SignedIn` now creates the view, subscribes to `StartupEvent::Finished`, and the handler sets `Screen::SignedIn { email }`.

Rendering: full window, `theme::bg()`, centered app name ("Provenance"), below it five rows: checkmark (success color) when Done, accent dot when Running, muted dot when Pending, then the label.

- [ ] **Step 1: Write failing tests.** Use GPUI test support (`#[gpui::test]`, see the gpui-testing skill) in `startup/mod.rs`:
  - `view_should_emit_finished_after_all_ticks`: create the view in a test window, advance the test executor past the total time, assert one `Finished` was emitted.
  - `dropping_view_should_stop_the_timer`: drop the entity, advance the executor, assert no panic and no event.
  And in `app.rs`:
  - `session_end_during_startup_should_show_login`: drive `Root::apply(SessionEvent::SignedOut { reason: None })` while `Screen::Starting`; assert `Screen::SignedOut`. If `Root::new` cannot be built in a test because of the Keychain, extract the transition into a small pure function (`fn screen_after(...)`) and test that instead; note which route was taken in the change summary.
  - `signing_in_again_after_sign_out_should_start_startup_again`: apply SignedIn, SignedOut, SignedIn; assert `Screen::Starting` the second time.
- [ ] **Step 2: Run `cargo test -p adrhub-app startup app` and confirm they fail.**
- [ ] **Step 3: Implement `StartupView` and the `app.rs` changes** per the Interfaces. Use `cx.spawn` with `cx.background_executor().timer(..)`; stop the loop when `progress.advance()` returns true or when the weak view update fails.
- [ ] **Step 4: Run `cargo test`; expect all tests PASS (existing auth tests included).**
- [ ] **Step 5: Run `cargo check`, `cargo fmt`, clippy; expect clean.**
- [ ] **Step 6: Launch with `cargo run` (needs `.env.local` with the client secret and a foxsense.io account; the user may need to do the sign-in). Confirm visually: login, then checklist ticking, then home.** If it cannot be run here, say so; it stays unverified.

---

### Task 3: Docs sync

**Files:**
- Modify: `docs/superpowers/specs/2026-12-17-signin-and-startup-design.md` (mark Screen 2 built, note offline path deliberately not built)
- Modify: `README.md` only if its project-layout list needs a `startup/` line.

- [ ] **Step 1: Update the spec status line and the Screen 2 heading to "built (fake data)", keeping "continue offline" listed as not built.**
- [ ] **Step 2: Grep the docs for stale "not built" wording about the startup screen; expect none left.**

---

## Self-review

- Spec coverage: five steps and sentences (Task 1), switch to home (Task 2), session end during startup (Task 2), no offline button (Task 3 note), gates (every task). No gaps.
- Type consistency: `StartupProgress`, `StepState`, `StartupEvent::Finished`, `StartupView` named identically across tasks.
- Proportion: plan is about the same size as the spec; code bodies are left to the implementer.
