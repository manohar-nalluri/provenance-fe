//! The Local DB file: the hub's MongoDB collections as documents in one SQLite file
//! (`schema.sql`). Created, with every collection and index, the first time it is opened.
//!
//! Documents are stored as relaxed Extended JSON, so they round-trip through the same serde
//! types (`ObjectId`, `DateTime`) the MongoDB backend uses. Queries pick documents by Project
//! and by one field; anything richer (text search, sorting) is done by the caller in Rust.
//! Several processes may open the same file (the app and a separately started server); SQLite
//! serializes their writes.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use mongodb::bson::{self, Bson, Document, oid::ObjectId};
use rusqlite::{Connection, ErrorCode, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};

const SCHEMA: &str = include_str!("schema.sql");

/// The document tables `schema.sql` creates: the only names ever put into SQL text.
const COLLECTIONS: [&str; 9] = [
    "users",
    "projects",
    "links",
    "adrs",
    "specs",
    "concepts",
    "reconciliation_log",
    "conflicts",
    "import_conflicts",
];

/// Where an earlier version of the file kept the Concept Glossary (see
/// [`Docs::take_legacy_glossary`]).
const LEGACY_GLOSSARY: &str = "glossary";

/// How long a write waits for another process's write to finish before failing.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("could not create the folder {0}: {1}")]
    Folder(PathBuf, std::io::Error),
    #[error("could not open {0}: {1}")]
    Open(PathBuf, rusqlite::Error),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("a document in `{collection}` could not be read or written: {reason}")]
    Document { collection: String, reason: String },
}

impl FileError {
    /// A unique index (or the `_id`) already holds this key.
    pub fn is_duplicate_key(&self) -> bool {
        matches!(
            self,
            FileError::Sqlite(rusqlite::Error::SqliteFailure(e, _))
                if e.code == ErrorCode::ConstraintViolation
        )
    }

    pub(crate) fn document(collection: &str, reason: impl ToString) -> Self {
        FileError::Document {
            collection: collection.to_owned(),
            reason: reason.to_string(),
        }
    }
}

/// An open Local DB file. Cheap to clone; clones share one connection.
#[derive(Clone)]
pub struct FileDb {
    conn: Arc<Mutex<Connection>>,
    path: Arc<PathBuf>,
}

impl std::fmt::Debug for FileDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileDb").field("path", &self.path).finish()
    }
}

impl FileDb {
    /// Opens the file at `path`, creating it (and its folder) if needed, and makes sure every
    /// collection and index of the hub's schema exists.
    pub fn open(path: &Path) -> Result<Self, FileError> {
        if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder).map_err(|e| FileError::Folder(folder.to_owned(), e))?;
        }
        let conn = Connection::open(path).map_err(|e| FileError::Open(path.to_owned(), e))?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // WAL lets readers in other processes carry on while one writes.
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: Arc::new(path.to_owned()),
        })
    }

    /// Runs `f` against the documents as they are now.
    pub fn read<R, E: From<FileError>>(
        &self,
        f: impl FnOnce(&Docs<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        let conn = self.lock();
        f(&Docs(&conn))
    }

    /// Runs `f` in a write transaction: everything it wrote is kept if it returns `Ok`, and
    /// nothing if it returns `Err`. Writers (in any process) take turns.
    pub fn write<R, E: From<FileError>>(
        &self,
        f: impl FnOnce(&Docs<'_>) -> Result<R, E>,
    ) -> Result<R, E> {
        let mut conn = self.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(FileError::from)?;
        let out = f(&Docs(&tx))?; // dropping `tx` on error rolls it back
        tx.commit().map_err(FileError::from)?;
        Ok(out)
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        // A panic mid-call can't leave a transaction open (it rolls back on drop).
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The documents, inside [`FileDb::read`] or [`FileDb::write`].
pub struct Docs<'c>(&'c Connection);

impl Docs<'_> {
    /// Every document in `collection` (of `project`, when given), oldest insert first.
    pub fn all<T: DeserializeOwned>(
        &self,
        collection: &str,
        project: Option<ObjectId>,
    ) -> Result<Vec<T>, FileError> {
        let table = table(collection);
        let sql =
            format!("SELECT doc FROM {table} WHERE ?1 IS NULL OR project_id = ?1 ORDER BY rowid");
        self.query(table, &sql, params![project.map(|p| p.to_hex())])
    }

    /// The documents in `collection` (of `project`, when given) whose top-level string `field`
    /// equals `value`, oldest insert first.
    pub fn find<T: DeserializeOwned>(
        &self,
        collection: &str,
        project: Option<ObjectId>,
        field: &str,
        value: &str,
    ) -> Result<Vec<T>, FileError> {
        let table = table(collection);
        let sql = format!(
            "SELECT doc FROM {table} WHERE (?1 IS NULL OR project_id = ?1) \
             AND json_extract(doc, ?2) = ?3 ORDER BY rowid"
        );
        self.query(
            table,
            &sql,
            params![project.map(|p| p.to_hex()), json_path(field), value],
        )
    }

    /// The document of `collection` with this `_id`.
    // ADR: Sam-ADR-014
    pub fn find_by_id<T: DeserializeOwned>(
        &self,
        collection: &str,
        id: ObjectId,
    ) -> Result<Option<T>, FileError> {
        let table = table(collection);
        let sql = format!("SELECT doc FROM {table} WHERE _id = ?1");
        Ok(self
            .query(table, &sql, params![id.to_hex()])?
            .into_iter()
            .next())
    }

    /// The first document [`Docs::find`] would return.
    pub fn find_one<T: DeserializeOwned>(
        &self,
        collection: &str,
        project: Option<ObjectId>,
        field: &str,
        value: &str,
    ) -> Result<Option<T>, FileError> {
        Ok(self
            .find(collection, project, field, value)?
            .into_iter()
            .next())
    }

    /// Inserts `value` as a new document, giving it an `_id` if it has none. Fails with a
    /// duplicate key (see [`FileError::is_duplicate_key`]) if a unique index already holds it.
    pub fn insert<T: Serialize>(&self, collection: &str, value: &T) -> Result<ObjectId, FileError> {
        let table = table(collection);
        let fields = bson::to_document(value).map_err(|e| FileError::document(table, e))?;
        let id = match fields.get("_id") {
            Some(Bson::ObjectId(id)) => *id,
            Some(other) => {
                return Err(FileError::document(
                    table,
                    format!("_id is not an ObjectId: {other}"),
                ));
            }
            None => ObjectId::new(),
        };
        // `_id` first, as MongoDB stores it.
        let mut doc = Document::new();
        doc.insert("_id", id);
        doc.extend(fields.into_iter().filter(|(k, _)| k != "_id"));
        self.0.execute(
            &format!("INSERT INTO {table} (_id, doc) VALUES (?1, ?2)"),
            params![id.to_hex(), encode(doc)],
        )?;
        Ok(id)
    }

    /// Changes the first document [`Docs::find`] would return, in place. Returns whether one
    /// was found. Fields `change` leaves alone are kept as they are.
    pub fn update(
        &self,
        collection: &str,
        project: Option<ObjectId>,
        field: &str,
        value: &str,
        change: impl FnOnce(&mut Document),
    ) -> Result<bool, FileError> {
        let table = table(collection);
        let Some(mut doc) = self.find_one::<Document>(table, project, field, value)? else {
            return Ok(false);
        };
        let id = doc
            .get_object_id("_id")
            .map_err(|e| FileError::document(table, e))?;
        change(&mut doc);
        doc.insert("_id", id);
        self.0.execute(
            &format!("UPDATE {table} SET doc = ?1 WHERE _id = ?2"),
            params![encode(doc), id.to_hex()],
        )?;
        Ok(true)
    }

    /// Changes the document with this `_id`, in place. Returns whether it exists.
    // ADR: Sam-ADR-014
    pub fn update_by_id(
        &self,
        collection: &str,
        id: ObjectId,
        change: impl FnOnce(&mut Document),
    ) -> Result<bool, FileError> {
        let table = table(collection);
        let Some(mut doc) = self.find_by_id::<Document>(table, id)? else {
            return Ok(false);
        };
        change(&mut doc);
        doc.insert("_id", id);
        self.0.execute(
            &format!("UPDATE {table} SET doc = ?1 WHERE _id = ?2"),
            params![encode(doc), id.to_hex()],
        )?;
        Ok(true)
    }

    /// The documents of the `glossary` table an earlier version of the file kept Concepts in,
    /// removing the table; `None` if there is none. Part of readying the file (`store::prepare`).
    pub fn take_legacy_glossary(&self) -> Result<Option<Vec<Document>>, FileError> {
        let exists: bool = self.0.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
            params![LEGACY_GLOSSARY],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(None);
        }
        let docs = self.query(
            LEGACY_GLOSSARY,
            "SELECT doc FROM glossary ORDER BY rowid",
            [],
        )?;
        self.0.execute_batch("DROP TABLE glossary")?;
        Ok(Some(docs))
    }

    fn query<T: DeserializeOwned>(
        &self,
        table: &str,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Vec<T>, FileError> {
        let mut statement = self.0.prepare_cached(sql)?;
        let rows = statement.query_map(params, |row| row.get::<_, String>(0))?;
        rows.map(|json| decode(table, &json?)).collect()
    }
}

/// `collection` checked against the schema's tables, so it is safe to put into SQL text.
fn table(collection: &str) -> &'static str {
    COLLECTIONS
        .into_iter()
        .find(|t| *t == collection)
        .unwrap_or_else(|| panic!("`{collection}` is not a Local DB collection"))
}

/// A JSON path to a top-level field (quoted, so any name works).
fn json_path(field: &str) -> String {
    format!("$.\"{}\"", field.replace('"', "\\\""))
}

fn encode(doc: Document) -> String {
    Bson::Document(doc).into_relaxed_extjson().to_string()
}

fn decode<T: DeserializeOwned>(table: &str, json: &str) -> Result<T, FileError> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| FileError::document(table, e))?;
    let bson = Bson::try_from(value).map_err(|e| FileError::document(table, e))?;
    bson::from_bson(bson).map_err(|e| FileError::document(table, e))
}

#[cfg(test)]
mod tests {
    use mongodb::bson::{DateTime, doc};
    use serde::Deserialize;

    use super::*;

    fn temp_db() -> (tempfile::TempDir, FileDb) {
        let dir = tempfile::tempdir().unwrap();
        let db = FileDb::open(&dir.path().join("nested/local.db")).unwrap();
        (dir, db)
    }

    fn tables(db: &FileDb) -> Vec<String> {
        let conn = db.lock();
        let mut s = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        s.query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn opening_creates_the_file_with_every_collection_of_the_hub() {
        let (dir, db) = temp_db();
        assert!(dir.path().join("nested/local.db").is_file());
        let tables = tables(&db);
        for collection in COLLECTIONS {
            assert!(
                tables.iter().any(|t| t == collection),
                "{collection} missing: {tables:?}"
            );
        }
        // Opening again keeps what is there.
        db.write(|d| d.insert("projects", &doc! { "identifier": "github.com/a/b" }))
            .unwrap();
        drop(db);
        let again = FileDb::open(&dir.path().join("nested/local.db")).unwrap();
        let projects: Vec<Document> = again.read(|d| d.all("projects", None)).unwrap();
        assert_eq!(projects.len(), 1);
    }

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Adr {
        project_id: ObjectId,
        adr_id: String,
        created_at: DateTime,
        tags: Vec<String>,
    }

    #[test]
    fn documents_round_trip_with_object_ids_and_dates() {
        let (_dir, db) = temp_db();
        let adr = Adr {
            project_id: ObjectId::new(),
            adr_id: "x_ADR_001_a".into(),
            created_at: DateTime::now(),
            tags: vec!["Auth".into()],
        };
        db.write(|d| d.insert("adrs", &adr)).unwrap();
        let found: Option<Adr> = db
            .read(|d| d.find_one("adrs", Some(adr.project_id), "adr_id", "x_ADR_001_a"))
            .unwrap();
        assert_eq!(found.as_ref(), Some(&adr));
        let other_project: Vec<Adr> = db.read(|d| d.all("adrs", Some(ObjectId::new()))).unwrap();
        assert!(other_project.is_empty());
    }

    #[test]
    fn the_hubs_unique_keys_hold() {
        let (_dir, db) = temp_db();
        let p = ObjectId::new();
        let insert = |c: &str, d: Document| db.write(|docs| docs.insert(c, &d));
        let dup = |r: Result<ObjectId, FileError>| r.unwrap_err().is_duplicate_key();

        insert("adrs", doc! { "project_id": p, "adr_id": "A" }).unwrap();
        assert!(dup(insert("adrs", doc! { "project_id": p, "adr_id": "A" })));
        insert(
            "adrs",
            doc! { "project_id": ObjectId::new(), "adr_id": "A" },
        )
        .unwrap();

        insert("specs", doc! { "project_id": p, "spec_id": "S" }).unwrap();
        assert!(dup(insert(
            "specs",
            doc! { "project_id": p, "spec_id": "S" }
        )));

        insert("projects", doc! { "identifier": "github.com/a/b" }).unwrap();
        assert!(dup(insert(
            "projects",
            doc! { "identifier": "github.com/a/b" }
        )));

        insert("users", doc! { "email": "a@b.c" }).unwrap();
        assert!(dup(insert("users", doc! { "email": "a@b.c" })));

        insert("links", doc! { "user_email": "a@b.c", "project_id": p }).unwrap();
        assert!(dup(insert(
            "links",
            doc! { "user_email": "a@b.c", "project_id": p }
        )));

        // Concept keys are unique across names and Aliases of a Project.
        insert(
            "concepts",
            doc! { "project_id": p, "keys": ["auth", "login"] },
        )
        .unwrap();
        assert!(dup(insert(
            "concepts",
            doc! { "project_id": p, "keys": ["login"] }
        )));
        insert(
            "concepts",
            doc! { "project_id": ObjectId::new(), "keys": ["login"] },
        )
        .unwrap();
    }

    #[test]
    fn unsent_documents_are_indexed_by_project() {
        let (_dir, db) = temp_db();
        let conn = db.lock();
        for collection in ["adrs", "specs", "concepts"] {
            let found: bool = conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                    params![format!("{collection}_project_pushed_at")],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(found, "{collection} has no (project_id, pushed_at) index");
        }
    }

    #[test]
    fn an_old_glossary_table_is_handed_over_once() {
        let (dir, db) = temp_db();
        db.lock()
            .execute_batch(
                r#"CREATE TABLE glossary (_id TEXT PRIMARY KEY, doc TEXT NOT NULL);
                   INSERT INTO glossary VALUES ('a', '{"concept": "Auth"}');"#,
            )
            .unwrap();
        let taken = db.write(|d| d.take_legacy_glossary()).unwrap().unwrap();
        assert_eq!(taken[0].get_str("concept").unwrap(), "Auth");
        assert!(db.write(|d| d.take_legacy_glossary()).unwrap().is_none());
        drop(dir);
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind() {
        let (_dir, db) = temp_db();
        let p = ObjectId::new();
        let result: Result<(), FileError> = db.write(|d| {
            d.insert("adrs", &doc! { "project_id": p, "adr_id": "A" })?;
            d.insert("adrs", &doc! { "project_id": p, "adr_id": "A" })?;
            Ok(())
        });
        assert!(result.unwrap_err().is_duplicate_key());
        let adrs: Vec<Document> = db.read(|d| d.all("adrs", None)).unwrap();
        assert!(adrs.is_empty());
    }

    #[test]
    fn update_changes_fields_in_place_and_keeps_the_rest() {
        let (_dir, db) = temp_db();
        let p = ObjectId::new();
        let id = db
            .write(|d| {
                d.insert(
                    "adrs",
                    &doc! { "project_id": p, "adr_id": "A", "status": "pending", "extra": 1 },
                )
            })
            .unwrap();
        let found = db
            .write(|d| {
                d.update("adrs", Some(p), "adr_id", "A", |doc| {
                    doc.insert("status", "accepted");
                })
            })
            .unwrap();
        assert!(found);
        let doc: Document = db
            .read(|d| d.find_one("adrs", None, "adr_id", "A"))
            .unwrap()
            .unwrap();
        assert_eq!(doc.get_str("status").unwrap(), "accepted");
        assert_eq!(doc.get_i32("extra").unwrap(), 1);
        assert_eq!(doc.get_object_id("_id").unwrap(), id);
        assert!(
            !db.write(|d| d.update("adrs", Some(p), "adr_id", "B", |_| {}))
                .unwrap()
        );
    }

    #[test]
    fn two_handles_on_one_file_see_each_others_writes() {
        let (dir, db) = temp_db();
        let other = FileDb::open(&dir.path().join("nested/local.db")).unwrap();
        db.write(|d| d.insert("projects", &doc! { "identifier": "github.com/a/b" }))
            .unwrap();
        let seen: Vec<Document> = other.read(|d| d.all("projects", None)).unwrap();
        assert_eq!(seen.len(), 1);
    }
}
