# UI polish: left panel, Import popup, chat input (short design)

## Intent
Three visible defects in the Main window. The app should feel like a normal desktop app: a tidy
sidebar, a popup that behaves like a modal, and a chat box that behaves like the Claude app's.

## Goals
1. Left panel: modern, neat. The bottom block (email, Sign out) becomes a compact profile card:
   initial avatar, email on one truncated line, a small Sign out button.
2. Import popup: a centered card of fixed medium size on a dimmed backdrop, the repository list
   scrolls inside it. Clicking the backdrop or pressing Esc closes it (same path as the Close
   button, so in-flight links keep working). Other popups are untouched: the notice toasts are
   not modals.
2a. Import popup: `Select all` sits on the same row as the REPOSITORIES label.
3. Chat input:
   - Caret shows on click, also when the box is empty.
   - Capitals work, typing goes through the macOS text system.
   - Click places the caret; Left, Right, Home, End move it; Backspace, Delete, paste work.
   - Enter sends, Shift-Enter inserts a newline, the box grows up to about 6 lines then scrolls.
   - Send button inside the box: the user's paper-plane icon, recolored from the theme; hover and
     press feedback. While a reply runs it becomes a stop square that interrupts the reply
     (existing `interrupt`). A short fade between the two states.

4. Chat pane: 440 points wide (was 340) so chat has more room; the middle pane flexes.

## Non-goals
Mouse text selection, Cmd-A/C/X, word jumps, undo, IME composition UI polish (chosen: Basic).
No change to sync, backend URL, or the chat transcript. Auth changes only by asking Google for the
`profile` scope (name and photo for the profile card).

## Constraints
- gpui 0.3.0 only; run `cargo check` after each change. No `unwrap`/`expect` in non-test code.
- Sam-ADR-010 fixes the Main window layout (email and Sign out stay in the left panel). This work
  restyles them and replaces the chat input's "plain text, no caret" behavior, so it needs a new
  ADR (`Sam-ADR-013`, pending). Sam-ADR-010 is not edited.
- Existing tests stay green; new behavior is covered by tests (85% on changed code).
- `.cargo` runner signs the app; nothing here touches signing.

## Approaches
- Input: (a) patch the current append/pop input, rejected: no caret model, caps come from raw key
  events. (b) A real text field implementing gpui's `EntityInputHandler` with a caret index.
  Chosen.
- Icons: (a) two SVG icons through an `AssetSource`, recolored from the theme. Chosen.
  (b) text glyphs, rejected: font dependent and off-theme.
- Popup: one reusable `modal` helper (backdrop, fixed card, click-outside, Esc) replacing the
  full-window one in `app.rs`. Chosen.

## Left to the builder
Exact sizes, spacing, colors from `theme`, animation timing, SVG path drawing, file layout of the
text field (`features/chat/input.rs`).
