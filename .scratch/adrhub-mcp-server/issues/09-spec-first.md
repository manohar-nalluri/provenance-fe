# 09: A new Decision Record needs a Spec

**What to build:** The team works Spec first. `create_adr` refuses a new Decision Record that does not cite a Spec ID, and tells the Agent to create the Spec first. A record that Supersedes others may omit the Spec, so records made before this rule can still be revised. The guidance tells the Agent to work Spec first, and to carry over every field of the old record it is not changing when it Supersedes one.

**Blocked by:** 07

**Status:** done

Spec: user story 48 (revised); ADR 0007.

- [x] `create_adr` with no `spec` and no `supersedes` → tool error naming `create_spec`; nothing is created
- [x] Errors for blank required fields still name the field (they are checked before the Spec rule)
- [x] `create_adr` with `supersedes` and no `spec` succeeds
- [x] A cited Spec ID must still exist in the Project (unchanged from 07)
- [x] The `create_adr` description, its `spec` parameter, the server instructions and the `authoring` guide say Spec first; the `authoring` guide says to carry over unchanged fields when Superseding
