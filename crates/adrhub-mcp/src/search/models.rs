//! The two models of Semantic Search: an Embedder (text → vector, for dense retrieval) and a
//! Reranker (a cross-encoder that reads the query and a record together and scores them).
//! Locally they run on the CPU through ONNX (fastembed); tests use deterministic stand-ins.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use fastembed::{
    EmbeddingModel, RerankInitOptions, RerankerModel, TextEmbedding, TextInitOptions, TextRerank,
};
use sha2::{Digest, Sha256};

/// Turns text into unit-length vectors; similar meaning gives a small cosine distance.
pub(crate) trait Embedder: Send + Sync {
    /// Names the model; vectors from different models are never compared.
    fn model_id(&self) -> &str;
    fn dimensions(&self) -> usize;
    /// Vectors for indexed text, in order.
    fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String>;
    /// The vector for a search query.
    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String>;
}

/// Scores how well each document answers a query.
pub(crate) trait Reranker: Send + Sync {
    /// One relevance per document, in order, each between 0 and 1.
    fn relevance(&self, query: &str, documents: &[String]) -> Result<Vec<f32>, String>;
}

/// Which models Semantic Search runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelChoice {
    /// BGE-small-en-v1.5 (quantized) to embed and Jina Reranker v1 Turbo to rerank, on this
    /// Mac's CPU. Downloaded from Hugging Face into `cache_dir` on first use (about 200 MB).
    Local { cache_dir: PathBuf },
    /// Deterministic stand-ins with no download: hashed bag-of-words vectors and word-overlap
    /// relevance. For tests.
    Fake,
}

/// The loaded models.
#[derive(Clone)]
pub(crate) struct Models {
    pub embedder: Arc<dyn Embedder>,
    pub reranker: Arc<dyn Reranker>,
}

/// Loads `choice`; blocking (it may download and always reads model files), so run it off the
/// async workers.
pub(crate) fn load(choice: &ModelChoice) -> Result<Models, String> {
    match choice {
        ModelChoice::Fake => Ok(Models {
            embedder: Arc::new(HashingEmbedder),
            reranker: Arc::new(OverlapReranker),
        }),
        ModelChoice::Local { cache_dir } => {
            std::fs::create_dir_all(cache_dir)
                .map_err(|e| format!("could not create {}: {e}", cache_dir.display()))?;
            let embedder = TextEmbedding::try_new(
                TextInitOptions::new(EmbeddingModel::BGESmallENV15Q)
                    .with_cache_dir(cache_dir.clone())
                    .with_show_download_progress(false),
            )
            .map_err(|e| format!("could not load the embedding model: {e}"))?;
            let reranker = TextRerank::try_new(
                RerankInitOptions::new(RerankerModel::JINARerankerV1TurboEn)
                    .with_cache_dir(cache_dir.clone())
                    .with_show_download_progress(false),
            )
            .map_err(|e| format!("could not load the reranking model: {e}"))?;
            Ok(Models {
                embedder: Arc::new(LocalEmbedder(Mutex::new(embedder))),
                reranker: Arc::new(LocalReranker(Mutex::new(reranker))),
            })
        }
    }
}

/// BGE's instruction for short queries against longer passages (its model card).
const BGE_QUERY_INSTRUCTION: &str = "Represent this sentence for searching relevant passages: ";

struct LocalEmbedder(Mutex<TextEmbedding>);

impl Embedder for LocalEmbedder {
    fn model_id(&self) -> &str {
        "bge-small-en-v1.5-q"
    }

    fn dimensions(&self) -> usize {
        384
    }

    fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let mut model = self.0.lock().map_err(|_| "the embedding model is unusable".to_owned())?;
        model.embed(texts, None).map_err(|e| e.to_string())
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        let mut model = self.0.lock().map_err(|_| "the embedding model is unusable".to_owned())?;
        model
            .embed([format!("{BGE_QUERY_INSTRUCTION}{text}")], None)
            .map_err(|e| e.to_string())?
            .pop()
            .ok_or_else(|| "the embedding model returned nothing".to_owned())
    }
}

struct LocalReranker(Mutex<TextRerank>);

impl Reranker for LocalReranker {
    fn relevance(&self, query: &str, documents: &[String]) -> Result<Vec<f32>, String> {
        if documents.is_empty() {
            return Ok(Vec::new());
        }
        let mut model = self.0.lock().map_err(|_| "the reranking model is unusable".to_owned())?;
        let docs: Vec<&str> = documents.iter().map(String::as_str).collect();
        let results = model
            .rerank(query, docs, false, None)
            .map_err(|e| e.to_string())?;
        // The cross-encoder gives a logit per pair; the sigmoid makes it a 0..1 relevance.
        let mut relevance = vec![0.0; documents.len()];
        for result in results {
            if let Some(slot) = relevance.get_mut(result.index) {
                *slot = 1.0 / (1.0 + (-result.score).exp());
            }
        }
        Ok(relevance)
    }
}

/// The words of `text`, lowercased: runs of letters and digits.
pub(crate) fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Feature hashing: each word adds ±1 to one of 384 dimensions. Words in common give a
/// small distance; meaning does not.
struct HashingEmbedder;

impl HashingEmbedder {
    fn vector(text: &str) -> Vec<f32> {
        let mut v = vec![0.0f32; 384];
        for word in words(text) {
            let hash = Sha256::digest(word.as_bytes());
            let slot = usize::from(u16::from_le_bytes([hash[0], hash[1]])) % v.len();
            v[slot] += if hash[2] & 1 == 0 { 1.0 } else { -1.0 };
        }
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            v.iter_mut().for_each(|x| *x /= norm);
        }
        v
    }
}

impl Embedder for HashingEmbedder {
    fn model_id(&self) -> &str {
        "fake-hashing"
    }

    fn dimensions(&self) -> usize {
        384
    }

    fn embed_passages(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        Ok(texts.iter().map(|t| Self::vector(t)).collect())
    }

    fn embed_query(&self, text: &str) -> Result<Vec<f32>, String> {
        Ok(Self::vector(text))
    }
}

/// The share of the query's distinct words that the document contains.
struct OverlapReranker;

impl Reranker for OverlapReranker {
    fn relevance(&self, query: &str, documents: &[String]) -> Result<Vec<f32>, String> {
        let mut wanted = words(query);
        wanted.sort();
        wanted.dedup();
        Ok(documents
            .iter()
            .map(|doc| {
                if wanted.is_empty() {
                    return 0.0;
                }
                let have: std::collections::HashSet<String> = words(doc).into_iter().collect();
                wanted.iter().filter(|w| have.contains(*w)).count() as f32 / wanted.len() as f32
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_vectors_are_unit_length_and_closer_for_shared_words() {
        let models = load(&ModelChoice::Fake).unwrap();
        let e = &models.embedder;
        let v = e
            .embed_passages(&["retry the payment".into(), "render the logo".into()])
            .unwrap();
        let q = e.embed_query("payment retry").unwrap();
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        assert!((dot(&v[0], &v[0]) - 1.0).abs() < 1e-5);
        assert!(dot(&q, &v[0]) > dot(&q, &v[1]));
    }

    #[test]
    fn fake_relevance_is_the_share_of_query_words_found() {
        let models = load(&ModelChoice::Fake).unwrap();
        let r = models
            .reranker
            .relevance("tax rounding", &["Rounding of tax".into(), "Tax only".into(), "none".into()])
            .unwrap();
        assert_eq!(r, [1.0, 0.5, 0.0]);
    }

    /// Downloads the real models (about 200 MB) and checks that they find a record by meaning
    /// when it shares no words with the query. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn local_models_match_by_meaning() {
        let dir = std::env::var_os("ADRHUB_MODELS_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("adrhub-models"));
        let models = load(&ModelChoice::Local { cache_dir: dir }).unwrap();
        let docs = vec![
            "Card charges are retried with an idempotency key so a customer is never billed twice."
                .to_owned(),
            "The marketing site uses a dark theme with the brand colours.".to_owned(),
        ];
        let q = "avoid double payments when the payment provider times out";
        let v = models.embedder.embed_passages(&docs).unwrap();
        let qv = models.embedder.embed_query(q).unwrap();
        let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
        assert!(dot(&qv, &v[0]) > dot(&qv, &v[1]));
        let r = models.reranker.relevance(q, &docs).unwrap();
        assert!(r[0] > r[1], "{r:?}");
    }
}
