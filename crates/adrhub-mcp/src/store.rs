//! Local DB access. Collections and fields follow the hub's schema (provenance-be); `glossary`
//! uses the shape proposed to the backend developer.

use futures_util::TryStreamExt;
use mongodb::{
    Database,
    bson::{DateTime, doc, oid::ObjectId},
};
use serde::{Deserialize, Serialize};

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
