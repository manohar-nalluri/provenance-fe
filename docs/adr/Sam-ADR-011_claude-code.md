Status: pending

id: Sam-ADR-011

title: Light warm theme from the product screenshot replaces the dark theme

Affects: crates/adrhub-app/src/theme/mod.rs, crates/adrhub-app/src/features/home/, crates/adrhub-app/src/features/startup/, crates/adrhub-app/src/features/repo_import/

Concepts: Theme tokens, Main window, Startup screen, Import

Problem statement: The Main window, Startup screen and the new Import popup must look like the product screenshot, which uses a light warm theme. The current UI uses a dark theme with a violet brand header, so the screens would not match the product design.

Decisions taken: The Theme tokens in `theme/mod.rs` are replaced with light warm values sampled from the screenshot: background about `0xF6F3F0`, white surface, near-black text, accent about `0xC0432A`, pale tints for conflict, success and warning, and a near-black pill. The brand badge is restyled to match. The Startup screen, the Import popup and the Main window use these tokens only. The implementer records the sampled values in the spec. Exact spacing, shadows and radii stay within the screenshot's look.

Alternate decisions: Keeping the dark theme and adding a light one as an option was rejected as extra scope with no User request. Hard-coding colours in each view was rejected because it breaks the rule that UI reads Theme tokens.

Consequences: This replaces the dark theme and the violet brand header from the accepted text of Sam-ADR-004 only after merge; no ADR is superseded here because those colours are not a decision recorded in Sam-ADR-004's decisions. Every screen changes appearance at once. A dark theme, if wanted later, needs its own ADR.

Superseded: none

Superseded by: none

Rules: UI code takes colours, spacing and radii from Theme tokens and never uses literal values.

Project: provenance-fe (.git)

Spec: docs/superpowers/specs/2026-12-17-bitbucket-repo-import-design.md
