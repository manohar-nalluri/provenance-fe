//! Import conflicts (ADR 0015): ADR files a reconciliation Task could not decide on, kept with
//! the record it prepared until the developer settles each in the Mac app.

use futures_util::TryStreamExt;
use mongodb::bson::{DateTime, Document, doc, oid::ObjectId};
use serde::{Deserialize, Serialize};

use crate::{
    db::{Db, DbError},
    store::{NewAdr, Status},
};

pub const IMPORT_CONFLICTS: &str = "import_conflicts";

/// An Import conflict as stored in `import_conflicts`. At most one is open per file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportConflictDoc {
    #[serde(rename = "_id")]
    pub id: ObjectId,
    pub project_id: ObjectId,
    /// The Task that marked it.
    pub task: String,
    /// The ADR file, relative to the repo root.
    pub file: String,
    /// Why the Agent could not decide, in its words.
    pub reason: String,
    /// The record to create if the developer imports the file, in the status the file records.
    pub record: NewAdr,
    pub status: Status,
    /// The record in ADR Hub the file clashes with; `None` when it stands alone.
    pub clashes_with: Option<String>,
    pub open: bool,
    pub created_at: DateTime,
}

/// How the developer settles an Import conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportChoice {
    /// The file is left out; the record it clashes with stays.
    KeepAdrHub,
    /// The file is imported, Superseding the record it clashes with.
    UseRepo,
    /// The file is imported as it is, beside the record.
    KeepBoth,
    /// A file that stands alone is imported.
    Import,
    /// A file that stands alone is left out.
    LeaveOut,
}

impl ImportChoice {
    const CLASH: [Self; 3] = [Self::KeepAdrHub, Self::UseRepo, Self::KeepBoth];
    const ALONE: [Self; 2] = [Self::Import, Self::LeaveOut];

    /// The choices for a file that clashes with a record, or one that stands alone.
    pub fn offered(clashes: bool) -> &'static [Self] {
        if clashes { &Self::CLASH } else { &Self::ALONE }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::KeepAdrHub => "keep_adr_hub",
            Self::UseRepo => "use_repo",
            Self::KeepBoth => "keep_both",
            Self::Import => "import",
            Self::LeaveOut => "leave_out",
        }
    }

    pub fn imports(self) -> bool {
        !matches!(self, Self::KeepAdrHub | Self::LeaveOut)
    }
}

pub(crate) async fn insert(db: &Db, conflict: &ImportConflictDoc) -> Result<(), DbError> {
    match db {
        Db::Mongo(db) => {
            db.collection::<ImportConflictDoc>(IMPORT_CONFLICTS).insert_one(conflict).await?;
        }
        Db::File(f) => {
            f.write(|d| d.insert(IMPORT_CONFLICTS, conflict))?;
        }
    }
    Ok(())
}

/// The Project's open Import conflicts, oldest first.
pub(crate) async fn open(db: &Db, project_id: ObjectId) -> Result<Vec<ImportConflictDoc>, DbError> {
    let mut conflicts: Vec<ImportConflictDoc> = match db {
        Db::Mongo(db) => {
            db.collection::<ImportConflictDoc>(IMPORT_CONFLICTS)
                .find(doc! { "project_id": project_id, "open": true })
                .await?
                .try_collect()
                .await?
        }
        Db::File(f) => {
            let mut all: Vec<ImportConflictDoc> = f.read(|d| d.all(IMPORT_CONFLICTS, Some(project_id)))?;
            all.retain(|c| c.open);
            all
        }
    };
    conflicts.sort_by_key(|c| c.created_at);
    Ok(conflicts)
}

pub(crate) async fn find(db: &Db, id: ObjectId) -> Result<Option<ImportConflictDoc>, DbError> {
    Ok(match db {
        Db::Mongo(db) => {
            db.collection::<ImportConflictDoc>(IMPORT_CONFLICTS).find_one(doc! { "_id": id }).await?
        }
        Db::File(f) => f.read(|d| d.find_by_id(IMPORT_CONFLICTS, id))?,
    })
}

pub(crate) async fn close(db: &Db, id: ObjectId) -> Result<(), DbError> {
    match db {
        Db::Mongo(db) => {
            db.collection::<Document>(IMPORT_CONFLICTS)
                .update_one(doc! { "_id": id }, doc! { "$set": { "open": false } })
                .await?;
        }
        Db::File(f) => {
            f.write(|d| {
                d.update_by_id(IMPORT_CONFLICTS, id, |doc| {
                    doc.insert("open", false);
                })
            })?;
        }
    }
    Ok(())
}
