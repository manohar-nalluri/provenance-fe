Status: pending

id: Manohar-ADR-005

title: Reach Agents over the Agent Client Protocol beside the headless Connection, and retire headless once ACP proves stable

Affects: crates/adrhub-agent/, crates/adrhub-app/src/agent_services.rs, crates/adrhub-app/src/features/chat/, crates/adrhub-app/src/features/conflicts/

Concepts: Connection, Access level, Import conflict, Conflict

Problem statement: The app can only run Claude Code, through its headless stream-json mode (Manohar-ADR-001). Users want to use other Agents, such as Codex and Antigravity. Each has its own command line and output format, so supporting them one by one would mean one driver per Agent.

Decisions taken: Add a second Connection that speaks the Agent Client Protocol (ACP), version 1, through the official `agent-client-protocol` crate, behind the same Agent interface that Chat, Sync conflicts and reconciliation already use. One app-wide choice in the app's Settings picks the Agent for new Conversations and, for Claude Code, the Connection, which defaults to Headless; a Conversation stays on the Connection it started with. Agents arrive in this order: Claude Code, Antigravity, Codex. Every Conversation records its Access level; Read-only is the only one built. An Agent is offered only after a contract test proves that it cannot write files or read outside the Project. The app sets the Agent's permission mode to "ask" and confirms it before the first message, refuses every request itself, and judges every path in a request with symlinks resolved. Over ACP a Task never asks Questions: what it cannot decide becomes an Import conflict. Failures are retried on ACP only, a limited number of times; the app never falls back to headless by itself. The Claude adapter is a pinned, checksum-verified download that runs the User's own `claude`.

Alternate decisions: Replacing headless at once was rejected because a protocol problem would take Chat, Sync conflicts and reconciliation down together. Separate ACP versions of each feature were rejected because everything would be built twice. Falling back to headless on failure was rejected because it hides ACP's faults during the experiment and can spend usage twice. Accepting prompt instructions as the read-only limit was rejected because the Agent can ignore them. Carrying Questions over to ACP was rejected for now because nothing in the app can answer them.

Consequences: Manohar-ADR-001 rejected building two drivers up front; this amends that point, and the rest of it still governs the headless Connection. Its billing risk remains: the Claude adapter runs on the Claude Agent SDK. Two Connections must be maintained until headless is retired, which needs all three of: ACP passes the same behaviour tests, two weeks as the team's default without switching back, and no unfinished headless Tasks. The prototype showed the Claude adapter starting in "auto" mode and reading a file outside the Project without asking, so the mode check is a safety requirement. Guardrails and Enforcement Hooks still cover Claude Code only. Ticket work, with a sandbox and an editing Access level, needs its own ADR.

Superseded: none

Superseded by: none

Rules: Never send a message over ACP before the permission mode is confirmed as "ask". Never offer an Agent that has not passed the contract test. Never read or store an Agent's credentials. Never switch a Conversation's Connection. Never fall back to headless automatically.

Project: provenance-fe (.git)

Spec: .scratch/acp-connection/spec.md
