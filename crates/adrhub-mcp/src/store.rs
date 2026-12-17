//! Local DB access. Collections and fields follow the hub's schema (provenance-be); `glossary`
//! uses the shape proposed to the backend developer.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};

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
    pub const ALL: [Status; 4] = [
        Status::Pending,
        Status::Accepted,
        Status::Rejected,
        Status::Superseded,
    ];

    /// The status named `name`, ignoring case and surrounding spaces.
    pub fn parse(name: &str) -> Option<Status> {
        let name = name.trim();
        Status::ALL
            .into_iter()
            .find(|s| s.as_str().eq_ignore_ascii_case(name))
    }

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
            SPECS,
            IndexModel::builder()
                .keys(doc! { "project_id": 1, "spec_id": 1 })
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

/// The statuses a lookup returns: Default Results (Pending, Accepted), widened by the flags.
pub fn result_statuses(include_rejected: bool, include_superseded: bool) -> Vec<Status> {
    let mut statuses = vec![Status::Pending, Status::Accepted];
    if include_rejected {
        statuses.push(Status::Rejected);
    }
    if include_superseded {
        statuses.push(Status::Superseded);
    }
    statuses
}

/// The Project's Decision Records with one of `statuses`, tagged with `concept` (compared as
/// `concept_key`), oldest first.
pub async fn adrs_by_concept(
    db: &Database,
    project_id: ObjectId,
    concept: &str,
    statuses: &[Status],
) -> Result<Vec<AdrDoc>, mongodb::error::Error> {
    let key = concept_key(concept);
    let statuses: Vec<&str> = statuses.iter().map(|s| s.as_str()).collect();
    let all: Vec<AdrDoc> = db
        .collection::<AdrDoc>(ADRS)
        .find(doc! { "project_id": project_id, "status": { "$in": statuses } })
        .sort(doc! { "created_at": 1, "adr_id": 1 })
        .await?
        .try_collect()
        .await?;
    Ok(all
        .into_iter()
        .filter(|a| a.concepts.iter().any(|c| concept_key(c) == key))
        .collect())
}

/// The Project's Decision Records with one of `statuses` whose Affects cover any of `paths`
/// (repo-relative), each once, oldest first.
pub async fn adrs_for_files(
    db: &Database,
    project_id: ObjectId,
    paths: &[String],
    statuses: &[Status],
) -> Result<Vec<AdrDoc>, mongodb::error::Error> {
    let statuses: Vec<&str> = statuses.iter().map(|s| s.as_str()).collect();
    let all: Vec<AdrDoc> = db
        .collection::<AdrDoc>(ADRS)
        .find(doc! { "project_id": project_id, "status": { "$in": statuses } })
        .sort(doc! { "created_at": 1, "adr_id": 1 })
        .await?
        .try_collect()
        .await?;
    Ok(all
        .into_iter()
        .filter(|a| {
            a.affects
                .iter()
                .any(|entry| paths.iter().any(|path| covers(entry, path)))
        })
        .collect())
}

/// What `list_adrs` narrows the Project's Decision Records by.
#[derive(Debug, Clone)]
pub struct ListFilter {
    /// Matched literally and ignoring case in the title, problem statement and decisions taken.
    pub query: Option<String>,
    /// A glossary Concept name, compared as `concept_key`.
    pub concept: Option<String>,
    /// Only records created by this git email (ignoring case, as the author hash does).
    pub author: Option<String>,
    pub statuses: Vec<Status>,
    pub limit: usize,
}

/// The Project's Decision Records matching `filter`, newest first, at most `filter.limit` of
/// them, and how many matched in total.
pub async fn list_adrs(
    db: &Database,
    project_id: ObjectId,
    filter: &ListFilter,
) -> Result<(Vec<AdrDoc>, usize), mongodb::error::Error> {
    let statuses: Vec<&str> = filter.statuses.iter().map(|s| s.as_str()).collect();
    let mut query = doc! { "project_id": project_id, "status": { "$in": statuses } };
    if let Some(email) = &filter.author {
        let exact = format!("^{}$", regex_escape(email.trim()));
        query.insert("created_by", doc! { "$regex": exact, "$options": "i" });
    }
    if let Some(text) = &filter.query {
        let pattern = doc! { "$regex": regex_escape(text), "$options": "i" };
        query.insert(
            "$or",
            ["title", "problem_statement", "decisions_taken"]
                .iter()
                .map(|field| doc! { *field: pattern.clone() })
                .collect::<Vec<_>>(),
        );
    }
    if let Some(concept) = &filter.concept {
        // Matches as `concept_key` does: ignoring case, outer spaces and inner spacing.
        let words: Vec<String> = concept.split_whitespace().map(regex_escape).collect();
        let exact = format!(r"^\s*{}\s*$", words.join(r"\s+"));
        query.insert("concepts", doc! { "$regex": exact, "$options": "i" });
    }
    let adrs = db.collection::<AdrDoc>(ADRS);
    let total = adrs.count_documents(query.clone()).await?;
    let page: Vec<AdrDoc> = adrs
        .find(query)
        .sort(doc! { "created_at": -1, "adr_id": -1 })
        .limit(i64::try_from(filter.limit).unwrap_or(i64::MAX))
        .await?
        .try_collect()
        .await?;
    Ok((page, usize::try_from(total).unwrap_or(usize::MAX)))
}

/// Whether an Affects entry covers a repo-relative path: they are equal, or the path lies
/// beneath the entry. Trailing slashes (and a leading `./`) on the entry are ignored; no globs.
pub fn covers(entry: &str, path: &str) -> bool {
    let entry = entry.trim();
    let entry = entry
        .strip_prefix("./")
        .unwrap_or(entry)
        .trim_end_matches('/');
    !entry.is_empty()
        && (path == entry
            || path
                .strip_prefix(entry)
                .is_some_and(|rest| rest.starts_with('/')))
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
    /// ADR IDs this record Supersedes (deduplicated).
    pub supersedes: Vec<String>,
}

/// Why a create failed.
#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error(transparent)]
    Db(#[from] mongodb::error::Error),
    #[error("gave up after {0} attempts")]
    Contention(u32),
    /// A record named in `supersedes` does not exist in the Project.
    #[error("{0} not found")]
    TargetMissing(String),
    /// A record named in `supersedes` is already Superseded by `by`.
    #[error("{id} already superseded by {by}")]
    TargetSuperseded { id: String, by: String },
    /// The cited Spec ID does not exist in the Project.
    #[error("spec {0} not found")]
    SpecMissing(String),
    /// The record named in an import's `superseded_by` does not exist in the Project.
    #[error("{0} not found")]
    ReplacerMissing(String),
}

impl From<TxError> for CreateError {
    fn from(e: TxError) -> Self {
        match e {
            TxError::Db(e) => CreateError::Db(e),
            TxError::TargetMissing(id) => CreateError::TargetMissing(id),
            TxError::TargetSuperseded { id, by } => CreateError::TargetSuperseded { id, by },
            TxError::SpecMissing(id) => CreateError::SpecMissing(id),
            TxError::ReplacerMissing(id) => CreateError::ReplacerMissing(id),
        }
    }
}

/// What can go wrong inside the create transaction; anything aborts it.
#[derive(Debug)]
enum TxError {
    Db(mongodb::error::Error),
    TargetMissing(String),
    TargetSuperseded { id: String, by: String },
    SpecMissing(String),
    ReplacerMissing(String),
}

impl From<mongodb::error::Error> for TxError {
    fn from(e: mongodb::error::Error) -> Self {
        TxError::Db(e)
    }
}

/// Attempts before a create that keeps colliding with concurrent creates gives up.
const CREATE_ATTEMPTS: u32 = 10;

/// Mints the next ADR ID for `email` and inserts the record as Pending, Superseding its
/// targets and adding any new Concepts to the glossary, all in one transaction (ADR 0003): any
/// failure leaves the Local DB unchanged. A transaction that collides with a concurrent create
/// (same ADR ID, Concept or target) is retried with a recomputed ID.
pub async fn create_adr(
    db: &Database,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
) -> Result<AdrDoc, CreateError> {
    create_in_transaction(db, project_id, email, new, None).await
}

/// How a record created by reconciliation enters the Local DB: in the status its ADR file
/// records, rather than Pending, and possibly already replaced by a record that is there.
#[derive(Debug, Clone)]
pub struct Import {
    /// The status the ADR file records (Pending, Accepted or Rejected).
    pub status: Status,
    /// A record already in the Local DB that replaces this one.
    pub superseded_by: Option<String>,
}

/// Creates a record from one of the repo's ADR files during reconciliation, like
/// [`create_adr`] but in its recorded status. When `superseded_by` names a record, the new one
/// is created Superseded by it and that record lists it in `supersedes`, so the Supersede
/// Chain links both ways (the reconciliation exception to ADR 0004: only that link is added).
pub async fn import_adr(
    db: &Database,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
    import: &Import,
) -> Result<AdrDoc, CreateError> {
    create_in_transaction(db, project_id, email, new, Some(import)).await
}

async fn create_in_transaction(
    db: &Database,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
    import: Option<&Import>,
) -> Result<AdrDoc, CreateError> {
    for attempt in 0..CREATE_ATTEMPTS {
        let mut session = db.client().start_session().await?;
        session.start_transaction().await?;
        let outcome = match insert_adr(db, &mut session, project_id, email, new, import).await {
            Ok(adr) => session
                .commit_transaction()
                .await
                .map(|()| adr)
                .map_err(TxError::from),
            Err(e) => {
                let _ = session.abort_transaction().await;
                Err(e)
            }
        };
        match outcome {
            Ok(adr) => return Ok(adr),
            Err(TxError::Db(e)) if is_collision(&e) => {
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
    import: Option<&Import>,
) -> Result<AdrDoc, TxError> {
    let adrs = db.collection::<AdrDoc>(ADRS);
    // Check the cited Spec and every target before writing anything.
    if let Some(spec) = &new.spec {
        db.collection::<SpecDoc>(SPECS)
            .find_one(doc! { "project_id": project_id, "spec_id": spec })
            .session(&mut *session)
            .await?
            .ok_or_else(|| TxError::SpecMissing(spec.clone()))?;
    }
    for target in &new.supersedes {
        let found = adrs
            .find_one(doc! { "project_id": project_id, "adr_id": target })
            .session(&mut *session)
            .await?
            .ok_or_else(|| TxError::TargetMissing(target.clone()))?;
        if found.status == Status::Superseded || found.superseded_by.is_some() {
            return Err(TxError::TargetSuperseded {
                id: target.clone(),
                by: found
                    .superseded_by
                    .unwrap_or_else(|| "an unknown record".to_owned()),
            });
        }
    }

    let replacer = import.and_then(|i| i.superseded_by.clone());
    if let Some(replacer) = &replacer {
        adrs.find_one(doc! { "project_id": project_id, "adr_id": replacer })
            .session(&mut *session)
            .await?
            .ok_or_else(|| TxError::ReplacerMissing(replacer.clone()))?;
    }

    let prefix = ids::prefix(&ids::author_hash(email), ids::Kind::Adr);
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
        status: match import {
            None => Status::Pending,
            Some(_) if replacer.is_some() => Status::Superseded,
            Some(i) => i.status,
        },
        title: new.title.clone(),
        problem_statement: new.problem_statement.clone(),
        decisions_taken: new.decisions_taken.clone(),
        alternate_decisions: new.alternate_decisions.clone(),
        consequences: new.consequences.clone(),
        affects: new.affects.clone(),
        concepts,
        rules: new.rules.clone(),
        spec: new.spec.clone(),
        supersedes: new.supersedes.clone(),
        superseded_by: replacer.clone(),
        created_by: email.to_owned(),
        updated_by: email.to_owned(),
        created_at: now,
        updated_at: now,
    };
    adrs.insert_one(&adr).session(&mut *session).await?;

    if let Some(replacer) = &replacer {
        adrs.update_one(
            doc! { "project_id": project_id, "adr_id": replacer },
            doc! {
                "$push": { "supersedes": &adr.adr_id },
                "$set": { "updated_by": email, "updated_at": now },
            },
        )
        .session(&mut *session)
        .await?;
    }

    for target in &new.supersedes {
        // The status guard makes a concurrent Supersede of the same target lose cleanly.
        let updated = adrs
            .update_one(
                doc! {
                    "project_id": project_id,
                    "adr_id": target,
                    "status": { "$ne": Status::Superseded.as_str() },
                },
                doc! { "$set": {
                    "status": Status::Superseded.as_str(),
                    "superseded_by": &adr.adr_id,
                    "updated_by": email,
                    "updated_at": now,
                } },
            )
            .session(&mut *session)
            .await?;
        if updated.matched_count != 1 {
            return Err(TxError::TargetMissing(target.clone()));
        }
    }
    Ok(adr)
}

pub const SPECS: &str = "specs";

/// A Spec as stored in `specs` (the shape proposed to the backend developer).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpecDoc {
    pub project_id: ObjectId,
    pub spec_id: String,
    pub title: String,
    /// Markdown.
    pub content: String,
    pub created_by: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
}

/// A Spec to create, already validated.
#[derive(Debug, Clone)]
pub struct NewSpec {
    pub functional_name: String,
    pub title: String,
    pub content: String,
}

pub async fn find_spec(
    db: &Database,
    project_id: ObjectId,
    spec_id: &str,
) -> Result<Option<SpecDoc>, mongodb::error::Error> {
    db.collection::<SpecDoc>(SPECS)
        .find_one(doc! { "project_id": project_id, "spec_id": spec_id })
        .await
}

/// The Project's Specs whose title or content contains `query` (literally, ignoring case),
/// newest first, at most `limit` of them, and how many matched in total.
pub async fn list_specs(
    db: &Database,
    project_id: ObjectId,
    query: Option<&str>,
    limit: usize,
) -> Result<(Vec<SpecDoc>, usize), mongodb::error::Error> {
    let mut filter = doc! { "project_id": project_id };
    if let Some(text) = query {
        let pattern = doc! { "$regex": regex_escape(text), "$options": "i" };
        filter.insert(
            "$or",
            vec![
                doc! { "title": pattern.clone() },
                doc! { "content": pattern },
            ],
        );
    }
    let specs = db.collection::<SpecDoc>(SPECS);
    let total = specs.count_documents(filter.clone()).await?;
    let page: Vec<SpecDoc> = specs
        .find(filter)
        .sort(doc! { "created_at": -1, "spec_id": -1 })
        .limit(i64::try_from(limit).unwrap_or(i64::MAX))
        .await?
        .try_collect()
        .await?;
    Ok((page, usize::try_from(total).unwrap_or(usize::MAX)))
}

/// Mints the next Spec ID for `email` (a counter separate from ADRs) and inserts the Spec. The
/// unique index on (Project, Spec ID) catches a concurrent create; the ID is then recomputed.
pub async fn create_spec(
    db: &Database,
    project_id: ObjectId,
    email: &str,
    new: &NewSpec,
) -> Result<SpecDoc, CreateError> {
    let specs = db.collection::<SpecDoc>(SPECS);
    let prefix = ids::prefix(&ids::author_hash(email), ids::Kind::Spec);
    for attempt in 0..CREATE_ATTEMPTS {
        let filter = doc! {
            "project_id": project_id,
            "spec_id": { "$regex": format!("^{}", regex_escape(&prefix)) },
        };
        let mine: Vec<SpecDoc> = specs.find(filter).await?.try_collect().await?;
        let number = mine
            .iter()
            .filter_map(|s| ids::number(&s.spec_id, &prefix))
            .max()
            .unwrap_or(0)
            + 1;
        let now = DateTime::now();
        let spec = SpecDoc {
            project_id,
            spec_id: ids::mint(&prefix, number, &new.functional_name),
            title: new.title.clone(),
            content: new.content.clone(),
            created_by: email.to_owned(),
            created_at: now,
            updated_at: now,
        };
        match specs.insert_one(&spec).await {
            Ok(_) => return Ok(spec),
            Err(e) if is_collision(&e) => {
                tracing::debug!(attempt, "create_spec collided, retrying: {e}");
                tokio::time::sleep(Duration::from_millis(5 * u64::from(attempt + 1))).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Err(CreateError::Contention(CREATE_ATTEMPTS))
}

/// Longest Supersede Chain walked before giving up; guards against bad data.
const MAX_CHAIN: usize = 1000;

/// Follows `superseded_by` from `start` to the last record that exists, stopping at a cycle.
pub async fn latest_in_chain(
    db: &Database,
    project_id: ObjectId,
    start: AdrDoc,
) -> Result<AdrDoc, mongodb::error::Error> {
    let mut seen = HashSet::from([start.adr_id.clone()]);
    let mut current = start;
    while let Some(next_id) = current.superseded_by.clone() {
        if seen.len() >= MAX_CHAIN || !seen.insert(next_id.clone()) {
            tracing::warn!("Supersede Chain cycle at {next_id}");
            break;
        }
        match find_adr(db, project_id, &next_id).await? {
            Some(next) => current = next,
            None => break,
        }
    }
    Ok(current)
}

/// One record in a history tree, with the records it Supersedes (older) as children.
#[derive(Debug)]
pub struct ChainNode {
    pub adr_id: String,
    /// `None` when `supersedes` names a record that is not in the Local DB.
    pub adr: Option<AdrDoc>,
    pub children: Vec<ChainNode>,
}

/// The tree of everything `tip` Supersedes, directly or not. Each record appears once.
pub async fn supersede_tree(
    db: &Database,
    project_id: ObjectId,
    tip: AdrDoc,
) -> Result<ChainNode, mongodb::error::Error> {
    // Fetch every record reachable through `supersedes`, breadth first.
    let tip_id = tip.adr_id.clone();
    let mut fetched: HashMap<String, Option<AdrDoc>> = HashMap::new();
    let mut queue: VecDeque<String> = tip.supersedes.iter().cloned().collect();
    fetched.insert(tip_id.clone(), Some(tip));
    while let Some(id) = queue.pop_front() {
        if fetched.contains_key(&id) || fetched.len() >= MAX_CHAIN {
            continue;
        }
        let adr = find_adr(db, project_id, &id).await?;
        if let Some(a) = &adr {
            queue.extend(a.supersedes.iter().cloned());
        }
        fetched.insert(id, adr);
    }
    let mut seen = HashSet::new();
    Ok(build_tree(&tip_id, &mut fetched, &mut seen))
}

fn build_tree(
    id: &str,
    fetched: &mut HashMap<String, Option<AdrDoc>>,
    seen: &mut HashSet<String>,
) -> ChainNode {
    seen.insert(id.to_owned());
    let adr = fetched.get_mut(id).and_then(Option::take);
    let older = adr
        .as_ref()
        .map(|a| a.supersedes.clone())
        .unwrap_or_default();
    let children = older
        .iter()
        .filter(|o| fetched.contains_key(o.as_str()) && !seen.contains(o.as_str()))
        .collect::<Vec<_>>()
        .into_iter()
        .map(|o| build_tree(o, fetched, seen))
        .collect();
    ChainNode {
        adr_id: id.to_owned(),
        adr,
        children,
    }
}

/// Resolves each requested name to the glossary's Concept (by name, then by Alias, ignoring
/// case and spacing) and adds the ones that don't exist. Returns the glossary's names, deduplicated.
async fn ensure_concepts(
    db: &Database,
    session: &mut ClientSession,
    project_id: ObjectId,
    email: &str,
    requested: &[String],
) -> Result<Vec<String>, TxError> {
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
        let canonical = match find_concept(&known, name) {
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

/// Appends `aliases` (tidied) to the Concept named exactly `concept`.
pub async fn add_aliases(
    db: &Database,
    project_id: ObjectId,
    concept: &str,
    aliases: &[String],
) -> Result<(), mongodb::error::Error> {
    let aliases: Vec<String> = aliases.iter().map(|a| tidy_concept(a)).collect();
    db.collection::<ConceptDoc>(GLOSSARY)
        .update_one(
            doc! { "project_id": project_id, "concept": concept },
            doc! {
                "$push": { "aliases": { "$each": aliases } },
                "$set": { "updated_at": DateTime::now() },
            },
        )
        .await?;
    Ok(())
}

/// The Concept `name` refers to: a Concept name first, then an Alias, compared as `concept_key`.
pub fn find_concept<'a>(known: &'a [ConceptDoc], name: &str) -> Option<&'a ConceptDoc> {
    let key = concept_key(name);
    known
        .iter()
        .find(|c| concept_key(&c.concept) == key)
        .or_else(|| {
            known
                .iter()
                .find(|c| c.aliases.iter().any(|a| concept_key(a) == key))
        })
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
