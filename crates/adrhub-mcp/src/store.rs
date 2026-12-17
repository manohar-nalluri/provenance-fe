//! Local DB access. Collections and fields follow the hub's schema (provenance-be); `glossary`
//! uses the shape proposed to the backend developer.

use std::time::Duration;

use futures_util::TryStreamExt;
use mongodb::{
    ClientSession, Database, IndexModel,
    bson::{DateTime, Document, doc, oid::ObjectId},
    error::{ErrorKind, TRANSIENT_TRANSACTION_ERROR, WriteFailure},
    options::{Collation, CollationStrength, IndexOptions},
};
use serde::{Deserialize, Serialize};

use crate::ids;

pub const PROJECTS: &str = "projects";
pub const GLOSSARY: &str = "glossary";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDoc {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub identifier: String,
}

/// One Concept of a Project and its Aliases.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConceptDoc {
    pub project_id: ObjectId,
    pub concept: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub created_by: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

pub async fn find_project(
    db: &Database,
    identifier: &str,
) -> Result<Option<ProjectDoc>, mongodb::error::Error> {
    db.collection::<ProjectDoc>(PROJECTS)
        .find_one(doc! { "identifier": identifier })
        .await
}

/// The Project's Concepts, sorted by name.
pub async fn concepts(
    db: &Database,
    project_id: ObjectId,
) -> Result<Vec<ConceptDoc>, mongodb::error::Error> {
    let mut concepts: Vec<ConceptDoc> = db
        .collection::<ConceptDoc>(GLOSSARY)
        .find(doc! { "project_id": project_id })
        .await?
        .try_collect()
        .await?;
    concepts.sort_by_key(|c| c.concept.to_lowercase());
    Ok(concepts)
}

pub const ADRS: &str = "adrs";

/// Where a Decision Record stands (the backend's lowercase values).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Accepted,
    Rejected,
    Superseded,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Accepted => "accepted",
            Status::Rejected => "rejected",
            Status::Superseded => "superseded",
        }
    }
}

/// A Decision Record as stored in `adrs`: the backend's ADR document as-is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdrDoc {
    pub project_id: ObjectId,
    pub adr_id: String,
    pub status: Status,
    pub title: String,
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub affects: Vec<String>,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    /// Spec ID of the linked Spec.
    pub spec: Option<String>,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

/// Creates the indexes the server relies on. Idempotent. An index the backend already made
/// with other options is left as it is.
pub async fn ensure_indexes(db: &Database) -> Result<(), mongodb::error::Error> {
    let unique = || IndexOptions::builder().unique(true);
    let indexes = [
        (
            ADRS,
            IndexModel::builder()
                .keys(doc! { "project_id": 1, "adr_id": 1 })
                .options(unique().build())
                .build(),
        ),
        (
            GLOSSARY,
            IndexModel::builder()
                .keys(doc! { "project_id": 1, "concept": 1 })
                .options(
                    unique()
                        .collation(
                            Collation::builder()
                                .locale("en")
                                .strength(CollationStrength::Secondary)
                                .build(),
                        )
                        .build(),
                )
                .build(),
        ),
    ];
    for (collection, index) in indexes {
        match db
            .collection::<Document>(collection)
            .create_index(index)
            .await
        {
            Ok(_) => {}
            Err(e) if matches!(command_code(&e), Some(85 | 86)) => {
                tracing::warn!("keeping the existing index on {collection}: {e}");
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub async fn find_adr(
    db: &Database,
    project_id: ObjectId,
    adr_id: &str,
) -> Result<Option<AdrDoc>, mongodb::error::Error> {
    db.collection::<AdrDoc>(ADRS)
        .find_one(doc! { "project_id": project_id, "adr_id": adr_id })
        .await
}

/// A Decision Record to create, already validated. The server fills in the rest.
#[derive(Debug, Clone)]
pub struct NewAdr {
    pub functional_name: String,
    pub title: String,
    pub problem_statement: String,
    pub decisions_taken: String,
    pub alternate_decisions: String,
    pub consequences: String,
    pub affects: Vec<String>,
    pub concepts: Vec<String>,
    pub rules: Vec<String>,
    pub spec: Option<String>,
}

/// Why a create failed.
#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error(transparent)]
    Db(#[from] mongodb::error::Error),
    #[error("gave up after {0} attempts")]
    Contention(u32),
}

/// Attempts before a create that keeps colliding with concurrent creates gives up.
const CREATE_ATTEMPTS: u32 = 10;

/// Mints the next ADR ID for `email` and inserts the record as Pending, adding any new
/// Concepts to the glossary, in one transaction. A transaction that collides with a
/// concurrent create (same ADR ID or Concept) is retried with a recomputed ID.
pub async fn create_adr(
    db: &Database,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
) -> Result<AdrDoc, CreateError> {
    for attempt in 0..CREATE_ATTEMPTS {
        let mut session = db.client().start_session().await?;
        session.start_transaction().await?;
        let outcome = match insert_adr(db, &mut session, project_id, email, new).await {
            Ok(adr) => session.commit_transaction().await.map(|()| adr),
            Err(e) => {
                let _ = session.abort_transaction().await;
                Err(e)
            }
        };
        match outcome {
            Ok(adr) => return Ok(adr),
            Err(e) if is_collision(&e) => {
                tracing::debug!(attempt, "create_adr collided, retrying: {e}");
                tokio::time::sleep(Duration::from_millis(5 * u64::from(attempt + 1))).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(CreateError::Contention(CREATE_ATTEMPTS))
}

async fn insert_adr(
    db: &Database,
    session: &mut ClientSession,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
) -> Result<AdrDoc, mongodb::error::Error> {
    let prefix = ids::prefix(&ids::author_hash(email), ids::Kind::Adr);
    let adrs = db.collection::<AdrDoc>(ADRS);
    let filter = doc! {
        "project_id": project_id,
        "adr_id": { "$regex": format!("^{}", regex_escape(&prefix)) },
    };
    let mine: Vec<AdrDoc> = adrs
        .find(filter)
        .session(&mut *session)
        .await?
        .stream(&mut *session)
        .try_collect()
        .await?;
    let number = mine
        .iter()
        .filter_map(|a| ids::number(&a.adr_id, &prefix))
        .max()
        .unwrap_or(0)
        + 1;

    let concepts = ensure_concepts(db, session, project_id, email, &new.concepts).await?;
    let now = DateTime::now();
    let adr = AdrDoc {
        project_id,
        adr_id: ids::mint(&prefix, number, &new.functional_name),
        status: Status::Pending,
        title: new.title.clone(),
        problem_statement: new.problem_statement.clone(),
        decisions_taken: new.decisions_taken.clone(),
        alternate_decisions: new.alternate_decisions.clone(),
        consequences: new.consequences.clone(),
        affects: new.affects.clone(),
        concepts,
        rules: new.rules.clone(),
        spec: new.spec.clone(),
        supersedes: Vec::new(),
        superseded_by: None,
        created_by: email.to_owned(),
        updated_by: email.to_owned(),
        created_at: now,
        updated_at: now,
    };
    adrs.insert_one(&adr).session(&mut *session).await?;
    Ok(adr)
}

/// Resolves each requested name to the glossary's Concept (by name, then by Alias, ignoring
/// case and spacing) and adds the ones that don't exist. Returns the glossary's names, deduplicated.
async fn ensure_concepts(
    db: &Database,
    session: &mut ClientSession,
    project_id: ObjectId,
    email: &str,
    requested: &[String],
) -> Result<Vec<String>, mongodb::error::Error> {
    let glossary = db.collection::<ConceptDoc>(GLOSSARY);
    let mut known: Vec<ConceptDoc> = glossary
        .find(doc! { "project_id": project_id })
        .session(&mut *session)
        .await?
        .stream(&mut *session)
        .try_collect()
        .await?;

    let mut resolved: Vec<String> = Vec::new();
    for name in requested {
        let key = concept_key(name);
        let existing = known
            .iter()
            .find(|c| concept_key(&c.concept) == key)
            .or_else(|| {
                known
                    .iter()
                    .find(|c| c.aliases.iter().any(|a| concept_key(a) == key))
            });
        let canonical = match existing {
            Some(c) => c.concept.clone(),
            None => {
                let now = DateTime::now();
                let concept = ConceptDoc {
                    project_id,
                    concept: tidy_concept(name),
                    aliases: Vec::new(),
                    created_by: email.to_owned(),
                    created_at: now,
                    updated_at: now,
                };
                glossary.insert_one(&concept).session(&mut *session).await?;
                let name = concept.concept.clone();
                known.push(concept);
                name
            }
        };
        if !resolved.contains(&canonical) {
            resolved.push(canonical);
        }
    }
    Ok(resolved)
}

/// How Concept and Alias names are compared: trimmed, inner spacing collapsed, lowercased.
pub fn concept_key(name: &str) -> String {
    tidy_concept(name).to_lowercase()
}

/// A Concept name as stored: trimmed, inner spacing collapsed.
fn tidy_concept(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn regex_escape(text: &str) -> String {
    text.chars()
        .flat_map(|c| {
            let escape = !c.is_ascii_alphanumeric() && c != '_';
            escape.then_some('\\').into_iter().chain([c])
        })
        .collect()
}

/// A concurrent create got there first: a duplicate key, or a transaction write conflict.
fn is_collision(e: &mongodb::error::Error) -> bool {
    e.contains_label(TRANSIENT_TRANSACTION_ERROR) || command_code(e) == Some(11000)
}

fn command_code(e: &mongodb::error::Error) -> Option<i32> {
    match &*e.kind {
        ErrorKind::Command(c) => Some(c.code),
        ErrorKind::Write(WriteFailure::WriteError(w)) => Some(w.code),
        _ => None,
    }
}
