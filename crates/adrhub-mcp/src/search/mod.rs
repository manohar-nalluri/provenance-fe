//! Semantic Search: finds the Decision Records about a question or a Concept by meaning, not
//! by exact words. A hybrid retriever ranks every Section of the Project's records twice,
//! by BM25 over their words and by embedding similarity, and fuses the two rankings (with the
//! records tagged with the Concept, for a Concept) by Reciprocal Rank Fusion; a cross-encoder
//! then reranks the best records. Sections are indexed with a Context written by Claude
//! (Contextual Retrieval), so each one carries what its record is about.
//!
//! The Search Index is derived from the Local DB and brought up to date on every search; the
//! models load once, off the async workers.

mod chunk;
mod context;
mod fusion;
mod index;
mod models;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use mongodb::bson::oid::ObjectId;
use tokio::sync::mpsc;

pub use context::{ContextChoice, default_claude_program};
pub use index::IndexLocation;
pub use models::ModelChoice;

use crate::{
    config::{Backend, default_local_db_path},
    db::{Db, DbError},
    store::{self, AdrDoc, Status, concept_key},
};
use chunk::Section;
use context::Contextualizer;
use index::{Index, IndexError};
use models::Models;

/// How many Sections each retriever hands to fusion.
const CANDIDATES: usize = 50;
/// How many fused records the cross-encoder reranks.
const RERANK_POOL: usize = 25;
/// How many Sections are embedded in one call.
const EMBED_BATCH: usize = 32;
/// The longest text of a record given to the cross-encoder, in characters (its input is
/// 512 tokens; the start of a record says the most about it).
const MAX_RERANK_CHARS: usize = 2000;
/// The longest excerpt of a matched Section shown with a result, in characters.
const MAX_EXCERPT_CHARS: usize = 220;
/// The model that writes Contexts unless `ADRHUB_CONTEXT_MODEL` names another.
pub const DEFAULT_CONTEXT_MODEL: &str = "claude-opus-5-5";

/// How Semantic Search runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSettings {
    pub index: IndexLocation,
    pub models: ModelChoice,
    pub context: ContextChoice,
}

/// Where the local models are kept: `~/Library/Application Support/Provenance/models`.
pub fn default_models_dir() -> PathBuf {
    default_local_db_path().with_file_name("models")
}

impl Default for SearchSettings {
    /// The Search Index beside the Local DB, the local models, and Contexts written by
    /// [`DEFAULT_CONTEXT_MODEL`] through `claude -p`.
    fn default() -> Self {
        Self {
            index: IndexLocation::Beside,
            models: ModelChoice::Local { cache_dir: default_models_dir() },
            context: ContextChoice::ClaudeCli {
                program: default_claude_program(),
                model: DEFAULT_CONTEXT_MODEL.to_owned(),
            },
        }
    }
}

impl SearchSettings {
    /// An index in memory, the deterministic stand-in models and no Contexts: no download, no
    /// files, no `claude`.
    pub fn for_tests() -> Self {
        Self {
            index: IndexLocation::Memory,
            models: ModelChoice::Fake,
            context: ContextChoice::Off,
        }
    }

    /// The defaults, changed by `ADRHUB_SEARCH_INDEX` (the index file), `ADRHUB_MODELS_DIR`
    /// (where models are kept), `ADRHUB_CONTEXT_MODEL` (the model that writes Contexts) and
    /// `ADRHUB_SEARCH_CONTEXT=off` (no Contexts).
    pub fn from_env() -> Self {
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.trim().is_empty());
        let mut settings = Self::default();
        if let Some(path) = var("ADRHUB_SEARCH_INDEX") {
            settings.index = IndexLocation::File(PathBuf::from(path));
        }
        if let Some(dir) = var("ADRHUB_MODELS_DIR") {
            settings.models = ModelChoice::Local { cache_dir: PathBuf::from(dir) };
        }
        if let (Some(model), ContextChoice::ClaudeCli { model: m, .. }) =
            (var("ADRHUB_CONTEXT_MODEL"), &mut settings.context)
        {
            *m = model;
        }
        if var("ADRHUB_SEARCH_CONTEXT").is_some_and(|v| v.trim().eq_ignore_ascii_case("off")) {
            settings.context = ContextChoice::Off;
        }
        settings
    }

    /// The index file these settings name for a Local DB at `backend`, or `None` in memory.
    fn index_path(&self, backend: &Backend) -> Option<PathBuf> {
        match &self.index {
            IndexLocation::Memory => None,
            IndexLocation::File(path) => Some(path.clone()),
            IndexLocation::Beside => Some(match backend {
                Backend::File(db) => db.with_file_name("search-index.db"),
                Backend::Mongo { db, .. } => {
                    default_local_db_path().with_file_name(format!("search-index-{db}.db"))
                }
            }),
        }
    }
}

/// Why a search failed.
#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Index(#[from] IndexError),
    #[error("the search index could not be opened: {0}")]
    Unavailable(String),
}

/// What to search for.
#[derive(Debug, Clone)]
pub(crate) struct Request<'a> {
    /// What the records should be about, in words.
    pub query: &'a str,
    /// A Concept whose tagged records count as one more ranking in the fusion.
    pub tagged: Option<&'a str>,
    pub statuses: &'a [Status],
    pub limit: usize,
}

/// One record found.
#[derive(Debug, Clone)]
pub(crate) struct Hit {
    pub adr: AdrDoc,
    /// The cross-encoder's relevance, 0 to 1; `None` if reranking was not possible.
    pub relevance: Option<f32>,
    /// The part of the record that matched best and an excerpt of it.
    pub matched: Option<(&'static str, String)>,
}

/// The records found, most relevant first, and anything the Agent should know about how.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub hits: Vec<Hit>,
    pub notes: Vec<String>,
}

/// A record waiting for its Contexts.
struct Job {
    adr: AdrDoc,
}

/// Semantic Search over the Local DB's Decision Records. One per server.
pub(crate) struct SearchEngine {
    index: Result<Arc<Index>, String>,
    model_choice: ModelChoice,
    models: tokio::sync::OnceCell<Models>,
    contextualizer: Option<Arc<dyn Contextualizer>>,
    /// The Context writer's queue; started on first use.
    queue: Mutex<Option<mpsc::UnboundedSender<Job>>>,
    /// Records (by record hash) already sent for Contexts, so none is asked for twice.
    attempted: Mutex<HashSet<String>>,
    /// Keeps two searches from updating the index at once.
    refreshing: tokio::sync::Mutex<()>,
}

impl SearchEngine {
    pub fn new(settings: &SearchSettings, backend: &Backend) -> Self {
        let index = Index::open(settings.index_path(backend).as_ref())
            .map(Arc::new)
            .map_err(|e| e.to_string());
        if let Err(e) = &index {
            tracing::warn!("semantic search is unavailable: {e}");
        }
        let contextualizer: Option<Arc<dyn Contextualizer>> = match &settings.context {
            ContextChoice::Off => None,
            ContextChoice::ClaudeCli { program, model } => Some(Arc::new(context::ClaudeCli {
                program: program.clone(),
                model: model.clone(),
            })),
        };
        Self::with_parts(index, settings.models.clone(), contextualizer)
    }

    fn with_parts(
        index: Result<Arc<Index>, String>,
        model_choice: ModelChoice,
        contextualizer: Option<Arc<dyn Contextualizer>>,
    ) -> Self {
        Self {
            index,
            model_choice,
            models: tokio::sync::OnceCell::new(),
            contextualizer,
            queue: Mutex::new(None),
            attempted: Mutex::new(HashSet::new()),
            refreshing: tokio::sync::Mutex::new(()),
        }
    }

    /// Loads the models now, so the first search need not wait (and download) for them.
    pub async fn warm(&self) {
        if let Err(e) = self.models().await {
            tracing::warn!("semantic search will rank by keywords only until the models load: {e}");
        }
    }

    /// The models, loaded once; a failed load is tried again on the next call.
    async fn models(&self) -> Result<Models, String> {
        self.models
            .get_or_try_init(|| async {
                let choice = self.model_choice.clone();
                tokio::task::spawn_blocking(move || models::load(&choice))
                    .await
                    .map_err(|e| e.to_string())?
            })
            .await
            .cloned()
    }

    /// The Project's records that best match `request`, most relevant first.
    pub async fn search(
        &self,
        db: &Db,
        project_id: ObjectId,
        request: &Request<'_>,
    ) -> Result<Found, SearchError> {
        let adrs = store::all_adrs(db, project_id).await?;
        self.rank(&project_id.to_hex(), &adrs, request).await
    }

    /// Ranks `adrs` (all of one Project's records, `project` its id) against `request`.
    async fn rank(
        &self,
        project: &str,
        adrs: &[AdrDoc],
        request: &Request<'_>,
    ) -> Result<Found, SearchError> {
        let index = self.index.clone().map_err(SearchError::Unavailable)?;
        let mut found = Found::default();
        let models = match self.models().await {
            Ok(models) => Some(models),
            Err(e) => {
                found.notes.push(format!(
                    "The semantic models could not be loaded ({e}), so these results are ranked \
                     by keywords only and not reranked."
                ));
                None
            }
        };
        self.refresh(&index, project, adrs, models.as_ref(), &mut found.notes)
            .await?;

        // Retrieve: Sections by BM25 and by embedding similarity.
        let keyword = index.keyword(project, request.query, CANDIDATES)?;
        let mut dense = Vec::new();
        if let Some(models) = &models {
            let embedder = models.embedder.clone();
            let query = request.query.to_owned();
            match tokio::task::spawn_blocking(move || embedder.embed_query(&query)).await {
                Ok(Ok(vector)) => dense = index.nearest(project, &vector, CANDIDATES)?,
                Ok(Err(e)) => found.notes.push(format!("The query could not be embedded ({e}).")),
                Err(e) => found.notes.push(format!("The query could not be embedded ({e}).")),
            }
        }

        // Fuse, per record: its best Section's rank in each list, plus the tagged records.
        let mut best_section: HashMap<String, String> = HashMap::new();
        let mut per_record = |rows: &[(i64, String, String)]| -> Vec<String> {
            let mut order = Vec::new();
            for (_, adr_id, section) in rows {
                if !order.contains(adr_id) {
                    order.push(adr_id.clone());
                    best_section.entry(adr_id.clone()).or_insert_with(|| section.clone());
                }
            }
            order
        };
        let dense_order = per_record(&dense);
        let keyword_order = per_record(&keyword);
        let tagged_order: Vec<String> = match request.tagged.map(concept_key) {
            Some(key) => adrs
                .iter()
                .filter(|a| a.concepts.iter().any(|c| concept_key(c) == key))
                .map(|a| a.adr_id.clone())
                .collect(),
            None => Vec::new(),
        };
        let by_id: HashMap<&str, &AdrDoc> = adrs.iter().map(|a| (a.adr_id.as_str(), a)).collect();
        let pool: Vec<&AdrDoc> = fusion::rrf(&[keyword_order, dense_order, tagged_order])
            .into_iter()
            .filter_map(|(id, _)| by_id.get(id.as_str()).copied())
            .filter(|a| request.statuses.contains(&a.status))
            .take(RERANK_POOL)
            .collect();

        // Rerank the pool with the cross-encoder; without it, keep the fused order.
        let mut relevance: Vec<Option<f32>> = vec![None; pool.len()];
        if let (Some(models), false) = (&models, pool.is_empty()) {
            let reranker = models.reranker.clone();
            let query = request.query.to_owned();
            let documents: Vec<String> = pool
                .iter()
                .map(|a| {
                    let context = best_section
                        .get(&a.adr_id)
                        .and_then(|key| chunk::sections(a).into_iter().find(|s| &s.key == key))
                        .and_then(|s| index.context(&s.hash).ok().flatten());
                    rerank_document(a, context.as_deref())
                })
                .collect();
            match tokio::task::spawn_blocking(move || reranker.relevance(&query, &documents)).await
            {
                Ok(Ok(scores)) if scores.len() == pool.len() => {
                    relevance = scores.into_iter().map(Some).collect();
                }
                Ok(Ok(_)) => found.notes.push("The reranker gave a wrong number of scores.".into()),
                Ok(Err(e)) => found.notes.push(format!("The results could not be reranked ({e}).")),
                Err(e) => found.notes.push(format!("The results could not be reranked ({e}).")),
            }
        }
        let mut ranked: Vec<(usize, &AdrDoc, Option<f32>)> = pool
            .into_iter()
            .zip(relevance)
            .enumerate()
            .map(|(i, (adr, r))| (i, adr, r))
            .collect();
        ranked.sort_by(|a, b| {
            let score = |r: Option<f32>| r.unwrap_or(f32::NEG_INFINITY);
            score(b.2).total_cmp(&score(a.2)).then(a.0.cmp(&b.0))
        });
        found.hits = ranked
            .into_iter()
            .take(request.limit)
            .map(|(_, adr, relevance)| Hit {
                adr: adr.clone(),
                relevance,
                matched: best_section.get(&adr.adr_id).and_then(|key| excerpt(adr, key)),
            })
            .collect();
        Ok(found)
    }

    /// Brings the Project's part of the index up to date with `adrs`: (re)indexes changed
    /// Sections (with their Context once there is one), drops the Sections of records and
    /// parts that are gone, sends records without Contexts to the Context writer, and embeds
    /// every Section not yet embedded by the loaded model.
    async fn refresh(
        &self,
        index: &Index,
        project: &str,
        adrs: &[AdrDoc],
        models: Option<&Models>,
        notes: &mut Vec<String>,
    ) -> Result<(), SearchError> {
        let _one_at_a_time = self.refreshing.lock().await;
        let held = index.indexed(project)?;
        let mut kept = HashSet::new();
        for adr in adrs {
            let sections = chunk::sections(adr);
            let header = chunk::header(adr);
            let mut lacks_context = false;
            for section in &sections {
                let context = match self.contextualizer {
                    Some(_) => index.context(&section.hash)?,
                    None => None,
                };
                lacks_context |= self.contextualizer.is_some() && context.is_none();
                let existing = held.get(&(adr.adr_id.clone(), section.key.clone()));
                if let Some(row) = existing {
                    kept.insert(row.id);
                    if row.hash == section.hash && row.context == context {
                        continue;
                    }
                }
                let text = chunk::indexed_text(&header, section, context.as_deref());
                index.put(project, &adr.adr_id, &section.key, &section.hash, context.as_deref(), &text)?;
            }
            if lacks_context {
                self.ask_for_contexts(adr, &sections);
            }
        }
        let gone: Vec<i64> = held.values().map(|r| r.id).filter(|id| !kept.contains(id)).collect();
        index.remove(&gone)?;

        let Some(models) = models else { return Ok(()) };
        let embedder = models.embedder.clone();
        index.use_model(embedder.model_id(), embedder.dimensions())?;
        for batch in index.unembedded(project, embedder.model_id())?.chunks(EMBED_BATCH) {
            let texts: Vec<String> = batch.iter().map(|(_, text)| text.clone()).collect();
            let embedder = embedder.clone();
            let embedded = tokio::task::spawn_blocking(move || embedder.embed_passages(&texts))
                .await
                .map_err(|e| e.to_string())
                .and_then(|result| result);
            match embedded {
                Ok(vectors) => {
                    for ((id, _), vector) in batch.iter().zip(vectors) {
                        index.set_vector(*id, project, models.embedder.model_id(), &vector)?;
                    }
                }
                Err(e) => {
                    notes.push(format!(
                        "Some records could not be embedded ({e}); they are found by keywords only."
                    ));
                    break;
                }
            }
        }
        Ok(())
    }

    /// Queues `adr` for its Contexts unless it was queued before.
    fn ask_for_contexts(&self, adr: &AdrDoc, sections: &[Section]) {
        let (Some(writer), Ok(index)) = (&self.contextualizer, &self.index) else {
            return;
        };
        let fresh = self
            .attempted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(chunk::record_hash(adr, sections));
        if !fresh {
            return;
        }
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        let sender = queue.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::unbounded_channel();
            tokio::spawn(write_contexts(index.clone(), writer.clone(), receiver));
            sender
        });
        let _ = sender.send(Job { adr: adr.clone() });
    }
}

/// The Context writer: one record at a time, storing each record's Contexts by Section hash.
/// The next search indexes them.
async fn write_contexts(
    index: Arc<Index>,
    writer: Arc<dyn Contextualizer>,
    mut jobs: mpsc::UnboundedReceiver<Job>,
) {
    while let Some(Job { adr }) = jobs.recv().await {
        let sections = chunk::sections(&adr);
        match writer.contexts(&adr, &sections).await {
            Ok(found) => {
                let contexts: Vec<(String, String)> = sections
                    .iter()
                    .filter_map(|s| found.get(&s.key).map(|c| (s.hash.clone(), c.clone())))
                    .collect();
                if let Err(e) = index.store_contexts(&contexts) {
                    tracing::warn!("could not store the Contexts of {}: {e}", adr.adr_id);
                }
            }
            Err(e) => tracing::warn!("could not write Contexts for {}: {e}", adr.adr_id),
        }
    }
}

/// What the cross-encoder reads of a record: its title and Concepts, the Context of its
/// best-matching Section, its problem, decision and Rules, cut to [`MAX_RERANK_CHARS`].
fn rerank_document(adr: &AdrDoc, context: Option<&str>) -> String {
    let mut text = chunk::header(adr);
    if let Some(context) = context.map(str::trim).filter(|c| !c.is_empty()) {
        text.push('\n');
        text.push_str(context);
    }
    for part in [&adr.problem_statement, &adr.decisions_taken] {
        if !part.trim().is_empty() {
            text.push('\n');
            text.push_str(part.trim());
        }
    }
    for rule in &adr.rules {
        text.push_str("\n- ");
        text.push_str(rule.trim());
    }
    text.chars().take(MAX_RERANK_CHARS).collect()
}

/// The label and an excerpt of the Section `key` of `adr`.
fn excerpt(adr: &AdrDoc, key: &str) -> Option<(&'static str, String)> {
    let section = chunk::sections(adr).into_iter().find(|s| s.key == key)?;
    let flat = section.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return Some((section.label, String::new()));
    }
    let mut cut: String = flat.chars().take(MAX_EXCERPT_CHARS).collect();
    if cut.len() < flat.len() {
        cut.push('…');
    }
    Some((section.label, cut))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Duration;

    use futures_util::future::BoxFuture;
    use mongodb::bson::DateTime;

    use super::*;

    /// A Pending record with a title and problem statement and nothing else.
    pub(crate) fn adr(id: &str, title: &str, problem: &str) -> AdrDoc {
        AdrDoc {
            project_id: ObjectId::new(),
            adr_id: id.into(),
            status: Status::Pending,
            title: title.into(),
            problem_statement: problem.into(),
            decisions_taken: String::new(),
            alternate_decisions: String::new(),
            consequences: String::new(),
            affects: vec![],
            concepts: vec![],
            rules: vec![],
            rule_checks: vec![],
            spec: None,
            supersedes: vec![],
            superseded_by: None,
            created_by: "a@example.com".into(),
            updated_by: "a@example.com".into(),
            created_at: DateTime::now(),
            updated_at: DateTime::now(),
            pushed_at: None,
        }
    }

    fn engine(contextualizer: Option<Arc<dyn Contextualizer>>) -> SearchEngine {
        let index = Index::open(None).map(Arc::new).map_err(|e| e.to_string());
        SearchEngine::with_parts(index, ModelChoice::Fake, contextualizer)
    }

    fn request<'a>(query: &'a str, statuses: &'a [Status]) -> Request<'a> {
        Request { query, tagged: None, statuses, limit: 5 }
    }

    const LIVE: [Status; 2] = [Status::Pending, Status::Accepted];

    fn ids(found: &Found) -> Vec<&str> {
        found.hits.iter().map(|h| h.adr.adr_id.as_str()).collect()
    }

    fn corpus() -> Vec<AdrDoc> {
        let mut retry = adr("A_ADR_1_retry", "Retry card payments", "Charges time out.");
        retry.decisions_taken = "Retry with an idempotency key.".into();
        let mut logo = adr("A_ADR_2_logo", "Use the blue logo", "The brand changed.");
        logo.concepts = vec!["Branding".into()];
        let mut tax = adr("A_ADR_3_tax", "Round tax per line", "Totals were off by a cent.");
        tax.concepts = vec!["Tax Rounding".into()];
        vec![retry, logo, tax]
    }

    #[tokio::test]
    async fn the_record_that_matches_is_ranked_first_with_relevance_and_an_excerpt() {
        let found = engine(None)
            .rank("p", &corpus(), &request("retry the payment with an idempotency key", &LIVE))
            .await
            .unwrap();
        assert_eq!(ids(&found)[0], "A_ADR_1_retry", "{found:?}");
        let top = &found.hits[0];
        assert!(top.relevance.unwrap() > found.hits[1].relevance.unwrap_or(0.0));
        assert!(top.matched.is_some());
        assert!(found.notes.is_empty(), "{:?}", found.notes);
    }

    #[tokio::test]
    async fn statuses_and_the_limit_narrow_the_results() {
        let mut records = corpus();
        records[0].status = Status::Rejected;
        let found = engine(None)
            .rank("p", &records, &request("retry payments", &LIVE))
            .await
            .unwrap();
        assert!(!ids(&found).contains(&"A_ADR_1_retry"));
        let one = Request { limit: 1, ..request("retry payments", &[Status::Rejected]) };
        let found = engine(None).rank("p", &records, &one).await.unwrap();
        assert_eq!(ids(&found), ["A_ADR_1_retry"]);
    }

    #[tokio::test]
    async fn tagged_records_join_the_fusion_for_a_concept() {
        // No word of the query is in the tax record; only its tag brings it in first.
        let records = corpus();
        let engine = engine(None);
        let tagged = Request { tagged: Some("tax rounding"), ..request("cents", &LIVE) };
        let found = engine.rank("p", &records, &tagged).await.unwrap();
        assert_eq!(ids(&found)[0], "A_ADR_3_tax");
    }

    #[tokio::test]
    async fn changed_and_removed_records_are_reindexed() {
        let engine = engine(None);
        let mut records = corpus();
        engine.rank("p", &records, &request("logo", &LIVE)).await.unwrap();
        records[1].title = "Use the green emblem".into();
        records.remove(0);
        let found = engine.rank("p", &records, &request("emblem", &LIVE)).await.unwrap();
        assert_eq!(ids(&found)[0], "A_ADR_2_logo");
        let index = engine.index.as_ref().unwrap();
        let held = index.indexed("p").unwrap();
        assert!(held.keys().all(|(adr, _)| adr != "A_ADR_1_retry"));
        assert!(index.unembedded("p", "fake-hashing").unwrap().is_empty());
    }

    /// Answers every Section with the same Context, and counts calls.
    struct Fixed(&'static str, Mutex<usize>);

    impl Contextualizer for Fixed {
        fn contexts<'a>(
            &'a self,
            _adr: &'a AdrDoc,
            sections: &'a [Section],
        ) -> BoxFuture<'a, Result<HashMap<String, String>, String>> {
            *self.1.lock().unwrap() += 1;
            let out = sections.iter().map(|s| (s.key.clone(), self.0.to_owned())).collect();
            Box::pin(async move { Ok(out) })
        }
    }

    #[tokio::test]
    async fn contexts_are_written_once_in_the_background_and_indexed_by_the_next_search() {
        let writer = Arc::new(Fixed("About chargebacks and refunds.", Mutex::new(0)));
        let engine = engine(Some(writer.clone()));
        let records = corpus();
        // The first search indexes without Contexts and queues every record for them.
        engine.rank("p", &records, &request("chargebacks", &LIVE)).await.unwrap();

        // Wait for the writer to store the first record's Contexts.
        let index = engine.index.clone().unwrap();
        let hash = chunk::sections(&records[0])[0].hash.clone();
        for _ in 0..200 {
            if index.context(&hash).unwrap().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let second = engine.rank("p", &records, &request("chargebacks", &LIVE)).await.unwrap();
        assert!(!index.keyword("p", "chargebacks", 5).unwrap().is_empty());
        assert!(second.hits.iter().all(|h| h.relevance == Some(1.0)), "{second:?}");
        assert_eq!(*writer.1.lock().unwrap(), records.len(), "each record asked for once");
    }

    #[tokio::test]
    async fn without_an_index_search_says_so() {
        let engine = SearchEngine::with_parts(Err("disk full".into()), ModelChoice::Fake, None);
        let err = engine.rank("p", &corpus(), &request("x", &LIVE)).await.unwrap_err();
        assert!(err.to_string().contains("disk full"));
    }
}
