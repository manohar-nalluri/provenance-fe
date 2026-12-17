# Streamable HTTP, with the Project resolved on every call

The server speaks MCP over Streamable HTTP on localhost, not stdio, so one long-running server (later embedded in the Mac app) serves every connected Agent at once. Because one server serves many repos, it cannot take the Project from the folder it was started in. Every tool call resolves its Project and author from a repo path: the `repo_path` argument when given, otherwise the first root the client advertises through MCP roots. The git `origin` remote and `user.email` are read from that path on each call.

## Considered Options

- **stdio**: rejected; each Agent spawns its own server process, which does not fit a server that lives inside the Mac app.
- **Project fixed at start-up**: rejected; it ties one server to one repo.
