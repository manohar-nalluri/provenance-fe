# 07: Specs

**What to build:** An Agent finishing an interview stores the agreed Spec in the Local DB with `create_spec`, fetches it later with `get_spec`, and finds Specs with `list_specs`. Decision Records can cite a Spec ID, which must exist.

**Blocked by:** 02

**Status:** ready-for-agent

Spec: user stories 49, 65–69.

- [ ] `create_spec(functional_name, title, content)` mints `<Author Hash>_Spec_<Number>_<Functional Name>` with a counter separate from ADRs; stored in the `specs` collection shape from the spec (unique on Project + spec ID)
- [ ] `get_spec(id)` returns the Spec; unknown ID → not-found error
- [ ] `list_specs(query, limit)` one line per Spec, keyword-narrowed, capped, "showing N of M"
- [ ] `create_adr` with a `spec` that doesn't exist in this Project → clear error, nothing created
- [ ] No edit or Supersede for Specs
