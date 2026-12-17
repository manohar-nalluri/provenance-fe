# 02: Chat Project boundary and opening instructions

**What to build:** In `adrhub-agent`, a Chat's launch:
- allows reads only inside the Project's folder (`Read(//<folder>/**)`), never a bare `Read`
- sends the `x-adrhub-project` header in its MCP config
- appends the standing instructions

A permission request for Read, Grep or Glob outside the folder (absolute path, `..` folded away) is denied by the app with no PermissionRequested event. Every resume re-applies the current setup, so a Chat saved under an older setup never runs with wider access. Tasks get the same folder-scoped read rule.

**Blocked by:** None

**Status:** done

- [x] The launch carries the scoped read rule, the project header and the instructions
- [x] Outside reads, including `..` and a sibling folder sharing the name prefix, are refused without asking
- [x] An inside request that still needs permission goes to the User
- [x] Tasks read only inside the Project's folder
