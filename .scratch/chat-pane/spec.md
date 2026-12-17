Status: done

# Chat pane: chat with the Agent about the Selected repository

Vocabulary follows `GLOSSARY.md` (Agent, Conversation, Chat, Current Chat, Project boundary) and `crates/adrhub-mcp/GLOSSARY.md` (Decision Record, Concept Glossary). Builds on the Agent Conversations work (`.scratch/agent-conversations/`), Manohar-ADR-001/002 and adrhub-mcp ADR 0008.

## Problem

The Main window's right pane is placeholder text. A User wants to ask about the Selected repository's code, its Decision Records, Specs and Concept Glossary without leaving the app. The Agent must not reach another repository's files or another Project's records.

## Solution

The right pane becomes a real Chat with the Agent, built on the existing `adrhub-agent` Chat (no new engine).

- **Current Chat:** one per Imported repository. It is saved across restarts and comes back when the repository is selected again. **New chat** starts a fresh one. There is no history list.
- **Project boundary:**
  - The Agent runs in the checkout.
  - Read, Grep and Glob run without asking only inside that folder. The allow rule names the folder, because a bare `Read` rule lets the Agent read any file on the Mac (confirmed against Claude Code 2.1.x).
  - A request to read outside the folder is refused by the app without asking the User.
  - The Chat's ADR Hub connection is pinned to the Project with the `x-adrhub-project` header (ADR 0008).
- **Tools:**
  - Read-only code tools.
  - Every ADR Hub tool, including the write tools: create ADR / Spec / Concept, add Aliases, Supersede.
  - No Edit, Write or Bash.
  - No changing a Decision Record's status in place (ADR 0004).
- **Opening instructions:**
  - The project path.
  - Use the `adrhub` tools and check the Concept Glossary first.
  - Pass the path as `repo_path`.
  - Cite ADR IDs.
  - Never change code.
- **The pane:**
  - Replies show as plain text, with a muted line for each tool call.
  - Approve/deny cards appear inline.
  - Missing, signed-out or too-old Claude Code shows its message in place of the input.
  - With no selection, the input is disabled and says "Select a repository to chat about it".
  - Two suggestion chips show while a Chat is empty.
  - A reply keeps going in the background when the User switches repository.

## Out of scope

- Markdown rendering.
- A list of past Chats.
- The real Local DB: another branch is shipping it. Until then, ADR Hub tool calls fail in the pane. This branch merges after that one.
- Pasting images, IME composition and text selection in the input.

## Tickets

1. `01-pin-mcp-to-project.md`
2. `02-chat-project-boundary.md`
3. `03-real-chat-pane.md`
