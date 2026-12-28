# 14: Choose the Agent in Settings

**What to build:** a Settings popup, opened from the profile menu, whose one setting so far is the Agent new Conversations run. It replaces the hand-written developer settings file.

**Blocked by:** 11

**Status:** done

- [x] Settings opens as a popup from the profile menu and closes with Done or Escape
- [x] It offers Claude Code and Antigravity, each with its version or why it cannot be used and what to do; one that cannot be used cannot be picked, and Check again looks anew
- [x] It says before the User picks Antigravity that a Chat with it cannot search code
- [x] A switch puts Claude Code on ACP (experimental); Antigravity is always on ACP
- [x] A choice is saved by the app, holds after a restart and applies to the next new Conversation without one; existing Conversations keep their Agent and Connection
- [x] A Chat names its Agent, and goes on when the Agent chosen for new ones cannot be used

## Comments

2026-12-28: asked for by the User: real users will not write a file by hand. Saved in `settings.json` in the app's data folder. `developer-settings.json` is no longer read.
