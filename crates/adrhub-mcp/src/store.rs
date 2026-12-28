//! Local DB access. Collections and fields follow the hub's schema (provenance-be).
//!
//! Every function works on either Local DB (see [`Db`]): a MongoDB server, queried as before,
//! or the Local DB file, where the same documents are picked by Project and filtered in Rust.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    time::Duration,
};

use futures_util::TryStreamExt;
use mongodb::{
    ClientSession, Database, IndexModel,
    bson::{Bson, DateTime, Document, doc, oid::ObjectId},
    error::{ErrorKind, TRANSIENT_TRANSACTION_ERROR, WriteFailure},
    options::IndexOptions,
};
use serde::{Deserialize, Serialize};

use crate::{
    conflict::{ConflictDoc, ConflictState},
    db::{Db, DbError, FileError, file::Docs},
    ids,
    rule_check::{self, CheckStatus, RuleCheck},
};

pub const PROJECTS: &str = "projects";
/// The Concept Glossary (hub name).
pub const CONCEPTS: &str = "concepts";
/// Where earlier versions kept the Concept Glossary; renamed to [`CONCEPTS`] by [`prepare`].
const LEGACY_GLOSSARY: &str = "glossary";

/// Longest Concept name or Alias, in characters after normalization (the hub's limit).
pub const MAX_CONCEPT_CHARS: usize = 100;
/// Most Aliases one Concept may have (the hub's limit).
pub const MAX_ALIASES: usize = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectDoc {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub identifier: String,
    /// Where the repo keeps decisions, Specs and glossaries (ADR 0012). Local only.
    #[serde(default)]
    pub blocked_paths: Vec<crate::reconciliation::BlockedPath>,
    /// When every file under the Blocked Paths was imported or left out (ADR 0013). Local only.
    #[serde(default)]
    pub reconciled_at: Option<DateTime>,
}

/// Adds `paths` (path, reason) to the Project's Blocked Paths with `source`, skipping any it
/// already has (trailing `/` ignored). Returns the ones added.
pub async fn add_blocked_paths(
    db: &Db,
    identifier: &str,
    paths: &[(String, String)],
    source: crate::reconciliation::BlockedPathSource,
) -> Result<Vec<(String, String)>, DbError> {
    let project = find_project(db, identifier)
        .await?
        .ok_or_else(|| FileError::document(PROJECTS, format!("no Project {identifier}")))?;
    let key = |p: &str| p.trim_end_matches('/').to_owned();
    let mut all = project.blocked_paths;
    let mut added = Vec::new();
    let now = DateTime::now();
    for (path, reason) in paths {
        if all.iter().any(|b| key(&b.path) == key(path)) {
            continue;
        }
        all.push(crate::reconciliation::BlockedPath {
            path: path.clone(),
            source,
            reason: reason.clone(),
            added_at: now,
        });
        added.push((path.clone(), reason.clone()));
    }
    if !added.is_empty() {
        set_blocked_paths(db, &project.identifier, &all).await?;
    }
    Ok(added)
}

/// Marks the Project `identifier` Reconciled now.
pub async fn set_reconciled(db: &Db, identifier: &str) -> Result<(), DbError> {
    let now = DateTime::now();
    match db {
        Db::Mongo(db) => {
            db.collection::<Document>(PROJECTS)
                .update_one(
                    doc! { "identifier": identifier },
                    doc! { "$set": { "reconciled_at": now } },
                )
                .await?;
        }
        Db::File(f) => {
            f.write(|d| {
                d.update(PROJECTS, None, "identifier", identifier, |doc| {
                    doc.insert("reconciled_at", now);
                })
            })?;
        }
    }
    Ok(())
}

/// Replaces the Blocked Paths of the Project `identifier`. Returns whether it is linked.
pub async fn set_blocked_paths(
    db: &Db,
    identifier: &str,
    paths: &[crate::reconciliation::BlockedPath],
) -> Result<bool, DbError> {
    let paths = mongodb::bson::to_bson(paths).expect("Blocked Paths serialize");
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<Document>(PROJECTS)
                .update_one(
                    doc! { "identifier": identifier },
                    doc! { "$set": { "blocked_paths": paths } },
                )
                .await?
                .matched_count
                == 1
        }
        Db::File(f) => f.write(|d| {
            d.update(PROJECTS, None, "identifier", identifier, |doc| {
                doc.insert("blocked_paths", paths);
            })
        })?,
    })
}

/// One Concept of a Project and its Aliases, as stored in `concepts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConceptDoc {
    pub project_id: ObjectId,
    pub concept: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    /// `concept_key` of the name, then of every Alias. The unique (`project_id`, `keys`) index
    /// makes names and Aliases one namespace per Project: no key may appear in two Concepts.
    #[serde(default)]
    pub keys: Vec<String>,
    pub created_by: String,
    /// Who last added Aliases (the creator until then).
    #[serde(default)]
    pub updated_by: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    /// When the hub accepted this Concept as it is now; empty (null, or missing on records
    /// written before the field) until then. The MCP server only ever empties it; the sync
    /// loop sets it. Specs and Decision Records carry the same marker.
    #[serde(default)]
    pub pushed_at: Option<DateTime>,
}

impl ConceptDoc {
    /// A new Concept named `name` (tidied) with `aliases` (tidied), created by `email` now and
    /// not yet pushed to the hub.
    pub fn new(project_id: ObjectId, email: &str, name: &str, aliases: &[String]) -> Self {
        let concept = tidy_concept(name);
        // Aliases that repeat the name or each other (ignoring case and spacing) are dropped.
        let mut seen = vec![concept_key(&concept)];
        let aliases: Vec<String> = aliases
            .iter()
            .map(|a| tidy_concept(a))
            .filter(|a| {
                let key = concept_key(a);
                !seen.contains(&key) && {
                    seen.push(key);
                    true
                }
            })
            .collect();
        let now = DateTime::now();
        ConceptDoc {
            project_id,
            keys: concept_keys(&concept, &aliases),
            concept,
            aliases,
            created_by: email.to_owned(),
            updated_by: email.to_owned(),
            created_at: now,
            updated_at: now,
            pushed_at: None,
        }
    }
}

/// The `keys` of a Concept: `concept_key` of its name, then of each Alias, without repeats.
fn concept_keys<S: AsRef<str>>(name: &str, aliases: &[S]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::with_capacity(aliases.len() + 1);
    for key in std::iter::once(name)
        .chain(aliases.iter().map(AsRef::as_ref))
        .map(concept_key)
    {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

pub async fn find_project(db: &Db, identifier: &str) -> Result<Option<ProjectDoc>, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<ProjectDoc>(PROJECTS)
                .find_one(doc! { "identifier": identifier })
                .await?
        }
        Db::File(f) => f.read(|d| d.find_one(PROJECTS, None, "identifier", identifier))?,
    })
}

/// Links the Project `identifier` in the Local DB (as the Mac app does), unless it already is.
pub async fn link_project(db: &Db, identifier: &str) -> Result<(), DbError> {
    match db {
        Db::Mongo(db) => {
            db.collection::<Document>(PROJECTS)
                .update_one(
                    doc! { "identifier": identifier },
                    doc! { "$setOnInsert": { "created_at": DateTime::now() } },
                )
                .upsert(true)
                .await?;
        }
        Db::File(f) => f.write(|d| {
            if d.find_one::<Document>(PROJECTS, None, "identifier", identifier)?
                .is_none()
            {
                d.insert(
                    PROJECTS,
                    &doc! { "identifier": identifier, "created_at": DateTime::now() },
                )?;
            }
            Ok::<_, FileError>(())
        })?,
    }
    Ok(())
}

/// The Project's Concepts, sorted by name.
pub async fn concepts(db: &Db, project_id: ObjectId) -> Result<Vec<ConceptDoc>, DbError> {
    let mut concepts: Vec<ConceptDoc> = match db {
        Db::Mongo(db) => {
            db.collection::<ConceptDoc>(CONCEPTS)
                .find(doc! { "project_id": project_id })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => f.read(|d| d.all(CONCEPTS, Some(project_id)))?,
    };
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
    /// Patterns that find code breaking the Rules (ADR 0010); absent on older records.
    #[serde(default)]
    pub rule_checks: Vec<RuleCheck>,
    /// Spec ID of the linked Spec.
    pub spec: Option<String>,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: DateTime,
    pub updated_at: DateTime,
    /// When the hub accepted this record; see [`ConceptDoc::pushed_at`].
    #[serde(default)]
    pub pushed_at: Option<DateTime>,
}

/// Creates the indexes the server relies on. Idempotent. An index the backend already made
/// with other options is left as it is.
async fn ensure_indexes(db: &Database) -> Result<(), mongodb::error::Error> {
    let unique = || IndexOptions::builder().unique(true);
    // What the sync loop has yet to push: `pushed_at` null or missing, per Project.
    let unsent = || {
        IndexModel::builder()
            .keys(doc! { "project_id": 1, "pushed_at": 1 })
            .build()
    };
    let indexes = [
        (SPECS, unsent()),
        (CONCEPTS, unsent()),
        (ADRS, unsent()),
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
            CONCEPTS,
            IndexModel::builder()
                .keys(doc! { "project_id": 1, "keys": 1 })
                .options(unique().build())
                .build(),
        ),
        // ADR: Sam-ADR-014
        (
            CONFLICTS,
            IndexModel::builder()
                .keys(doc! { "project_id": 1, "hub.adr_id": 1, "local.adr_id": 1 })
                .options(
                    unique()
                        .partial_filter_expression(doc! { "state": ConflictState::Open.as_str() })
                        .build(),
                )
                .build(),
        ),
        (
            crate::import_conflict::IMPORT_CONFLICTS,
            IndexModel::builder()
                .keys(doc! { "project_id": 1, "file": 1 })
                .options(unique().partial_filter_expression(doc! { "open": true }).build())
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
            Err(e) if collection == CONCEPTS && command_code(&e) == Some(11000) => {
                warn_colliding_concepts(db).await?;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Readies the Local DB for this version: renames an old `glossary` to `concepts` (or, if
/// both exist, merges it in), backfills `keys` (and `updated_by`) on Concepts written before
/// them, creates the indexes, then drops
/// the old case-insensitive index on the Concept name once the unique `keys` index replaces
/// it. Idempotent; run once at startup. Concepts that already collide are reported, not
/// fixed, and the server keeps running.
///
/// The Local DB file has every collection and index from the moment it exists; readying it
/// only moves Concepts an earlier version of the file kept in `glossary` into `concepts`.
pub async fn prepare(db: &Db) -> Result<(), DbError> {
    match db {
        Db::Mongo(db) => Ok(prepare_mongo(db).await?),
        Db::File(f) => Ok(f.write(merge_legacy_glossary_table)?),
    }
}

async fn prepare_mongo(db: &Database) -> Result<(), mongodb::error::Error> {
    rename_legacy_glossary(db).await?;
    backfill_concept_keys(db).await?;
    merge_legacy_glossary(db).await?;
    ensure_indexes(db).await?;
    drop_concept_name_index(db).await
}

async fn rename_legacy_glossary(db: &Database) -> Result<(), mongodb::error::Error> {
    let names = db
        .list_collection_names()
        .filter(doc! { "name": { "$in": [LEGACY_GLOSSARY, CONCEPTS] } })
        .await?;
    if !names.iter().any(|n| n == LEGACY_GLOSSARY) || names.iter().any(|n| n == CONCEPTS) {
        return Ok(());
    }
    let rename = doc! {
        "renameCollection": format!("{}.{LEGACY_GLOSSARY}", db.name()),
        "to": format!("{}.{CONCEPTS}", db.name()),
    };
    match db.client().database("admin").run_command(rename).await {
        Ok(_) => {
            tracing::info!("renamed the `{LEGACY_GLOSSARY}` collection to `{CONCEPTS}`");
            Ok(())
        }
        // Another server renamed it first (26: source gone, 48: target exists).
        Err(e) if matches!(command_code(&e), Some(26 | 48)) => Ok(()),
        Err(e) => Err(e),
    }
}

async fn backfill_concept_keys(db: &Database) -> Result<(), mongodb::error::Error> {
    let concepts = db.collection::<Document>(CONCEPTS);
    let old: Vec<Document> = concepts
        .find(doc! { "keys": { "$exists": false } })
        .await?
        .try_collect()
        .await?;
    for concept in old {
        let (Ok(id), Ok(name)) = (concept.get_object_id("_id"), concept.get_str("concept")) else {
            tracing::warn!("skipping a Concept without an _id or name: {concept}");
            continue;
        };
        let aliases: Vec<&str> = concept
            .get_array("aliases")
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let mut set = doc! { "keys": concept_keys(name, &aliases) };
        if !concept.contains_key("updated_by")
            && let Ok(creator) = concept.get_str("created_by")
        {
            set.insert("updated_by", creator);
        }
        concepts
            .update_one(doc! { "_id": id }, doc! { "$set": set })
            .await?;
    }
    Ok(())
}

/// Merges an old `glossary` left beside `concepts` (an older server wrote to it after the
/// rename, or the rename raced) into `concepts`, then drops it. A glossary Concept whose name
/// matches a Concept's (as [`concept_key`]) adds its Aliases to it; any other becomes a new
/// Concept. A name or Alias another Concept already has is skipped with a warning, so one name
/// still means one Concept. Idempotent: re-merging adds nothing, and the drop ends it.
async fn merge_legacy_glossary(db: &Database) -> Result<(), mongodb::error::Error> {
    let names = db
        .list_collection_names()
        .filter(doc! { "name": LEGACY_GLOSSARY })
        .await?;
    if names.is_empty() {
        return Ok(());
    }
    let glossary = db.collection::<Document>(LEGACY_GLOSSARY);
    let concepts = db.collection::<Document>(CONCEPTS);
    let old: Vec<Document> = glossary.find(doc! {}).await?.try_collect().await?;
    for entry in old {
        let (Ok(project_id), Ok(name)) =
            (entry.get_object_id("project_id"), entry.get_str("concept"))
        else {
            tracing::warn!(
                "not merging a `{LEGACY_GLOSSARY}` Concept without a Project or name: {entry}"
            );
            continue;
        };
        let name = tidy_concept(name);
        let aliases: Vec<String> = entry
            .get_array("aliases")
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(tidy_concept)
                    .collect()
            })
            .unwrap_or_default();
        let known: Vec<Document> = concepts
            .find(doc! { "project_id": project_id })
            .await?
            .try_collect()
            .await?;
        let keys_of = |c: &Document| -> Vec<String> {
            c.get_array("keys")
                .map(|k| {
                    k.iter()
                        .filter_map(|v| v.as_str())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let owner_of = |key: &str| {
            known
                .iter()
                .find(|c| keys_of(c).iter().any(|k| k == key))
                .and_then(|c| c.get_str("concept").ok())
        };
        let target = known.iter().find(|c| {
            c.get_str("concept")
                .is_ok_and(|n| concept_key(n) == concept_key(&name))
        });
        if target.is_none()
            && let Some(owner) = owner_of(&concept_key(&name))
        {
            tracing::warn!(
                "not merging the old Concept `{name}`: it is already an Alias of `{owner}`"
            );
            continue;
        }
        // The Aliases to add: not already this Concept's, and not another Concept's.
        let mut have: Vec<String> = target.map(keys_of).unwrap_or_default();
        have.push(concept_key(&name));
        let mut add = Vec::new();
        for alias in aliases {
            let key = concept_key(&alias);
            if have.contains(&key) {
                continue;
            }
            if let Some(owner) = owner_of(&key) {
                tracing::warn!(
                    "not merging the Alias `{alias}` of the old Concept `{name}`: it already \
                     names `{owner}`"
                );
                continue;
            }
            have.push(key);
            add.push(alias);
        }
        let written = match target {
            Some(target) => {
                if add.is_empty() {
                    continue;
                }
                let keys: Vec<String> = add.iter().map(|a| concept_key(a)).collect();
                let id = target.get("_id").cloned().unwrap_or(Bson::Null);
                concepts
                    .update_one(
                        doc! { "_id": id },
                        doc! {
                            "$push": { "aliases": { "$each": &add } },
                            "$addToSet": { "keys": { "$each": keys } },
                            "$set": { "updated_at": DateTime::now(), "pushed_at": Bson::Null },
                        },
                    )
                    .await
                    .map(|_| ())
            }
            None => {
                let mut merged = entry.clone();
                merged.remove("_id");
                if !merged.contains_key("updated_by")
                    && let Ok(creator) = entry.get_str("created_by")
                {
                    merged.insert("updated_by", creator);
                }
                merged.insert("keys", concept_keys(&name, &add));
                merged.insert("concept", name.as_str());
                merged.insert("aliases", add);
                concepts.insert_one(merged).await.map(|_| ())
            }
        };
        match written {
            Ok(()) => {}
            // Another server merged the same names first.
            Err(e) if command_code(&e) == Some(11000) => {
                tracing::warn!("not merging the old Concept `{name}`: {e}");
            }
            Err(e) => return Err(e),
        }
    }
    glossary.drop().await?;
    tracing::info!("merged the `{LEGACY_GLOSSARY}` collection into `{CONCEPTS}`");
    Ok(())
}

/// [`merge_legacy_glossary`] for the Local DB file: each Concept of its old `glossary` table
/// becomes a Concept in `concepts`, without the names or Aliases another Concept already has.
fn merge_legacy_glossary_table(d: &Docs<'_>) -> Result<(), FileError> {
    let Some(old) = d.take_legacy_glossary()? else {
        return Ok(());
    };
    for entry in old {
        let (Ok(project_id), Ok(name)) =
            (entry.get_object_id("project_id"), entry.get_str("concept"))
        else {
            tracing::warn!(
                "not merging a `{LEGACY_GLOSSARY}` Concept without a Project or name: {entry}"
            );
            continue;
        };
        let known: Vec<ConceptDoc> = d.all(CONCEPTS, Some(project_id))?;
        if let Some(owner) = find_concept(&known, name) {
            tracing::warn!(
                "not merging the old Concept `{name}`: it already names `{}`",
                owner.concept
            );
            continue;
        }
        let aliases: Vec<String> = entry
            .get_array("aliases")
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let (free, taken): (Vec<String>, Vec<String>) = aliases
            .into_iter()
            .partition(|a| find_concept(&known, a).is_none());
        for alias in taken {
            tracing::warn!(
                "not merging the Alias `{alias}` of the old Concept `{name}`: it already names \
                 another Concept"
            );
        }
        let created_by = entry.get_str("created_by").unwrap_or_default();
        let mut concept = ConceptDoc::new(project_id, created_by, name, &free);
        if let Ok(at) = entry.get_datetime("created_at") {
            concept.created_at = *at;
        }
        d.insert(CONCEPTS, &concept)?;
    }
    tracing::info!("merged the old `{LEGACY_GLOSSARY}` table into `{CONCEPTS}`");
    Ok(())
}

/// Drops the old case-insensitive unique index on (`project_id`, `concept`) that guarded
/// Concept names before `keys`, but only once the unique (`project_id`, `keys`) index is built:
/// until then (old Concepts collide) the old index is the only guard left. An index on the
/// same fields without the old collation is not ours to drop.
async fn drop_concept_name_index(db: &Database) -> Result<(), mongodb::error::Error> {
    let concepts = db.collection::<Document>(CONCEPTS);
    let indexes: Vec<IndexModel> = match concepts.list_indexes().await {
        Ok(cursor) => cursor.try_collect().await?,
        // No collection yet, so no index.
        Err(e) if command_code(&e) == Some(26) => return Ok(()),
        Err(e) => return Err(e),
    };
    let keys_built = indexes.iter().any(|i| {
        i.keys == doc! { "project_id": 1, "keys": 1 }
            && i.options.as_ref().and_then(|o| o.unique) == Some(true)
    });
    if !keys_built {
        return Ok(());
    }
    for index in indexes {
        if index.keys == doc! { "project_id": 1, "concept": 1 }
            && let Some(options) = index.options
            && options.collation.is_some()
            && let Some(name) = options.name
        {
            concepts.drop_index(name).await?;
        }
    }
    Ok(())
}

/// Logs each name or Alias that more than one Concept of a Project claims, which keeps the
/// unique `keys` index from being built. They are left for the developer to clean up.
async fn warn_colliding_concepts(db: &Database) -> Result<(), mongodb::error::Error> {
    let pipeline = [
        doc! { "$unwind": "$keys" },
        doc! { "$group": {
            "_id": { "project_id": "$project_id", "key": "$keys" },
            "concepts": { "$addToSet": "$concept" },
        } },
        doc! { "$match": { "concepts.1": { "$exists": true } } },
    ];
    let clashes: Vec<Document> = db
        .collection::<Document>(CONCEPTS)
        .aggregate(pipeline)
        .await?
        .try_collect()
        .await?;
    for clash in &clashes {
        let key = clash
            .get_document("_id")
            .ok()
            .and_then(|id| id.get_str("key").ok())
            .unwrap_or_default();
        let concepts = clash
            .get_array("concepts")
            .map(|c| {
                c.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join("`, `")
            })
            .unwrap_or_default();
        tracing::warn!(
            "the name or Alias `{key}` belongs to more than one Concept (`{concepts}`); \
             one name must mean one Concept, so rename or merge them. Until then the Local DB \
             cannot stop new collisions."
        );
    }
    Ok(())
}

pub async fn find_adr(
    db: &Db,
    project_id: ObjectId,
    adr_id: &str,
) -> Result<Option<AdrDoc>, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<AdrDoc>(ADRS)
                .find_one(doc! { "project_id": project_id, "adr_id": adr_id })
                .await?
        }
        Db::File(f) => f.read(|d| d.find_one(ADRS, Some(project_id), "adr_id", adr_id))?,
    })
}

/// Sets a Decision Record's status, as the Mac app does once a decision is accepted or
/// rejected. Returns whether the record exists.
pub async fn set_status(
    db: &Db,
    project_id: ObjectId,
    adr_id: &str,
    status: Status,
) -> Result<bool, DbError> {
    let now = DateTime::now();
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<Document>(ADRS)
                .update_one(
                    doc! { "project_id": project_id, "adr_id": adr_id },
                    doc! { "$set": { "status": status.as_str(), "updated_at": now, "pushed_at": Bson::Null } },
                )
                .await?
                .matched_count
                == 1
                && (status != Status::Accepted || accept_rule_checks_mongo(db, project_id, adr_id).await?)
        }
        Db::File(f) => f.write(|d| {
            d.update(ADRS, Some(project_id), "adr_id", adr_id, |doc| {
                doc.insert("status", status.as_str());
                doc.insert("updated_at", now);
                doc.insert("pushed_at", Bson::Null);
                if status == Status::Accepted {
                    accept_rule_checks_in(doc);
                }
            })
        })?,
    })
}

/// Accepts the Pending Rule Checks of record `adr_id` (the User reviewed them; ADR 0010) and
/// marks it unsent so the hub gets them. Returns whether there were any.
pub async fn accept_rule_checks(
    db: &Db,
    project_id: ObjectId,
    adr_id: &str,
) -> Result<bool, DbError> {
    let has_pending = find_adr(db, project_id, adr_id)
        .await?
        .is_some_and(|adr| adr.rule_checks.iter().any(|c| c.status == CheckStatus::Pending));
    if !has_pending {
        return Ok(false);
    }
    let now = DateTime::now();
    match db {
        Db::Mongo(db) => {
            db.collection::<Document>(ADRS)
                .update_one(
                    doc! { "project_id": project_id, "adr_id": adr_id },
                    doc! { "$set": {
                        "rule_checks.$[].status": CheckStatus::Accepted.as_str(),
                        "updated_at": now,
                        "pushed_at": Bson::Null,
                    } },
                )
                .await?;
        }
        Db::File(f) => {
            f.write(|d| {
                d.update(ADRS, Some(project_id), "adr_id", adr_id, |doc| {
                    accept_rule_checks_in(doc);
                    doc.insert("updated_at", now);
                    doc.insert("pushed_at", Bson::Null);
                })
            })?;
        }
    }
    Ok(true)
}

/// Accepting a record accepts the Rule Checks it carries (ADR 0010).
fn accept_rule_checks_in(doc: &mut Document) {
    if let Ok(checks) = doc.get_array_mut("rule_checks") {
        for check in checks.iter_mut() {
            if let Bson::Document(check) = check {
                check.insert("status", CheckStatus::Accepted.as_str());
            }
        }
    }
}

/// [`accept_rule_checks`] on MongoDB. Always true: the record was found just before.
async fn accept_rule_checks_mongo(
    db: &Database,
    project_id: ObjectId,
    adr_id: &str,
) -> Result<bool, mongodb::error::Error> {
    db.collection::<Document>(ADRS)
        .update_one(
            doc! { "project_id": project_id, "adr_id": adr_id, "rule_checks.0": { "$exists": true } },
            doc! { "$set": { "rule_checks.$[].status": CheckStatus::Accepted.as_str() } },
        )
        .await?;
    Ok(true)
}

/// Decision Records the hub has not accepted as they are now (`pushed_at` empty).
pub async fn unsent_adrs(db: &Db, project_id: ObjectId) -> Result<Vec<AdrDoc>, DbError> {
    let mut adrs = all_adrs(db, project_id).await?;
    adrs.retain(|adr| adr.pushed_at.is_none());
    Ok(adrs)
}

/// Marks a record as accepted by the hub, only if it has not changed since it was sent
/// (`updated_at` still equals `sent_updated_at`). Returns whether it was marked.
pub async fn mark_pushed(
    db: &Db,
    project_id: ObjectId,
    adr_id: &str,
    sent_updated_at: DateTime,
) -> Result<bool, DbError> {
    let now = DateTime::now();
    Ok(match db {
        Db::Mongo(db) => db
            .collection::<Document>(ADRS)
            .update_one(
                doc! { "project_id": project_id, "adr_id": adr_id, "updated_at": sent_updated_at },
                doc! { "$set": { "pushed_at": now } },
            )
            .await?
            .matched_count
            == 1,
        Db::File(f) => f.write(|d| {
            let mut marked = false;
            d.update(ADRS, Some(project_id), "adr_id", adr_id, |doc| {
                if doc.get_datetime("updated_at").ok() == Some(&sent_updated_at) {
                    doc.insert("pushed_at", now);
                    marked = true;
                }
            })?;
            Ok::<_, FileError>(marked)
        })?,
    })
}

/// Specs the hub has not accepted yet (`pushed_at` empty), oldest first.
pub async fn unsent_specs(db: &Db, project_id: ObjectId) -> Result<Vec<SpecDoc>, DbError> {
    let mut specs: Vec<SpecDoc> = match db {
        Db::Mongo(db) => {
            db.collection::<SpecDoc>(SPECS)
                .find(doc! { "project_id": project_id, "pushed_at": Bson::Null })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => f.read(|d| d.all(SPECS, Some(project_id)))?,
    };
    specs.retain(|spec| spec.pushed_at.is_none());
    specs.sort_by(|a, b| (a.created_at, &a.spec_id).cmp(&(b.created_at, &b.spec_id)));
    Ok(specs)
}

/// Marks a Spec as accepted by the hub. Specs never change, so no version check is needed.
/// Returns whether a Spec was marked.
pub async fn mark_spec_pushed(
    db: &Db,
    project_id: ObjectId,
    spec_id: &str,
) -> Result<bool, DbError> {
    let now = DateTime::now();
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<Document>(SPECS)
                .update_one(
                    doc! { "project_id": project_id, "spec_id": spec_id },
                    doc! { "$set": { "pushed_at": now } },
                )
                .await?
                .matched_count
                == 1
        }
        Db::File(f) => f.write(|d| {
            let mut marked = false;
            d.update(SPECS, Some(project_id), "spec_id", spec_id, |doc| {
                doc.insert("pushed_at", now);
                marked = true;
            })?;
            Ok::<_, FileError>(marked)
        })?,
    })
}

/// Concepts the hub has not accepted as they are now (`pushed_at` empty), oldest first.
pub async fn unsent_concepts(db: &Db, project_id: ObjectId) -> Result<Vec<ConceptDoc>, DbError> {
    let mut known = concepts(db, project_id).await?;
    known.retain(|concept| concept.pushed_at.is_none());
    known.sort_by(|a, b| (a.created_at, &a.concept).cmp(&(b.created_at, &b.concept)));
    Ok(known)
}

/// Marks the Concept named `concept` (its stored name) as accepted by the hub, only if it has
/// not changed since it was sent (`updated_at` still equals `sent_updated_at`): Aliases added
/// meanwhile stay unsent. Returns whether it was marked.
pub async fn mark_concept_pushed(
    db: &Db,
    project_id: ObjectId,
    concept: &str,
    sent_updated_at: DateTime,
) -> Result<bool, DbError> {
    let now = DateTime::now();
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<Document>(CONCEPTS)
                .update_one(
                    doc! {
                        "project_id": project_id,
                        "concept": concept,
                        "updated_at": sent_updated_at,
                    },
                    doc! { "$set": { "pushed_at": now } },
                )
                .await?
                .matched_count
                == 1
        }
        Db::File(f) => f.write(|d| {
            let mut marked = false;
            d.update(CONCEPTS, Some(project_id), "concept", concept, |doc| {
                if doc.get_datetime("updated_at").ok() == Some(&sent_updated_at) {
                    doc.insert("pushed_at", now);
                    marked = true;
                }
            })?;
            Ok::<_, FileError>(marked)
        })?,
    })
}

/// Stores a record received from the hub, already marked as pushed; the hub's version replaces
/// any local one, so the caller must have checked for conflicts first.
// ADR: Sam-ADR-014
pub async fn upsert_hub_adr(
    db: &Db,
    project_id: ObjectId,
    received: &AdrDoc,
) -> Result<bool, DbError> {
    let existing = find_adr(db, project_id, &received.adr_id).await?;
    let mut adr = received.clone();
    adr.project_id = project_id;
    adr.pushed_at = Some(DateTime::now());
    match (db, existing) {
        (Db::Mongo(db), None) => {
            db.collection::<AdrDoc>(ADRS).insert_one(&adr).await?;
        }
        (Db::Mongo(db), Some(_)) => {
            let mut fields =
                mongodb::bson::to_document(&adr).map_err(|e| FileError::document(ADRS, e))?;
            fields.remove("project_id");
            fields.remove("adr_id");
            db.collection::<Document>(ADRS)
                .update_one(
                    doc! { "project_id": project_id, "adr_id": &adr.adr_id },
                    doc! { "$set": fields },
                )
                .await?;
        }
        (Db::File(f), None) => f.write(|d| d.insert(ADRS, &adr).map(|_| ()))?,
        (Db::File(f), Some(_)) => {
            let mut fields =
                mongodb::bson::to_document(&adr).map_err(|e| FileError::document(ADRS, e))?;
            fields.remove("project_id");
            fields.remove("adr_id");
            f.write(|d| {
                d.update(ADRS, Some(project_id), "adr_id", &adr.adr_id, |doc| {
                    for (key, value) in fields {
                        doc.insert(key, value);
                    }
                })
                .map(|_| ())
            })?
        }
    }
    Ok(true)
}

/// Stores a Spec received from the hub, marked as pushed; the hub's version replaces any local
/// one with the same `spec_id`.
// ADR: Sam-ADR-014
pub async fn upsert_hub_spec(
    db: &Db,
    project_id: ObjectId,
    received: &SpecDoc,
) -> Result<(), DbError> {
    let existing = find_spec(db, project_id, &received.spec_id).await?;
    let mut spec = received.clone();
    spec.project_id = project_id;
    spec.pushed_at = Some(DateTime::now());
    match (db, existing) {
        (Db::Mongo(db), None) => {
            db.collection::<SpecDoc>(SPECS).insert_one(&spec).await?;
        }
        (Db::File(f), None) => f.write(|d| d.insert(SPECS, &spec).map(|_| ()))?,
        (db, Some(_)) => {
            let mut fields =
                mongodb::bson::to_document(&spec).map_err(|e| FileError::document(SPECS, e))?;
            fields.remove("project_id");
            fields.remove("spec_id");
            match db {
                Db::Mongo(db) => {
                    db.collection::<Document>(SPECS)
                        .update_one(
                            doc! { "project_id": project_id, "spec_id": &spec.spec_id },
                            doc! { "$set": fields },
                        )
                        .await?;
                }
                Db::File(f) => f.write(|d| {
                    d.update(SPECS, Some(project_id), "spec_id", &spec.spec_id, |doc| {
                        for (key, value) in fields {
                            doc.insert(key, value);
                        }
                    })
                    .map(|_| ())
                })?,
            }
        }
    }
    Ok(())
}

/// Stores a Concept received from the hub, marked as pushed; the hub's version replaces the
/// local Concept with the same name (compared as [`concept_key`]). Refused as
/// [`ConceptError::Taken`] when a different local Concept already has one of its names.
// ADR: Sam-ADR-014
pub async fn upsert_hub_concept(
    db: &Db,
    project_id: ObjectId,
    received: &ConceptDoc,
) -> Result<(), ConceptError> {
    let known = concepts(db, project_id).await?;
    let key = concept_key(&received.concept);
    let existing = known.iter().find(|c| concept_key(&c.concept) == key);
    let names: Vec<String> = std::iter::once(received.concept.clone())
        .chain(received.aliases.iter().cloned())
        .collect();
    if let Some(taken) = clash_in(&known, &names, existing.map(|c| c.concept.as_str())) {
        return Err(taken);
    }
    let mut concept = received.clone();
    concept.project_id = project_id;
    concept.pushed_at = Some(DateTime::now());
    let Some(existing) = existing else {
        match db {
            Db::Mongo(db) => {
                db.collection::<ConceptDoc>(CONCEPTS)
                    .insert_one(&concept)
                    .await?;
            }
            Db::File(f) => f.write(|d| d.insert(CONCEPTS, &concept).map(|_| ()))?,
        }
        return Ok(());
    };
    let mut fields =
        mongodb::bson::to_document(&concept).map_err(|e| FileError::document(CONCEPTS, e))?;
    fields.remove("project_id");
    match db {
        Db::Mongo(db) => {
            db.collection::<Document>(CONCEPTS)
                .update_one(
                    doc! { "project_id": project_id, "concept": &existing.concept },
                    doc! { "$set": fields },
                )
                .await?;
        }
        Db::File(f) => f.write(|d| {
            d.update(
                CONCEPTS,
                Some(project_id),
                "concept",
                &existing.concept,
                |doc| {
                    for (key, value) in fields {
                        doc.insert(key, value);
                    }
                },
            )
            .map(|_| ())
        })?,
    }
    Ok(())
}

/// Every Decision Record of the Project, any status, ordered by ADR ID.
pub async fn all_adrs(db: &Db, project_id: ObjectId) -> Result<Vec<AdrDoc>, DbError> {
    let mut adrs: Vec<AdrDoc> = match db {
        Db::Mongo(db) => {
            db.collection::<AdrDoc>(ADRS)
                .find(doc! { "project_id": project_id })
                .sort(doc! { "adr_id": 1 })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => f.read(|d| d.all(ADRS, Some(project_id)))?,
    };
    adrs.sort_by(|a, b| a.adr_id.cmp(&b.adr_id));
    Ok(adrs)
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

/// The Project's Decision Records with one of `statuses`, oldest first.
async fn adrs_with_status(
    db: &Db,
    project_id: ObjectId,
    statuses: &[Status],
) -> Result<Vec<AdrDoc>, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            let statuses: Vec<&str> = statuses.iter().map(|s| s.as_str()).collect();
            db.collection::<AdrDoc>(ADRS)
                .find(doc! { "project_id": project_id, "status": { "$in": statuses } })
                .sort(doc! { "created_at": 1, "adr_id": 1 })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => {
            let mut adrs: Vec<AdrDoc> = f.read(|d| d.all(ADRS, Some(project_id)))?;
            adrs.retain(|a| statuses.contains(&a.status));
            adrs.sort_by(|a, b| (a.created_at, &a.adr_id).cmp(&(b.created_at, &b.adr_id)));
            adrs
        }
    })
}

/// The Project's Decision Records with one of `statuses`, tagged with `concept` (compared as
/// `concept_key`), oldest first.
pub async fn adrs_by_concept(
    db: &Db,
    project_id: ObjectId,
    concept: &str,
    statuses: &[Status],
) -> Result<Vec<AdrDoc>, DbError> {
    let key = concept_key(concept);
    let all = adrs_with_status(db, project_id, statuses).await?;
    Ok(all
        .into_iter()
        .filter(|a| a.concepts.iter().any(|c| concept_key(c) == key))
        .collect())
}

/// The Project's Decision Records with one of `statuses` whose Affects cover any of `paths`
/// (repo-relative), each once, oldest first.
pub async fn adrs_for_files(
    db: &Db,
    project_id: ObjectId,
    paths: &[String],
    statuses: &[Status],
) -> Result<Vec<AdrDoc>, DbError> {
    let all = adrs_with_status(db, project_id, statuses).await?;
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
    db: &Db,
    project_id: ObjectId,
    filter: &ListFilter,
) -> Result<(Vec<AdrDoc>, usize), DbError> {
    let db = match db {
        Db::Mongo(db) => db,
        Db::File(f) => {
            let mut adrs: Vec<AdrDoc> = f.read(|d| d.all(ADRS, Some(project_id)))?;
            let author = filter.author.as_deref().map(|e| e.trim().to_lowercase());
            let query = filter.query.as_deref().map(str::to_lowercase);
            let concept = filter.concept.as_deref().map(concept_key);
            adrs.retain(|a| {
                filter.statuses.contains(&a.status)
                    && author
                        .as_ref()
                        .is_none_or(|e| a.created_by.to_lowercase() == *e)
                    && query.as_ref().is_none_or(|q| {
                        [&a.title, &a.problem_statement, &a.decisions_taken]
                            .iter()
                            .any(|field| field.to_lowercase().contains(q.as_str()))
                    })
                    && concept
                        .as_ref()
                        .is_none_or(|k| a.concepts.iter().any(|c| concept_key(c) == *k))
            });
            adrs.sort_by(|a, b| (b.created_at, &b.adr_id).cmp(&(a.created_at, &a.adr_id)));
            let total = adrs.len();
            adrs.truncate(filter.limit);
            return Ok((adrs, total));
        }
    };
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
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    /// Validated Rule Checks; their status is decided on write (see `rule_check::carry_status`).
    pub rule_checks: Vec<RuleCheck>,
    pub spec: Option<String>,
    /// ADR IDs this record Supersedes (deduplicated).
    pub supersedes: Vec<String>,
}

/// Why a create failed.
#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    #[error(transparent)]
    Db(#[from] DbError),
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
    /// Tags that are neither a Concept nor an Alias (create_adr only), with up to
    /// [`MAX_CLOSE_MATCHES`] existing Concepts close to them.
    #[error("unknown concepts {unknown:?}")]
    UnknownConcepts {
        unknown: Vec<String>,
        close: Vec<String>,
    },
    /// The new record would be identical to the one record it Supersedes.
    #[error("{0} would not change")]
    NothingChanged(String),
}

impl From<TxError> for CreateError {
    fn from(e: TxError) -> Self {
        match e {
            TxError::Db(e) => CreateError::Db(e),
            TxError::TargetMissing(id) => CreateError::TargetMissing(id),
            TxError::TargetSuperseded { id, by } => CreateError::TargetSuperseded { id, by },
            TxError::SpecMissing(id) => CreateError::SpecMissing(id),
            TxError::ReplacerMissing(id) => CreateError::ReplacerMissing(id),
            TxError::UnknownConcepts { unknown, close } => {
                CreateError::UnknownConcepts { unknown, close }
            }
            TxError::NothingChanged(id) => CreateError::NothingChanged(id),
        }
    }
}

impl From<mongodb::error::Error> for CreateError {
    fn from(e: mongodb::error::Error) -> Self {
        CreateError::Db(e.into())
    }
}

impl From<FileError> for CreateError {
    fn from(e: FileError) -> Self {
        CreateError::Db(e.into())
    }
}

/// What can go wrong inside the create transaction; anything aborts it.
#[derive(Debug)]
enum TxError {
    Db(DbError),
    TargetMissing(String),
    TargetSuperseded {
        id: String,
        by: String,
    },
    SpecMissing(String),
    ReplacerMissing(String),
    UnknownConcepts {
        unknown: Vec<String>,
        close: Vec<String>,
    },
    NothingChanged(String),
}

impl From<mongodb::error::Error> for TxError {
    fn from(e: mongodb::error::Error) -> Self {
        TxError::Db(e.into())
    }
}

impl From<FileError> for TxError {
    fn from(e: FileError) -> Self {
        TxError::Db(e.into())
    }
}

/// Attempts before a create that keeps colliding with concurrent creates gives up.
const CREATE_ATTEMPTS: u32 = 10;

/// What [`create_adr`] did.
#[derive(Debug)]
pub enum Created {
    /// A new record was minted (Superseding its targets, if any).
    New(AdrDoc),
    /// The one record named in `supersedes` differed only in Affects, Concepts or Rules, so it was
    /// updated in place instead (ADR 0009); this is that record, as updated.
    UpdatedInPlace(AdrDoc),
}

/// Mints the next ADR ID for `email` and inserts the record as Pending, Superseding its
/// targets, all in one transaction (ADR 0003): any failure leaves the Local DB unchanged. Every
/// tag must already be a Concept or an Alias (MCP ADR 0007); otherwise the create is refused as
/// [`CreateError::UnknownConcepts`]. A transaction that collides with a concurrent create
/// (same ADR ID, Concept or target) is retried with a recomputed ID.
///
/// When `supersedes` names exactly one record and the new record repeats its decision (see
/// [`same_decision`]), nothing is minted: the old record's Affects, Concepts and Rules are updated in
/// place (ADR 0009), or the call is refused as [`CreateError::NothingChanged`] if they match too.
pub async fn create_adr(
    db: &Db,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
) -> Result<Created, CreateError> {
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
/// [`create_adr`] but in its recorded status, and adding unknown tags as new Concepts (the
/// Initial Upload exemption of MCP ADR 0007). When `superseded_by` names a record, the new one
/// is created Superseded by it and that record lists it in `supersedes`, so the Supersede
/// Chain links both ways (the reconciliation exception to ADR 0004: only that link is added).
pub async fn import_adr(
    db: &Db,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
    import: &Import,
) -> Result<AdrDoc, CreateError> {
    match create_in_transaction(db, project_id, email, new, Some(import)).await? {
        Created::New(adr) | Created::UpdatedInPlace(adr) => Ok(adr),
    }
}

async fn create_in_transaction(
    db: &Db,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
    import: Option<&Import>,
) -> Result<Created, CreateError> {
    let db = match db {
        Db::Mongo(db) => db,
        // Writers to the file take turns, so nothing can collide: one attempt is enough.
        Db::File(f) => {
            return Ok(f.write(|d| file_insert_adr(d, project_id, email, new, import))?);
        }
    };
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
            Err(TxError::Db(DbError::Mongo(e))) if is_collision(&e) => {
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
) -> Result<Created, TxError> {
    let adrs = db.collection::<AdrDoc>(ADRS);
    // Check the cited Spec and every target before writing anything.
    if let Some(spec) = &new.spec {
        db.collection::<SpecDoc>(SPECS)
            .find_one(doc! { "project_id": project_id, "spec_id": spec })
            .session(&mut *session)
            .await?
            .ok_or_else(|| TxError::SpecMissing(spec.clone()))?;
    }
    let mut targets = Vec::new();
    for target in &new.supersedes {
        let found = adrs
            .find_one(doc! { "project_id": project_id, "adr_id": target })
            .session(&mut *session)
            .await?
            .ok_or_else(|| TxError::TargetMissing(target.clone()))?;
        targets.push(check_target(target, found)?);
    }
    if let Some(old) = same_decision_target(&targets, new, import) {
        let concepts = resolve_concepts(db, session, project_id, email, &new.concepts, false).await?;
        let updated = retag(old, new, concepts, email)?;
        let set = doc! {
            "affects": &updated.affects,
            "concepts": &updated.concepts,
            "rules": &updated.rules,
            "rule_checks": rule_checks_bson(&updated.rule_checks),
            "updated_by": email,
            "updated_at": updated.updated_at,
            "pushed_at": Bson::Null,
        };
        let result = adrs
            .update_one(
                doc! {
                    "project_id": project_id,
                    "adr_id": &updated.adr_id,
                    "status": { "$ne": Status::Superseded.as_str() },
                },
                doc! { "$set": set },
            )
            .session(&mut *session)
            .await?;
        if result.matched_count != 1 {
            return Err(TxError::TargetMissing(updated.adr_id));
        }
        return Ok(Created::UpdatedInPlace(updated));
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
    let number = next_number(mine.iter().map(|a| a.adr_id.as_str()), &prefix);

    let concepts = resolve_concepts(
        db,
        session,
        project_id,
        email,
        &new.concepts,
        import.is_some(),
    )
    .await?;
    let now = DateTime::now();
    let adr_id = ids::mint(&prefix, number, &new.functional_name);
    let adr = new_adr_doc(project_id, email, new, import, &targets, adr_id, concepts, now);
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
    Ok(Created::New(adr))
}

/// [`insert_adr`] against the Local DB file, inside one write transaction.
fn file_insert_adr(
    d: &Docs<'_>,
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
    import: Option<&Import>,
) -> Result<Created, TxError> {
    // Check the cited Spec and every target before writing anything.
    if let Some(spec) = &new.spec {
        d.find_one::<Document>(SPECS, Some(project_id), "spec_id", spec)?
            .ok_or_else(|| TxError::SpecMissing(spec.clone()))?;
    }
    let mut targets = Vec::new();
    for target in &new.supersedes {
        let found = d
            .find_one::<AdrDoc>(ADRS, Some(project_id), "adr_id", target)?
            .ok_or_else(|| TxError::TargetMissing(target.clone()))?;
        targets.push(check_target(target, found)?);
    }
    if let Some(old) = same_decision_target(&targets, new, import) {
        let known: Vec<ConceptDoc> = d.all(CONCEPTS, Some(project_id))?;
        let (concepts, _) = plan_concepts(known, project_id, email, &new.concepts, false)?;
        let updated = retag(old, new, concepts, email)?;
        d.update(ADRS, Some(project_id), "adr_id", &updated.adr_id, |doc| {
            doc.insert("affects", updated.affects.clone());
            doc.insert("concepts", updated.concepts.clone());
            doc.insert("rules", updated.rules.clone());
            doc.insert("rule_checks", rule_checks_bson(&updated.rule_checks));
            doc.insert("updated_by", email);
            doc.insert("updated_at", updated.updated_at);
            doc.insert("pushed_at", Bson::Null);
        })?;
        return Ok(Created::UpdatedInPlace(updated));
    }

    let replacer = import.and_then(|i| i.superseded_by.clone());
    if let Some(replacer) = &replacer {
        d.find_one::<Document>(ADRS, Some(project_id), "adr_id", replacer)?
            .ok_or_else(|| TxError::ReplacerMissing(replacer.clone()))?;
    }

    let prefix = ids::prefix(&ids::author_hash(email), ids::Kind::Adr);
    let all: Vec<AdrDoc> = d.all(ADRS, Some(project_id))?;
    let number = next_number(all.iter().map(|a| a.adr_id.as_str()), &prefix);

    let known: Vec<ConceptDoc> = d.all(CONCEPTS, Some(project_id))?;
    let (concepts, added) =
        plan_concepts(known, project_id, email, &new.concepts, import.is_some())?;
    for concept in &added {
        d.insert(CONCEPTS, concept)?;
    }
    let now = DateTime::now();
    let adr_id = ids::mint(&prefix, number, &new.functional_name);
    let adr = new_adr_doc(project_id, email, new, import, &targets, adr_id, concepts, now);
    d.insert(ADRS, &adr)?;

    if let Some(replacer) = &replacer {
        d.update(ADRS, Some(project_id), "adr_id", replacer, |doc| {
            push(doc, "supersedes", &adr.adr_id);
            doc.insert("updated_by", email);
            doc.insert("updated_at", now);
        })?;
    }
    for target in &new.supersedes {
        let updated = d.update(ADRS, Some(project_id), "adr_id", target, |doc| {
            doc.insert("status", Status::Superseded.as_str());
            doc.insert("superseded_by", &adr.adr_id);
            doc.insert("updated_by", email);
            doc.insert("updated_at", now);
        })?;
        if !updated {
            return Err(TxError::TargetMissing(target.clone()));
        }
    }
    Ok(Created::New(adr))
}

/// A Supersede target must not already be Superseded. Returns it when it may be.
fn check_target(target: &str, found: AdrDoc) -> Result<AdrDoc, TxError> {
    if found.status == Status::Superseded || found.superseded_by.is_some() {
        return Err(TxError::TargetSuperseded {
            id: target.to_owned(),
            by: found
                .superseded_by
                .unwrap_or_else(|| "an unknown record".to_owned()),
        });
    }
    Ok(found)
}

/// The record `create_adr` should update in place rather than Supersede (ADR 0009): the one
/// and only target, when `new` repeats its decision. Never for imports or merges.
fn same_decision_target<'a>(
    targets: &'a [AdrDoc],
    new: &NewAdr,
    import: Option<&Import>,
) -> Option<&'a AdrDoc> {
    match (import, targets) {
        (None, [old]) if same_decision(old, new) => Some(old),
        _ => None,
    }
}

/// Whether `new` records the same decision as `old`: title, problem statement, decisions
/// taken, alternate decisions and consequences all equal (ignoring surrounding whitespace),
/// and the same Spec (an omitted Spec keeps the old one). Affects, Concepts, Rules and the
/// Functional Name are not compared.
fn same_decision(old: &AdrDoc, new: &NewAdr) -> bool {
    let same = |a: &str, b: &str| a.trim() == b.trim();
    same(&old.title, &new.title)
        && same(&old.problem_statement, &new.problem_statement)
        && same(&old.decisions_taken, &new.decisions_taken)
        && same(&old.alternate_decisions, &new.alternate_decisions)
        && same(&old.consequences, &new.consequences)
        && (new.spec.is_none() || new.spec == old.spec)
}

/// `old` with `new`'s Affects, Rules and Rule Checks and the resolved `concepts`, or
/// [`TxError::NothingChanged`] when all of them already match (Affects and Concepts in any
/// order; Rules and Rule Checks in order, Rules ignoring surrounding whitespace). A new or
/// changed Rule Check is Pending; an unchanged one keeps its status.
fn retag(old: &AdrDoc, new: &NewAdr, concepts: Vec<String>, email: &str) -> Result<AdrDoc, TxError> {
    let same_set = |a: &[String], b: &[String]| {
        a.iter().collect::<HashSet<_>>() == b.iter().collect::<HashSet<_>>()
    };
    let same_rules = old.rules.len() == new.rules.len()
        && old.rules.iter().zip(&new.rules).all(|(a, b)| a.trim() == b.trim());
    if same_set(&old.affects, &new.affects)
        && same_set(&old.concepts, &concepts)
        && same_rules
        && rule_check::same_checks(&old.rule_checks, &new.rule_checks)
    {
        return Err(TxError::NothingChanged(old.adr_id.clone()));
    }
    let mut updated = old.clone();
    updated.affects = new.affects.clone();
    updated.concepts = concepts;
    updated.rules = new.rules.clone();
    updated.rule_checks = rule_check::carry_status(&new.rule_checks, &old.rule_checks);
    updated.updated_by = email.to_owned();
    updated.updated_at = DateTime::now();
    updated.pushed_at = None;
    Ok(updated)
}

/// The Number after the highest one among `ids` that start with `prefix`.
fn next_number<'a>(ids: impl Iterator<Item = &'a str>, prefix: &str) -> u32 {
    ids.filter_map(|id| ids::number(id, prefix))
        .max()
        .unwrap_or(0)
        + 1
}

#[allow(clippy::too_many_arguments)]
fn new_adr_doc(
    project_id: ObjectId,
    email: &str,
    new: &NewAdr,
    import: Option<&Import>,
    // The records it Supersedes: an unchanged Rule Check keeps its status from them.
    targets: &[AdrDoc],
    adr_id: String,
    concepts: Vec<String>,
    now: DateTime,
) -> AdrDoc {
    let replacer = import.and_then(|i| i.superseded_by.clone());
    AdrDoc {
        project_id,
        adr_id,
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
        rule_checks: rule_check::carry_status(
            &new.rule_checks,
            targets.iter().flat_map(|t| &t.rule_checks),
        ),
        spec: new.spec.clone(),
        supersedes: new.supersedes.clone(),
        superseded_by: replacer,
        created_by: email.to_owned(),
        updated_by: email.to_owned(),
        created_at: now,
        updated_at: now,
        pushed_at: None,
    }
}

/// Rule Checks as stored in a document.
fn rule_checks_bson(checks: &[RuleCheck]) -> Bson {
    mongodb::bson::to_bson(checks).unwrap_or_else(|_| Bson::Array(Vec::new()))
}

/// Appends `value` to the array `field` of `doc`, creating it if needed (Mongo's `$push`).
fn push(doc: &mut Document, field: &str, value: &str) {
    match doc.get_array_mut(field) {
        Ok(array) => array.push(Bson::String(value.to_owned())),
        Err(_) => {
            doc.insert(field, vec![value.to_owned()]);
        }
    }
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
    /// When the hub accepted this Spec; see [`ConceptDoc::pushed_at`].
    #[serde(default)]
    pub pushed_at: Option<DateTime>,
    /// The repo file it was imported from during reconciliation. Local only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
}

/// A Spec to create, already validated.
#[derive(Debug, Clone)]
pub struct NewSpec {
    pub functional_name: String,
    pub title: String,
    pub content: String,
    /// See [`SpecDoc::source_path`].
    pub source_path: Option<String>,
}

pub async fn find_spec(
    db: &Db,
    project_id: ObjectId,
    spec_id: &str,
) -> Result<Option<SpecDoc>, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<SpecDoc>(SPECS)
                .find_one(doc! { "project_id": project_id, "spec_id": spec_id })
                .await?
        }
        Db::File(f) => f.read(|d| d.find_one(SPECS, Some(project_id), "spec_id", spec_id))?,
    })
}

/// The Project's Specs whose title or content contains `query` (literally, ignoring case),
/// newest first, at most `limit` of them, and how many matched in total.
pub async fn list_specs(
    db: &Db,
    project_id: ObjectId,
    query: Option<&str>,
    limit: usize,
) -> Result<(Vec<SpecDoc>, usize), DbError> {
    let db = match db {
        Db::Mongo(db) => db,
        Db::File(f) => {
            let mut specs: Vec<SpecDoc> = f.read(|d| d.all(SPECS, Some(project_id)))?;
            if let Some(q) = query.map(str::to_lowercase) {
                specs.retain(|s| {
                    s.title.to_lowercase().contains(&q) || s.content.to_lowercase().contains(&q)
                });
            }
            specs.sort_by(|a, b| (b.created_at, &b.spec_id).cmp(&(a.created_at, &a.spec_id)));
            let total = specs.len();
            specs.truncate(limit);
            return Ok((specs, total));
        }
    };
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
    db: &Db,
    project_id: ObjectId,
    email: &str,
    new: &NewSpec,
) -> Result<SpecDoc, CreateError> {
    let prefix = ids::prefix(&ids::author_hash(email), ids::Kind::Spec);
    let spec_with = |number: u32| {
        let now = DateTime::now();
        SpecDoc {
            project_id,
            spec_id: ids::mint(&prefix, number, &new.functional_name),
            title: new.title.clone(),
            content: new.content.clone(),
            created_by: email.to_owned(),
            created_at: now,
            updated_at: now,
            pushed_at: None,
            source_path: new.source_path.clone(),
        }
    };
    let db = match db {
        Db::Mongo(db) => db,
        // Writers to the file take turns, so the minted number can't be taken meanwhile.
        Db::File(f) => {
            return f.write(|d| {
                let all: Vec<SpecDoc> = d.all(SPECS, Some(project_id))?;
                let spec = spec_with(next_number(all.iter().map(|s| s.spec_id.as_str()), &prefix));
                d.insert(SPECS, &spec)?;
                Ok(spec)
            });
        }
    };
    let specs = db.collection::<SpecDoc>(SPECS);
    for attempt in 0..CREATE_ATTEMPTS {
        let filter = doc! {
            "project_id": project_id,
            "spec_id": { "$regex": format!("^{}", regex_escape(&prefix)) },
        };
        let mine: Vec<SpecDoc> = specs.find(filter).await?.try_collect().await?;
        let spec = spec_with(next_number(
            mine.iter().map(|s| s.spec_id.as_str()),
            &prefix,
        ));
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
    db: &Db,
    project_id: ObjectId,
    start: AdrDoc,
) -> Result<AdrDoc, DbError> {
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
    db: &Db,
    project_id: ObjectId,
    tip: AdrDoc,
) -> Result<ChainNode, DbError> {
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
/// case and spacing). Unknown names are added as new Concepts when `add_unknown` (imports), and
/// refused as [`TxError::UnknownConcepts`] otherwise. Returns the glossary's names, deduplicated.
async fn resolve_concepts(
    db: &Database,
    session: &mut ClientSession,
    project_id: ObjectId,
    email: &str,
    requested: &[String],
    add_unknown: bool,
) -> Result<Vec<String>, TxError> {
    let collection = db.collection::<ConceptDoc>(CONCEPTS);
    let known: Vec<ConceptDoc> = collection
        .find(doc! { "project_id": project_id })
        .session(&mut *session)
        .await?
        .stream(&mut *session)
        .try_collect()
        .await?;
    let (resolved, added) = plan_concepts(known, project_id, email, requested, add_unknown)?;
    for concept in &added {
        collection
            .insert_one(concept)
            .session(&mut *session)
            .await?;
    }
    Ok(resolved)
}

/// What [`resolve_concepts`] decides against the Project's `known` Concepts: the glossary
/// names `requested` resolve to (deduplicated), and the Concepts to add for unknown names.
fn plan_concepts(
    mut known: Vec<ConceptDoc>,
    project_id: ObjectId,
    email: &str,
    requested: &[String],
    add_unknown: bool,
) -> Result<(Vec<String>, Vec<ConceptDoc>), TxError> {
    if !add_unknown {
        let mut unknown: Vec<String> = Vec::new();
        for name in requested {
            let name = tidy_concept(name);
            if find_concept(&known, &name).is_none()
                && !unknown.iter().any(|u| concept_key(u) == concept_key(&name))
            {
                unknown.push(name);
            }
        }
        if !unknown.is_empty() {
            let close = close_matches(&known, &unknown);
            return Err(TxError::UnknownConcepts { unknown, close });
        }
    }

    let mut resolved: Vec<String> = Vec::new();
    let mut added: Vec<ConceptDoc> = Vec::new();
    for name in requested {
        let canonical = match find_concept(&known, name) {
            Some(c) => c.concept.clone(),
            None => {
                let concept = ConceptDoc::new(project_id, email, name, &[]);
                let name = concept.concept.clone();
                known.push(concept.clone());
                added.push(concept);
                name
            }
        };
        if !resolved.contains(&canonical) {
            resolved.push(canonical);
        }
    }
    Ok((resolved, added))
}

/// Why Aliases or a Concept could not be written.
#[derive(Debug, thiserror::Error)]
pub enum ConceptError {
    #[error(transparent)]
    Db(#[from] DbError),
    /// `name` (as given) is already the name or an Alias of the Concept `owner`.
    #[error("{name} already names {}", owner.concept)]
    Taken {
        name: String,
        owner: Box<ConceptDoc>,
    },
    /// The Concept would have more than [`MAX_ALIASES`] Aliases.
    #[error("more than {MAX_ALIASES} aliases")]
    TooManyAliases,
    /// The requested name is already the name of the Concept `owner`.
    #[error("{name} is already the Concept {}", owner.concept)]
    Exists {
        name: String,
        owner: Box<ConceptDoc>,
    },
}

impl From<mongodb::error::Error> for ConceptError {
    fn from(e: mongodb::error::Error) -> Self {
        ConceptError::Db(e.into())
    }
}

impl From<FileError> for ConceptError {
    fn from(e: FileError) -> Self {
        ConceptError::Db(e.into())
    }
}

/// Inserts a new Concept named `name` with `aliases`, created by `email`, and returns it. All
/// or nothing: refused as [`ConceptError::Exists`] if `name` is already a Concept's name, or as
/// [`ConceptError::Taken`] if it or an Alias is already another Concept's name or Alias.
pub async fn create_concept(
    db: &Db,
    project_id: ObjectId,
    email: &str,
    name: &str,
    aliases: &[String],
) -> Result<ConceptDoc, ConceptError> {
    let concept = ConceptDoc::new(project_id, email, name, aliases);
    if concept.aliases.len() > MAX_ALIASES {
        return Err(ConceptError::TooManyAliases);
    }
    let names: Vec<String> = std::iter::once(&concept.concept)
        .chain(&concept.aliases)
        .cloned()
        .collect();
    let db = match db {
        Db::Mongo(db) => db,
        // Writers to the file take turns, so the check settles it.
        Db::File(f) => {
            return f.write(|d| {
                let known: Vec<ConceptDoc> = d.all(CONCEPTS, Some(project_id))?;
                if let Some(taken) = clash_in(&known, &names, None) {
                    return Err(as_exists(taken, &concept.concept));
                }
                d.insert(CONCEPTS, &concept)?;
                Ok(concept)
            });
        }
    };
    // Checked first as well, so a Project whose old Concepts kept the unique index from
    // being built still refuses; the index alone settles concurrent writers.
    if let Some(taken) = clash_mongo(db, project_id, &names, None).await? {
        return Err(as_exists(taken, &concept.concept));
    }
    match db
        .collection::<ConceptDoc>(CONCEPTS)
        .insert_one(&concept)
        .await
    {
        Ok(_) => Ok(concept),
        Err(e) if command_code(&e) == Some(11000) => {
            match clash_mongo(db, project_id, &names, None).await? {
                Some(taken) => Err(as_exists(taken, &concept.concept)),
                None => Err(e.into()),
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// A clash on the requested name `name` with another Concept's own name is
/// [`ConceptError::Exists`]; any other clash stays as it is.
fn as_exists(err: ConceptError, name: &str) -> ConceptError {
    match err {
        ConceptError::Taken { name: taken, owner }
            if taken == name && concept_key(&owner.concept) == concept_key(name) =>
        {
            ConceptError::Exists { name: taken, owner }
        }
        other => other,
    }
}

/// Appends `aliases` (tidied, none of them already the Concept's) to the Concept named exactly
/// `concept`, recording `email` as its last updater and marking the Concept unsent (empty
/// `pushed_at`). All or nothing: refused as [`ConceptError::Taken`] if another Concept has any
/// of these names.
pub async fn add_aliases(
    db: &Db,
    project_id: ObjectId,
    concept: &str,
    aliases: &[String],
    email: &str,
) -> Result<(), ConceptError> {
    let aliases: Vec<String> = aliases.iter().map(|a| tidy_concept(a)).collect();
    let keys: Vec<String> = aliases.iter().map(|a| concept_key(a)).collect();
    // Room for the batch: the Alias at index MAX_ALIASES - n must not exist yet.
    let Some(room) = MAX_ALIASES.checked_sub(aliases.len()) else {
        return Err(ConceptError::TooManyAliases);
    };
    let db = match db {
        Db::Mongo(db) => db,
        // Writers to the file take turns, so the checks settle it.
        Db::File(f) => {
            return f.write(|d| {
                let known: Vec<ConceptDoc> = d.all(CONCEPTS, Some(project_id))?;
                if let Some(taken) = clash_in(&known, &aliases, Some(concept)) {
                    return Err(taken);
                }
                let fits = known
                    .iter()
                    .find(|c| c.concept == concept)
                    .is_some_and(|c| c.aliases.len() <= room);
                if !fits {
                    return Err(ConceptError::TooManyAliases);
                }
                d.update(CONCEPTS, Some(project_id), "concept", concept, |doc| {
                    for (alias, key) in aliases.iter().zip(&keys) {
                        push(doc, "aliases", alias);
                        let has_key = doc
                            .get_array("keys")
                            .is_ok_and(|k| k.iter().any(|v| v.as_str() == Some(key)));
                        if !has_key {
                            push(doc, "keys", key);
                        }
                    }
                    // New Aliases are news to the hub: the sync loop must push the Concept again.
                    doc.insert("updated_by", email);
                    doc.insert("updated_at", DateTime::now());
                    doc.insert("pushed_at", Bson::Null);
                })?;
                Ok(())
            });
        }
    };
    // Checked first as well, so a Project whose old Concepts kept the unique index from
    // being built still refuses; the index alone settles concurrent writers.
    if let Some(taken) = clash_mongo(db, project_id, &aliases, Some(concept)).await? {
        return Err(taken);
    }
    let result = db
        .collection::<ConceptDoc>(CONCEPTS)
        .update_one(
            doc! {
                "project_id": project_id,
                "concept": concept,
                format!("aliases.{room}"): { "$exists": false },
            },
            doc! {
                "$push": { "aliases": { "$each": &aliases } },
                "$addToSet": { "keys": { "$each": &keys } },
                // New Aliases are news to the hub: the sync loop must push the Concept again.
                "$set": {
                    "updated_by": email,
                    "updated_at": DateTime::now(),
                    "pushed_at": Bson::Null,
                },
            },
        )
        .await;
    match result {
        Ok(r) if r.matched_count == 0 => Err(ConceptError::TooManyAliases),
        Ok(_) => Ok(()),
        Err(e) if command_code(&e) == Some(11000) => {
            match clash_mongo(db, project_id, &aliases, Some(concept)).await? {
                Some(taken) => Err(taken),
                None => Err(e.into()),
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// The first of `names` that a Concept other than `except` already has as its name or an
/// Alias, as [`ConceptError::Taken`]. Used to explain a duplicate-key error on `keys`.
async fn clash_mongo(
    db: &Database,
    project_id: ObjectId,
    names: &[String],
    except: Option<&str>,
) -> Result<Option<ConceptError>, mongodb::error::Error> {
    let keys: Vec<String> = names.iter().map(|n| concept_key(n)).collect();
    let mut filter = doc! { "project_id": project_id, "keys": { "$in": &keys } };
    if let Some(except) = except {
        filter.insert("concept", doc! { "$ne": except });
    }
    let owners: Vec<ConceptDoc> = db
        .collection::<ConceptDoc>(CONCEPTS)
        .find(filter)
        .await?
        .try_collect()
        .await?;
    Ok(clash_in(&owners, names, except))
}

/// [`clash`] among `known` Concepts.
fn clash_in(known: &[ConceptDoc], names: &[String], except: Option<&str>) -> Option<ConceptError> {
    let owners: Vec<&ConceptDoc> = known
        .iter()
        .filter(|c| except.is_none_or(|e| c.concept != e))
        .collect();
    names.iter().find_map(|name| {
        let key = concept_key(name);
        owners
            .iter()
            .find(|o| o.keys.contains(&key))
            .map(|owner| ConceptError::Taken {
                name: name.clone(),
                owner: Box::new((*owner).clone()),
            })
    })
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

/// How many close matches an unknown-Concept refusal names.
pub const MAX_CLOSE_MATCHES: usize = 5;

/// Up to [`MAX_CLOSE_MATCHES`] Concepts in `known` whose name or an Alias is close to one of
/// `unknown`, closest first: one contains the other, or they are a few edits apart, compared
/// as [`concept_key`] with `-` and `_` read as spaces.
fn close_matches(known: &[ConceptDoc], unknown: &[String]) -> Vec<String> {
    let loose = |s: &str| concept_key(&s.replace(['-', '_'], " "));
    let wanted: Vec<String> = unknown.iter().map(|u| loose(u)).collect();
    let mut scored: Vec<(usize, &str)> = known
        .iter()
        .filter_map(|c| {
            std::iter::once(&c.concept)
                .chain(&c.aliases)
                .flat_map(|name| {
                    let name = loose(name);
                    wanted.iter().filter_map(move |w| similarity(w, &name))
                })
                .min()
                .map(|score| (score, c.concept.as_str()))
        })
        .collect();
    scored.sort();
    scored
        .into_iter()
        .take(MAX_CLOSE_MATCHES)
        .map(|(_, name)| name.to_owned())
        .collect()
}

/// How far apart two loose keys are (lower is closer), or `None` if they are not alike: one
/// contains the other, or they are at most a third of the shorter one's length in edits apart.
fn similarity(a: &str, b: &str) -> Option<usize> {
    let distance = edit_distance(a, b);
    let shorter = a.chars().count().min(b.chars().count());
    let contains = shorter > 0 && (a.contains(b) || b.contains(a));
    (contains || distance <= (shorter / 3).max(1)).then_some(distance)
}

/// Levenshtein distance in characters.
fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(ca != *cb))
                .min(row[j] + 1)
                .min(above + 1);
            diagonal = above;
        }
    }
    row[b.len()]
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

// ADR: Sam-ADR-014
pub const CONFLICTS: &str = "conflicts";

/// Stores a conflict. Returns false, storing nothing, when an open conflict between the same
/// two records already exists.
// ADR: Sam-ADR-014
pub async fn insert_conflict(db: &Db, conflict: &ConflictDoc) -> Result<bool, DbError> {
    match db {
        Db::Mongo(db) => match db
            .collection::<ConflictDoc>(CONFLICTS)
            .insert_one(conflict)
            .await
        {
            Ok(_) => Ok(true),
            Err(e) if command_code(&e) == Some(11000) => Ok(false),
            Err(e) => Err(e.into()),
        },
        Db::File(f) => match f.write(|d| d.insert(CONFLICTS, conflict)) {
            Ok(_) => Ok(true),
            Err(e) if e.is_duplicate_key() => Ok(false),
            Err(e) => Err(e.into()),
        },
    }
}

/// The Project's unresolved conflicts, oldest first.
// ADR: Sam-ADR-014
pub async fn open_conflicts(db: &Db, project_id: ObjectId) -> Result<Vec<ConflictDoc>, DbError> {
    let mut conflicts: Vec<ConflictDoc> = match db {
        Db::Mongo(db) => {
            db.collection::<ConflictDoc>(CONFLICTS)
                .find(doc! { "project_id": project_id, "state": ConflictState::Open.as_str() })
                .sort(doc! { "created_at": 1, "_id": 1 })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => {
            let mut all: Vec<ConflictDoc> = f.read(|d| d.all(CONFLICTS, Some(project_id)))?;
            all.retain(|conflict| conflict.state == ConflictState::Open);
            all
        }
    };
    conflicts.sort_by_key(|conflict| conflict.created_at);
    Ok(conflicts)
}

// ADR: Sam-ADR-014
pub async fn find_conflict(db: &Db, id: ObjectId) -> Result<Option<ConflictDoc>, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<ConflictDoc>(CONFLICTS)
                .find_one(doc! { "_id": id })
                .await?
        }
        Db::File(f) => f.read(|d| d.find_by_id(CONFLICTS, id))?,
    })
}

/// Sets a conflict's state. Returns whether the conflict exists.
// ADR: Sam-ADR-014
pub async fn set_conflict_state(
    db: &Db,
    id: ObjectId,
    state: ConflictState,
) -> Result<bool, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<Document>(CONFLICTS)
                .update_one(
                    doc! { "_id": id },
                    doc! { "$set": { "state": state.as_str() } },
                )
                .await?
                .matched_count
                == 1
        }
        Db::File(f) => f.write(|d| {
            d.update_by_id(CONFLICTS, id, |doc| {
                doc.insert("state", state.as_str());
            })
        })?,
    })
}

/// Sets the reason the Agent gave for leaving a conflict open. Returns whether the conflict exists.
// ADR: Sam-ADR-014
pub async fn set_conflict_reason(db: &Db, id: ObjectId, reason: &str) -> Result<bool, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<Document>(CONFLICTS)
                .update_one(
                    doc! { "_id": id },
                    doc! { "$set": { "agent_reason": reason } },
                )
                .await?
                .matched_count
                == 1
        }
        Db::File(f) => f.write(|d| {
            d.update_by_id(CONFLICTS, id, |doc| {
                doc.insert("agent_reason", reason);
            })
        })?,
    })
}

/// The (hub `adr_id`, local `adr_id`, hub `updated_at`, local `updated_at`, both in milliseconds)
/// of the Project's conflicts already resolved, which must not be detected again unless either
/// record changed since.
// ADR: Sam-ADR-014
pub async fn resolved_pairs(
    db: &Db,
    project_id: ObjectId,
) -> Result<HashSet<(String, String, i64, i64)>, DbError> {
    let resolved: Vec<ConflictDoc> = match db {
        Db::Mongo(db) => {
            db.collection::<ConflictDoc>(CONFLICTS)
                .find(doc! {
                    "project_id": project_id,
                    "state": { "$ne": ConflictState::Open.as_str() },
                })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => {
            let mut all: Vec<ConflictDoc> = f.read(|d| d.all(CONFLICTS, Some(project_id)))?;
            all.retain(|conflict| conflict.state != ConflictState::Open);
            all
        }
    };
    Ok(resolved
        .into_iter()
        .map(|conflict| {
            (
                conflict.hub.adr_id,
                conflict.local.adr_id,
                conflict.hub.updated_at.timestamp_millis(),
                conflict.local.updated_at.timestamp_millis(),
            )
        })
        .collect())
}

/// Creates a new unsent record from `local`'s content that Supersedes `local`'s own targets and
/// `hub_adr_id`, with a fresh ID of the author's (`local.created_by`) numbering. `local` itself
/// is not touched. Idempotent: a record already created this way for `hub_adr_id` is reused.
// ADR: Sam-ADR-014
pub async fn insert_superseding_copy(
    db: &Db,
    project_id: ObjectId,
    local: &AdrDoc,
    hub_adr_id: &str,
) -> Result<AdrDoc, DbError> {
    let prefix = ids::prefix(&ids::author_hash(&local.created_by), ids::Kind::Adr);
    let functional_name = local
        .adr_id
        .splitn(4, '_')
        .nth(3)
        .and_then(ids::functional_name)
        .or_else(|| ids::functional_name(&local.title))
        .unwrap_or_else(|| "adr".to_owned());
    let all = all_adrs(db, project_id).await?;
    if let Some(existing) = all.iter().find(|adr| {
        adr.supersedes.iter().any(|target| target == hub_adr_id) && same_copy_content(adr, local)
    }) {
        return Ok(existing.clone());
    }
    let number = next_number(all.iter().map(|adr| adr.adr_id.as_str()), &prefix);
    let now = DateTime::now();
    let mut supersedes = local.supersedes.clone();
    if !supersedes.iter().any(|target| target == hub_adr_id) {
        supersedes.push(hub_adr_id.to_owned());
    }
    let mut copy = local.clone();
    copy.project_id = project_id;
    copy.adr_id = ids::mint(&prefix, number, &functional_name);
    copy.supersedes = supersedes;
    copy.superseded_by = None;
    copy.created_at = now;
    copy.updated_at = now;
    copy.pushed_at = None;
    match db {
        Db::Mongo(db) => {
            db.collection::<AdrDoc>(ADRS).insert_one(&copy).await?;
        }
        Db::File(f) => f.write(|d| d.insert(ADRS, &copy).map(|_| ()))?,
    }
    Ok(copy)
}

/// Makes the local record `adr_id` Supersede `hub_adr_id` as well, in place: adds it to
/// `supersedes` (once), bumps `updated_at` and leaves the record unsent. Returns whether the
/// record exists.
// ADR: Sam-ADR-014
pub async fn add_superseded_target(
    db: &Db,
    project_id: ObjectId,
    adr_id: &str,
    hub_adr_id: &str,
) -> Result<bool, DbError> {
    let Some(adr) = find_adr(db, project_id, adr_id).await? else {
        return Ok(false);
    };
    let mut supersedes = adr.supersedes;
    if !supersedes.iter().any(|target| target == hub_adr_id) {
        supersedes.push(hub_adr_id.to_owned());
    }
    let now = DateTime::now();
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<Document>(ADRS)
                .update_one(
                    doc! { "project_id": project_id, "adr_id": adr_id },
                    doc! { "$set": { "supersedes": &supersedes, "updated_at": now, "pushed_at": Bson::Null } },
                )
                .await?
                .matched_count
                == 1
        }
        Db::File(f) => f.write(|d| {
            d.update(ADRS, Some(project_id), "adr_id", adr_id, |doc| {
                doc.insert("supersedes", supersedes);
                doc.insert("updated_at", now);
                doc.insert("pushed_at", Bson::Null);
            })
        })?,
    })
}

/// Whether `copy` carries `local`'s content: every field except ids, timestamps, `pushed_at`,
/// `supersedes` and `superseded_by`.
// ADR: Sam-ADR-014
fn same_copy_content(copy: &AdrDoc, local: &AdrDoc) -> bool {
    copy.status == local.status
        && copy.title == local.title
        && copy.problem_statement == local.problem_statement
        && copy.decisions_taken == local.decisions_taken
        && copy.alternate_decisions == local.alternate_decisions
        && copy.consequences == local.consequences
        && copy.affects == local.affects
        && copy.concepts == local.concepts
        && copy.rules == local.rules
        && copy.spec == local.spec
        && copy.created_by == local.created_by
}
