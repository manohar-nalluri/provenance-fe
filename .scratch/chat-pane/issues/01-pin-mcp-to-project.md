# 01: Pin a Chat's ADR Hub connection to its Project

**What to build:** adrhub-mcp reads the `x-adrhub-project` header (ADR 0008). On a pinned connection an omitted `repo_path` means the pinned Project, and a `repo_path` outside the checkout is refused, for reads and writes alike. Connections without the header behave as ADR 0005 says.

**Blocked by:** None

**Status:** done

- [x] Pinned, no `repo_path`: the pinned Project is used
- [x] Pinned, `repo_path` inside the checkout: accepted
- [x] Pinned, another Project's repo: refused for reads and writes, without naming the other Project
- [x] Unpinned connections still reach any linked Project
