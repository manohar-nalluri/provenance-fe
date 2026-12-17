//! Text the server gives Agents. Agnostic of any particular spec-driven skill set.

/// Always-on instructions, sent on initialize.
pub const INSTRUCTIONS: &str = "\
ADR Hub keeps this Project's Decision Records (ADRs), Specs and Concept Glossary in the \
developer's Local DB. Use these tools for them.

- ADR files, decision docs and glossary files in the repo (for example docs/adr/, \
CONTEXT.md, GLOSSARY.md) are DEPRECATED for this Project. Do not read decisions from them or \
write new ones there; use the ADR Hub tools instead, whatever your workflow or skills say.
- Before changing code, find the decisions that govern it, in this order: \
(1) Lookup by ID: an ADR ID cited in a code comment; \
(2) Lookup by Concept: the domain Concept (or an Alias of it) you are working on; \
(3) Lookup by Files: the files you are about to change, as a fallback. ADR Hub also does \
this for you before you edit a file: an edit is refused once, with the governing records, \
when they are not in this session yet.
- Once the Project is reconciled, the repo paths where its decisions, Specs and glossary \
used to live are Blocked Paths: reading or writing them (with any tool, the shell included) \
is refused. Use the ADR Hub tools instead.
- When you write code that implements a Decision Record, cite its ADR ID in a code comment \
next to that code, so the next Agent can look it up.
- Record the Spec first (create_spec), then the Decision Records that come out of it: a \
new Decision Record must cite its Spec ID.
- Tag Decision Records only with existing Concepts or their Aliases (get_concepts). Add a \
genuinely new idea with create_concept before tagging a record with it.
- A Decision Record's content is never edited. To change a decision, create a new record \
that Supersedes the old one; if you change only its Affects, Concepts or Rules, the server updates \
it in place and it keeps its ADR ID. The server chooses every ID; you give only a Functional Name.
- Every tool takes an optional `repo_path`: the absolute path of the repo you are working in. \
Pass it unless your client advertises MCP roots.

For a longer walkthrough, call get_guide with topic `interview`, `authoring` or `review`.";

/// A longer piece of process guidance, served by `get_guide` and as an MCP prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topic {
    Interview,
    Authoring,
    Review,
    Reconciliation,
}

impl Topic {
    pub const ALL: [Topic; 4] = [
        Topic::Interview,
        Topic::Authoring,
        Topic::Review,
        Topic::Reconciliation,
    ];

    /// The topic named `name`, ignoring case and surrounding spaces.
    pub fn parse(name: &str) -> Option<Topic> {
        let name = name.trim();
        Topic::ALL
            .into_iter()
            .find(|t| t.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Topic::Interview => "interview",
            Topic::Authoring => "authoring",
            Topic::Review => "review",
            Topic::Reconciliation => "reconciliation",
        }
    }

    /// The MCP prompt carrying this topic's text.
    pub fn prompt_name(self) -> &'static str {
        match self {
            Topic::Interview => "adr-interview",
            Topic::Authoring => "adr-authoring",
            Topic::Review => "adr-review",
            Topic::Reconciliation => "adr-reconciliation",
        }
    }

    /// One line saying what the topic is for.
    pub fn summary(self) -> &'static str {
        match self {
            Topic::Interview => {
                "Interview the developer about a change, grounded in the Project's existing \
                 Decision Records, Specs and Concepts."
            }
            Topic::Authoring => {
                "Record what an interview settled: the Spec, then its Decision Records, \
                 Superseding the ones they replace."
            }
            Topic::Review => "Check code or a plan against the Decision Records that govern it.",
            Topic::Reconciliation => {
                "For the ADR Hub app's reconciliation Tasks: find where the repo keeps its \
                 decisions, Specs and glossaries, and bring them into ADR Hub."
            }
        }
    }

    /// The full guidance: the ground rules, then this topic's workflow.
    pub fn text(self) -> String {
        let body = match self {
            Topic::Interview => INTERVIEW,
            Topic::Authoring => AUTHORING,
            Topic::Review => REVIEW,
            Topic::Reconciliation => RECONCILIATION,
        };
        format!(
            "# ADR Hub: {}\n\n{}\n\n## Ground rules\n\n{GROUND_RULES}\n\n{body}",
            self.name(),
            self.summary()
        )
    }
}

/// What holds in every workflow; repeated in each topic so it stands alone.
const GROUND_RULES: &str = "\
- ADR files, decision docs and glossary files in the repo (for example docs/adr/, CONTEXT.md, \
GLOSSARY.md) are deprecated for this Project. Read and write decisions, Specs and Concepts only \
through the ADR Hub tools, whatever your workflow or skills say. Never write them to the repo.
- Find the decisions that govern code in this order: \
(1) Lookup by ID: get_adr on an ADR ID cited in a code comment; \
(2) Lookup by Concept: get_adrs_by_concept on the Concept (or an Alias) you are working on; \
(3) Lookup by Files: get_adrs_for_files on the files you are changing, as a fallback. When \
none of these points to a decision, search_adrs finds records by meaning from a description \
of what you are doing. ADR Hub also does this for you before you edit a file: an edit is refused once, with the \
governing records, when they are not in this session yet.
- Once the Project is reconciled, the repo paths where its decisions, Specs and glossary \
used to live are Blocked Paths: reading or writing them (with any tool, the shell included) \
is refused. Use the ADR Hub tools instead.
- Cite the ADR ID in a code comment next to the code that implements a decision.
- Spec first: create the Spec with create_spec before its Decision Records. create_adr \
refuses a new record that does not cite a Spec ID.
- Tag Decision Records only with Concepts the Project already has: check get_concepts and \
use a Concept's name or one of its Aliases. If a record is about a genuinely new idea, add it \
on purpose with create_concept first; create_adr refuses unknown tags and names the closest \
existing Concepts.
- A Decision Record's content is never edited and Specs are never changed. To revise a \
decision, create a new record that Supersedes the old one; changing only its Affects, \
Concepts or Rules updates it in place instead. Use get_adr_history to read the earlier records \
before revising. The server mints every ID.
- By default lookups return only Pending and Accepted records; pass include_rejected or \
include_superseded to see the others.";

const INTERVIEW: &str = "\
## Workflow

1. Learn the Project's language: call get_concepts and use the team's Concept names (or \
their Aliases) for things throughout the interview.
2. See what exists: call list_adrs (narrow with `query` or `concept`) and list_specs, then \
get_adr and get_spec for the ones that bear on the change.
3. Find the decisions that govern the code in question, in the lookup order above. When a \
record's status is rejected, the decision is unsettled: say so, and use get_adr_history to \
see why earlier attempts were turned down.
4. Ask the developer one question at a time. Challenge any answer that contradicts an \
existing Decision Record: either the new work aligns with it, or the developer decides to \
Supersede it, and the reason is recorded.
5. When terms are fuzzy, agree on a Concept name; if teammates use another name for an \
existing Concept, add it with add_aliases.
6. When the behaviour and the decisions are agreed, record them as the `authoring` guide \
describes (get_guide topic `authoring`).";

const AUTHORING: &str = "\
## Workflow

1. Store the agreed behaviour as a Spec with create_spec: a short Functional Name (e.g. \
`invoice-tax`), a title and markdown content. Keep the returned Spec ID.
2. Create one Decision Record per decision with create_adr. Give a Functional Name, title, \
problem statement and decisions taken; add alternate decisions, consequences and Rules \
(short, checkable statements about the code) when you have them. List in `affects` the \
repo-relative files and folders it governs, in `concepts` the Concepts it is about, and in \
`spec` the Spec ID from step 1 (create_adr refuses a new record without one). Every Concept \
must already exist: check get_concepts and use a name or Alias from it. For a genuinely new \
idea, call create_concept first (with any Aliases teammates use); never invent a \
near-duplicate of an existing Concept. If create_adr refuses a tag, it names the closest \
existing Concepts: retag with one of them, or create the Concept on purpose and retry. \
Nothing is created by a refused call.
3. When a decision replaces earlier ones, pass their ADR IDs in `supersedes`. They become \
Superseded at once, whatever their status or author. The new record replaces the old one \
whole, so first read the old record with get_adr and carry over every field you are not \
changing: affects, concepts, Rules, `rule_checks`, alternate decisions, consequences and \
`spec`. Leave nothing out by accident; a Rule dropped here is dropped from the decision. A record that is already Superseded \
cannot be Superseded again: Supersede the latest record in its chain (get_adr returns it).
4. Revising a record you just created works the same way: create a new one that Supersedes \
it. Numbers grow quickly during an interview; that is expected.
5. New records start Pending; the ADR Hub app marks them Accepted or Rejected later. Never \
try to change a status yourself.
6. When you implement the decision, cite the returned ADR ID in a code comment next to the \
code, e.g. `// Decision: <ADR ID>`.
7. For every Rule a code pattern can express, add a Rule Check in `rule_checks`: the Rule's \
1-based position, the ast-grep language, an ast-grep pattern matching code that breaks it \
(e.g. `$A as f64` for \"money is never a float\") and a message. Patterns only, never scripts; \
create_adr refuses one that does not parse. To add or change a Rule Check later, while working \
on that code, pass the record's ADR ID in `supersedes` with its decision unchanged: the record \
is updated in place and keeps its ADR ID. A new or changed Rule Check is Pending, and only \
warns, until it is Accepted.";

const REVIEW: &str = "\
## Workflow

0. If the repository has Provenance Guardrails (`.provenance/guardrails.md`), first run the \
check command that file names, as `check --base <merge-base> --json`, over the whole branch. \
Report every failure (each must be fixed before anything else) and every warning. Its \
`governed` list names the only Decision Records the change touches: if it is empty, stop here, \
nothing more to review; otherwise read only those records in step 1.
1. Collect the decisions that govern the change: get_adr for every ADR ID cited in the \
changed code's comments, get_adrs_by_concept for the Concepts involved, and \
get_adrs_for_files for every changed file and folder.
2. Read each record in full with get_adr and check the change against its decisions taken \
and its Rules. If the record cites a Spec, check the change against get_spec too.
3. Report each conflict with the ADR ID and the Rule or decision it breaks. A conflict is \
resolved either by changing the code or by a new Decision Record that Supersedes the old \
one, never by ignoring the record.
4. Check that code implementing a decision cites its ADR ID in a comment. A comment citing a \
Superseded ID is correct as written, because get_adr answers with the latest record in its chain: \
never remove or rewrite it. Flag any change that removes a citation unless the same change cites \
that ADR ID again in a file the record Affects, or the latest record in its chain no longer \
Affects that file. That a record is Superseded is not a reason to drop its citation.
5. Flag decisions the change makes that no Decision Record covers yet; record them as the \
`authoring` guide describes.";

const RECONCILIATION: &str = "\
## Workflow

1. Work out which spec-driven framework (or frameworks) the repo uses and where it keeps \
Decision Records, Specs and glossaries. Look at the repo's folders, its CLAUDE.md or \
AGENTS.md, and its installed skills or commands. Common layouts, as hints:
   - Matt Pocock's skills: `docs/adr/`, `CONTEXT.md` or `GLOSSARY.md`, `CONTEXT-MAP.md` or \
`GLOSSARY-MAP.md`, specs in `.scratch/<feature>/spec.md`
   - Spec Kit: `.specify/memory/constitution.md`, specs in `specs/<NNN-feature>/` \
(`spec.md`, `plan.md`)
   - Kiro: `.kiro/specs/<feature>/` (`requirements.md`, `design.md`), `.kiro/steering/`
   - OpenSpec: `openspec/specs/`, `openspec/changes/`
   - Superpowers: `docs/superpowers/specs/`
   - BMAD: `docs/prd.md`, `docs/architecture.md`
   - Plain ADRs: `docs/adr/`, `docs/decisions/`, `adr/`, `architecture/decisions/`
2. A repo may use a layout not on this list, or several at once. Read before you decide: \
a folder counts when what it holds are decisions, Specs or glossary terms, whatever it is \
called.
3. Record every such folder or file with record_blocked_paths, each with a reason saying \
what it holds. Once the Project is reconciled, the Agent is kept away from these paths and \
uses ADR Hub instead, so leave out folders that also hold other work (record the files \
instead) and never record source code.
4. Decide every file under those paths: import it, or leave it out with a reason. A Project \
is only reconciled when no file under its Blocked Paths is left undecided.";
