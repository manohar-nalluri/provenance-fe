Status: pending

id: Sam-ADR-013

title: The Import popup is a standard modal, the left panel ends in a profile card, and the chat input is a real text field with a send and stop button

Affects: crates/adrhub-app/src/features/repo_import/view.rs, crates/adrhub-app/src/features/home/mod.rs, crates/adrhub-app/src/features/chat/, crates/adrhub-app/src/assets.rs, crates/adrhub-app/assets/icons/, crates/adrhub-app/src/app.rs, crates/adrhub-app/src/features/home/profile.rs, crates/adrhub-app/src/features/home/avatar.rs, crates/adrhub-app/src/features/auth/

Concepts: Main window, Import, Imported repository, Sign out, Profile card, Chat input

Problem statement: The Import popup filled the window height and could only be closed with its Close button. The left panel's email and Sign out button looked unfinished. The chat input only appended or removed the last character: no caret on click or while empty, capital letters came out small, the arrow keys did nothing, and the send button sat beside the box.

Decisions taken: The Import popup is a card of fixed size (480 by 520 points) centred on a dimmed backdrop, with the repository list scrolling inside it. A click outside the card or Esc closes it, under the same rule as the Close button: never while a row is linking. The left panel ends in a profile card showing the Google photo (letter avatar until it loads or when Google gives none) and the Google name; clicking it opens a menu above the card with the email and Sign out, closed by a second click, a click outside or Sign out. The sign-in asks Google for the `profile` scope to get the name and photo; the photo is fetched only from https `*.googleusercontent.com` hosts, capped at 2 MiB, and cached in the app data folder. The Import popup shows `Select all` on the same row as the REPOSITORIES label. The chat input takes text from the macOS text system (`EntityInputHandler`), keeps a caret, and handles Left, Right, Up, Down, Home, End, Backspace, Delete, Cmd-V, Enter (send) and Shift-Enter (new line). It grows up to 6 lines and then scrolls. The send button is inside the box and becomes a stop button while a reply runs. Both icons are SVG files embedded in the binary and drawn in theme colours. Mouse selection, word jumps and undo are left out. The chat pane is 440 points wide, up from 340, so the chat has more room and the middle pane gives up the difference.

Alternate decisions: Patching the old append-or-remove input was rejected because it has no caret model and reads raw key events. Text glyphs for the icons were rejected because they depend on the font and do not follow the theme. Closing the popup while a row is linking was rejected because the Close button already hides then.

Consequences: Clicking the input puts the caret at the end of the text, not at the clicked position. The caret is a thin bar painted at the caret index and does not blink. Existing sessions need one new sign-in before the name and photo appear, because their stored refresh token lacks the `profile` scope. Sam-ADR-010's chat input description (plain text, no caret) no longer holds; its layout and left-panel content do.

Superseded: none

Superseded by: none

Rules: The Import popup closes only through `ImportView::close`. The chat input never sends a blank draft or a second message while a reply runs. Icons come from `crates/adrhub-app/assets/icons/` through `Assets`, and every `svg()` sets its own `text_color`, since gpui draws nothing for an svg without one. Only Google photo hosts are ever fetched.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-18-ui-polish-design.md
