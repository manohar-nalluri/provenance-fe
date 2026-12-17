# Rule Checks are declarative ast-grep patterns with their own review state

A Decision Record may carry a Rule Check for any of its Rules: an ast-grep pattern and a message, run by `adrhub check` through the `ast-grep-core` crate on the files the record Affects. `create_adr` refuses a pattern that does not parse. Rule Checks sync to every teammate's laptop through the global hub and run there without anyone reading them first. An arbitrary script written by someone else's Agent, run automatically on your Mac, would be remote code execution. A pattern can only match code.

Like Rules, Rule Checks are added, changed or removed in place, keeping the ADR ID (ADR 0009). That means a check can land on a record that is already Accepted, so each Rule Check carries its own Pending or Accepted state. A new or changed check is Pending and only warns. Only an Accepted check fails `adrhub check`. One Agent's unreviewed pattern therefore cannot block a teammate's commits after the next sync.

## Considered Options

- **Shell or script checks**: rejected because of the execution risk above.
- **Supersede to add or change a Rule Check**, so the new record's Pending status covers it: rejected. It brings back the chain noise ADR 0009 removed for Rules.
- **In place, using only the record's status**: rejected. A check added to an Accepted record would block everyone immediately, unreviewed.
- **Calling the external `ast-grep` or `semgrep` binary**: rejected. It is one more install to get wrong, and a Rust crate ships inside the app.
