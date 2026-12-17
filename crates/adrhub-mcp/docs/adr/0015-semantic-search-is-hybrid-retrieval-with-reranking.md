# Semantic Search is hybrid retrieval with Contexts and reranking

Lookup by Concept matched tags exactly and `list_adrs` matched a literal phrase, so a record was missed whenever the Agent's words were not the record's: "double payment" never found "idempotent charge", and "refunds" never found "refund". Both Semantic Search tools, `search_adrs` (free text) and `get_adrs_by_concept` (a Concept and its Aliases), now run one pipeline:

1. **Sections, with Contexts.** Each record is split into Sections indexed under its title and Concepts. A model that reads the whole record writes a one- or two-sentence Context for each Section (Contextual Retrieval, Anthropic 2024), indexed with it, so a short Section such as a Rule carries what it is about and terms it does not use itself. Contexts are written in the background by `claude -p`, which the Mac app already depends on, so there is no API key to manage; a record is searchable at once without them and gains them on a later search.
2. **Hybrid retrieval.** BM25 over the Sections (SQLite FTS5, Porter stemming) and nearest neighbours by embedding (BGE-small-en-v1.5, quantized, in sqlite-vec) each rank the Sections; each record's best rank in each list, plus for a Concept the list of records tagged with it, are fused with Reciprocal Rank Fusion (k = 60). RRF needs no tuning and no score calibration between BM25 and cosine distance.
3. **Reranking.** A cross-encoder (Jina Reranker v1 Turbo) reads the query with each of the 25 best fused records (title, Concepts, best Section's Context, problem, decision, Rules) and orders them by its 0-to-1 relevance, which every result shows.

Everything runs on the developer's Mac: the models through ONNX on the CPU (fastembed, about 210 MB, downloaded on first start), the index in `search-index.db` beside the Local DB. The index is derived from the Local DB, brought up to date on every search by Section hash, and safe to delete; Contexts are kept by Section hash, so an unchanged Section is never sent to the model twice.

An unknown Concept is still refused (ADR 0007); `search_adrs` is the way to search for an idea that is not one. Lookup by Concept now also returns records related by meaning but not tagged, marked as such and ranked below tagged ones of similar relevance; the limit (10 by default, at most 25) bounds how many.

## Considered Options

- **Exact tags plus a fuzzier Concept match** (stemming, edit distance, alias suggestions): rejected for now; it fixes spelling, not vocabulary, and still misses every record whose tags are incomplete.
- **Embeddings only**: rejected; dense retrieval misses exact identifiers (ADR IDs, function and crate names) that BM25 finds, and hybrid beats either alone on most BEIR datasets.
- **Weighted score fusion**: rejected; BM25 and cosine scores live on different scales, and a badly tuned weight does worse than one retriever.
- **An LLM reranker** (RankGPT style): rejected for the hot path; a local cross-encoder answers in milliseconds without a network call or usage cost.
- **Contexts written inline on search or on `create_adr`**: rejected; a model call per record takes seconds, and the server must never make a tool call wait on it.
- **The Anthropic API for Contexts**: rejected; it would need an API key the app does not otherwise have.

## Consequences

- The first start downloads the models; until they load, search ranks by BM25 alone and says so in its answer.
- Writing Contexts uses the developer's Claude sign-in: one `claude -p` call per new or changed record. `ADRHUB_CONTEXT_MODEL` picks a cheaper model; `ADRHUB_SEARCH_CONTEXT=off` turns Contexts off.
- Retrieval quality is not yet measured against a labelled set of queries; that is the next step before tuning anything.
