# A Chat's connection is pinned to one Project

Amends ADR 0005. When the Mac app starts a Chat, it tells the server which Project the Chat belongs to by putting the Project's checkout path in a header on the Chat's MCP connection, the same way a Task's connection carries the Task's id. On a pinned connection every tool call works on that Project: a `repo_path` that points outside the checkout is refused, and an omitted `repo_path` means the pinned Project, not the first MCP root. A User chatting in one repository must never see another Project's Decision Records, Specs or Concept Glossary. Per-call `repo_path` alone cannot promise that, because the Agent chooses it.

Connections with no header, such as a developer's own Claude Code or Cursor, behave as ADR 0005 describes.

## Considered Options

- **Trust the Agent to pass the right `repo_path`**, steered by its opening instructions: rejected. It is only a request, and one confused or prompt-injected turn crosses Projects.
- **One server per Chat, started for its Project**: rejected for the same reason ADR 0005 rejected a server fixed at start-up. The app embeds one server for every Conversation.
