# ADR Hub MCP server

The local MCP server that lets a coding **Agent** read and write the **Decision Records**, **Specs** and **Concepts** of the **Project** it is working in, from the **Local DB** only.

## Language

### Records

**Decision Record**:
One architecture decision of a **Project**: its problem, the decision taken, the alternatives, the consequences, the **Rules** it imposes and the paths it **Affects**. Called an ADR.
_Avoid_: ADR file, decision doc

**ADR ID**:
The name of a **Decision Record**, shaped `<Author Hash>_ADR_<Number>_<Functional Name>`. Unique within a **Project** and cited in code comments.
_Avoid_: ADR number, filename

**Author Hash**:
A short, stable stand-in for the author's email that appears in **ADR IDs** and **Spec IDs**, so the email itself never appears in code.
_Avoid_: username, user id

**Functional Name**:
The part of an **ADR ID** or **Spec ID** that says what the record is about. The only part of the ID the **Agent** chooses.
_Avoid_: agent name, slug

**Spec**:
A description of what a feature must do, written after the interview and referenced by the **Decision Records** that came out of it.
_Avoid_: spec file, design doc

**Spec ID**:
The name of a **Spec**, shaped `<Author Hash>_Spec_<Number>_<Functional Name>`.

**Rules**:
The short, checkable statements a **Decision Record** imposes on code.

**Affects**:
The repo-relative files and folders a **Decision Record** governs.
_Avoid_: effects, scope

### Concepts

**Concept**:
A named idea of the **Project**'s domain that **Decision Records** are tagged with, such as tax rounding. Its name is unique within the **Project**, ignoring case, and is never renamed. An **Agent** creates a **Concept** on purpose; tagging a **Decision Record** with an unknown name is refused.
_Avoid_: tag, topic, keyword

**Alias**:
Another name an **Agent** may use for a **Concept**. Within a **Project**, no **Alias** may equal another **Alias** or any **Concept**'s name, ignoring case.
_Avoid_: synonym

**Concept Glossary**:
The **Project**'s list of **Concepts** and their **Aliases**, kept in the **Local DB** and shared with the rest of the team through the global hub.
_Avoid_: glossary (ambiguous with this file)

### Lifecycle

**Pending**:
A **Decision Record** whose work is not yet merged into the global hub.
_Avoid_: proposed, draft

**Accepted**:
A **Decision Record** whose work is merged into the global hub.

**Rejected**:
A **Decision Record** whose work was not merged. Kept so its reasoning stays visible.

**Superseded**:
A **Decision Record** that a newer one has replaced.

**Supersede**:
To replace one or more **Decision Records** with a new one at the moment the new one is created. The only way a **Decision Record**'s content ever changes; a change to only its **Affects**, **Concepts** or **Rules** updates it in place instead (ADR 0009). **Specs** are never Superseded.
_Avoid_: version, update, edit, override

**Supersede Chain**:
A **Decision Record** together with every record it replaced and every record that replaced it.
_Avoid_: version history

### Retrieval

**Lookup by ID**:
Fetching a **Decision Record** by the **ADR ID** cited in a code comment. Always answers with the latest record in its **Supersede Chain**.

**Lookup by Concept**:
Finding the **Decision Records** about a **Concept**, after resolving an **Alias** to it, by **Semantic Search** on the **Concept** and its **Aliases**; records tagged with it are marked and ranked up.

**Lookup by Files**:
The fallback: fetching every **Decision Record** whose **Affects** cover the files being changed. Run by the **Enforcement Hooks** before an edit, for the records not already in the **Agent**'s context (ADR 0014).

**Semantic Search**:
Finding **Decision Records** by meaning rather than exact words: `search_adrs` for a free-text query, and **Lookup by Concept** for a **Concept** and its **Aliases**. Keyword and embedding retrieval over **Sections**, fused, then reranked (ADR 0015).
_Avoid_: vector search, keyword search

**Section**:
One searchable part of a **Decision Record** (its problem, decision, alternatives, consequences or **Rules**), indexed under the record's title and **Concepts**.
_Avoid_: chunk

**Context**:
One or two sentences, written by a model that read the whole **Decision Record**, placing a **Section** in it; indexed with the **Section**.

**Search Index**:
The file, beside the **Local DB**, that holds every **Section** for **Semantic Search**. Derived from the **Local DB** and brought up to date on every search; safe to delete.
_Avoid_: cache, vector DB

**Default Results**:
The **Pending** and **Accepted** **Decision Records** a lookup returns unless **Rejected** or **Superseded** ones are asked for.

### Enforcement

**Reconciled**:
A **Project** whose repo files under its **Blocked Paths** have all been imported into the **Local DB** or deliberately left out. Only a Reconciled **Project** is enforced.
_Avoid_: synced, migrated

**Blocked Path**:
A repo path where a **Project**'s spec-driven framework keeps decisions, **Specs** or glossaries, which the **Enforcement Hooks** keep the **Agent** from reading or writing. Detected during reconciliation or learned from content; never hard-coded.
_Avoid_: ADR folder, protected path

**Enforcement Hooks**:
The Claude Code hooks, served by this server, that deny access to **Blocked Paths** and run **Lookup by Files**, redirecting the **Agent** to the ADR Hub tools. The hard layer, beside the instructions (the soft layer).
_Avoid_: guards, git hooks

### Context

**Project**:
The repository the **Agent** is working in, identified by its git remote.
_Avoid_: repo name, workspace

**Local DB**:
The MongoDB on the developer's laptop that holds the **Project**'s **Decision Records**, **Specs** and **Concept Glossary**. Kept in sync with the global hub by the Mac app, never by this server.
_Avoid_: cache, local storage

**Agent**:
A coding assistant (Claude Code, Cursor, …) connected to this server.
_Avoid_: model, LLM, bot
