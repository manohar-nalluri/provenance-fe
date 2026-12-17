# 03: Real chat pane in the Main window

**What to build:** Replace the mock chat pane with a Current Chat per Imported repository, driven by `AgentServices`' Agent.

**Blocked by:** 01, 02

**Status:** done

- [x] Selecting a repository shows its Current Chat; switching keeps other Chats running
- [x] Typing and Enter sends; the reply streams as text with muted tool lines; Stop interrupts
- [x] Permission cards approve or deny inline
- [x] New chat starts a fresh Conversation; Current Chats and their transcripts survive a restart
- [x] No selection: disabled input saying "Select a repository to chat about it"
- [x] Agent unavailable or Claude Code missing / signed out / too old: the message in place of the input
- [x] Suggestion chips appear only while a Chat is empty and send their text
- [x] The `Mock:` chat strings and the "Mock data" glossary entry no longer mention the chat pane
