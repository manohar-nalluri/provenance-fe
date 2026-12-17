//! The Search Index: an SQLite file, separate from the Local DB and rebuilt from it at will,
//! holding every Section of every Decision Record twice: in an FTS5 table for BM25 keyword
//! ranking and in a sqlite-vec table for nearest-neighbour search on embeddings. Contexts are
//! kept by Section hash, so an unchanged Section never needs a new one.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Mutex, MutexGuard, Once},
    time::Duration,
};

use rusqlite::{Connection, OptionalExtension, params};

use super::models::words;

/// Where the Search Index lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexLocation {
    /// `search-index.db` next to the Local DB file, or in the app's data folder when the Local
    /// DB is a MongoDB server. The default.
    Beside,
    File(PathBuf),
    /// Only in memory, gone when the server stops. For tests.
    Memory,
}

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("could not open the search index {0}: {1}")]
    Open(PathBuf, String),
    #[error("search index: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the search index is unusable after an earlier failure")]
    Poisoned,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
-- One row per Section. `text` is what was indexed (header, Context, Section text);
-- `context` the Context it was indexed with; `vector_model` the Embedder whose vector
-- `vectors` holds for it, NULL while it has none.
CREATE TABLE IF NOT EXISTS sections (
    id INTEGER PRIMARY KEY,
    project_id TEXT NOT NULL,
    adr_id TEXT NOT NULL,
    section TEXT NOT NULL,
    hash TEXT NOT NULL,
    context TEXT,
    text TEXT NOT NULL,
    vector_model TEXT,
    UNIQUE (project_id, adr_id, section)
);
-- BM25 over the indexed text; rowid = sections.id. Porter stemming, so `refunds` finds
-- `refund`.
CREATE VIRTUAL TABLE IF NOT EXISTS sections_fts USING fts5(text, tokenize = 'porter unicode61');
-- Contexts by Section hash: survive a rebuild of everything else.
CREATE TABLE IF NOT EXISTS contexts (hash TEXT PRIMARY KEY, context TEXT NOT NULL);
";

/// What the index holds for one Section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Indexed {
    pub id: i64,
    pub hash: String,
    pub context: Option<String>,
}

/// An open Search Index. Every call is short; the connection is shared behind a lock.
pub(crate) struct Index {
    conn: Mutex<Connection>,
}

static VEC_EXTENSION: Once = Once::new();

/// Makes sqlite-vec available to every connection opened from now on.
fn register_vec_extension() {
    VEC_EXTENSION.call_once(|| {
        // SAFETY: `sqlite3_vec_init` is sqlite-vec's extension entry point, with the signature
        // `sqlite3_auto_extension` expects; it is registered once, before any index connection.
        unsafe {
            #[allow(clippy::missing_transmute_annotations)]
            rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute(
                sqlite_vec::sqlite3_vec_init as *const (),
            )));
        }
    });
}

impl Index {
    /// Opens (creating if needed) the index at `path`, or one in memory if `None`.
    pub fn open(path: Option<&PathBuf>) -> Result<Self, IndexError> {
        register_vec_extension();
        let conn = match path {
            None => Connection::open_in_memory()?,
            Some(path) => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| IndexError::Open(path.clone(), e.to_string()))?;
                }
                let conn = Connection::open(path)
                    .map_err(|e| IndexError::Open(path.clone(), e.to_string()))?;
                conn.busy_timeout(Duration::from_secs(10))?;
                conn.pragma_update(None, "journal_mode", "WAL")?;
                conn
            }
        };
        conn.execute_batch(SCHEMA)?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>, IndexError> {
        self.conn.lock().map_err(|_| IndexError::Poisoned)
    }

    /// Readies the vector table for `model` vectors of `dimensions`. If it held another
    /// model's vectors, they are dropped and every Section is left to embed again.
    pub fn use_model(&self, model: &str, dimensions: usize) -> Result<(), IndexError> {
        let conn = self.conn()?;
        let current: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'vector_model'", [], |r| r.get(0))
            .optional()?;
        let wanted = format!("{model}/{dimensions}");
        if current.as_deref() == Some(wanted.as_str()) {
            return Ok(());
        }
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS vectors;
             CREATE VIRTUAL TABLE vectors USING vec0(
                 section_id INTEGER PRIMARY KEY,
                 project_id TEXT PARTITION KEY,
                 embedding FLOAT[{dimensions}] distance_metric=cosine
             );
             UPDATE sections SET vector_model = NULL;"
        ))?;
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('vector_model', ?1)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![wanted],
        )?;
        Ok(())
    }

    /// Every Section the index holds for `project`, by (ADR ID, Section key).
    pub fn indexed(&self, project: &str) -> Result<HashMap<(String, String), Indexed>, IndexError> {
        let conn = self.conn()?;
        let mut statement = conn
            .prepare("SELECT id, adr_id, section, hash, context FROM sections WHERE project_id = ?1")?;
        let rows = statement.query_map(params![project], |r| {
            Ok((
                (r.get::<_, String>(1)?, r.get::<_, String>(2)?),
                Indexed { id: r.get(0)?, hash: r.get(3)?, context: r.get(4)? },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Writes a Section's indexed text, replacing what was there; its vector is dropped until
    /// [`Index::set_vector`] gives it a new one.
    pub fn put(
        &self,
        project: &str,
        adr_id: &str,
        section: &str,
        hash: &str,
        context: Option<&str>,
        text: &str,
    ) -> Result<(), IndexError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let id: i64 = tx.query_row(
            "INSERT INTO sections (project_id, adr_id, section, hash, context, text, vector_model)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)
             ON CONFLICT (project_id, adr_id, section) DO UPDATE SET
                 hash = excluded.hash, context = excluded.context, text = excluded.text,
                 vector_model = NULL
             RETURNING id",
            params![project, adr_id, section, hash, context, text],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM sections_fts WHERE rowid = ?1", params![id])?;
        tx.execute("INSERT INTO sections_fts (rowid, text) VALUES (?1, ?2)", params![id, text])?;
        if has_vectors(&tx)? {
            tx.execute("DELETE FROM vectors WHERE section_id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes Sections by id.
    pub fn remove(&self, ids: &[i64]) -> Result<(), IndexError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let vectors = has_vectors(&tx)?;
        for id in ids {
            tx.execute("DELETE FROM sections WHERE id = ?1", params![id])?;
            tx.execute("DELETE FROM sections_fts WHERE rowid = ?1", params![id])?;
            if vectors {
                tx.execute("DELETE FROM vectors WHERE section_id = ?1", params![id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// The `project`'s Sections with no vector from `model` yet: (id, indexed text).
    pub fn unembedded(&self, project: &str, model: &str) -> Result<Vec<(i64, String)>, IndexError> {
        let conn = self.conn()?;
        let mut statement = conn.prepare(
            "SELECT id, text FROM sections
             WHERE project_id = ?1 AND (vector_model IS NULL OR vector_model != ?2)
             ORDER BY id",
        )?;
        let rows = statement.query_map(params![project, model], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stores `model`'s vector for Section `id`.
    pub fn set_vector(
        &self,
        id: i64,
        project: &str,
        model: &str,
        vector: &[f32],
    ) -> Result<(), IndexError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM vectors WHERE section_id = ?1", params![id])?;
        tx.execute(
            "INSERT INTO vectors (section_id, project_id, embedding) VALUES (?1, ?2, ?3)",
            params![id, project, as_bytes(vector)],
        )?;
        tx.execute("UPDATE sections SET vector_model = ?1 WHERE id = ?2", params![model, id])?;
        tx.commit()?;
        Ok(())
    }

    /// The stored Context of a Section with this hash, if any.
    pub fn context(&self, hash: &str) -> Result<Option<String>, IndexError> {
        Ok(self
            .conn()?
            .query_row("SELECT context FROM contexts WHERE hash = ?1", params![hash], |r| r.get(0))
            .optional()?)
    }

    /// Stores Contexts by Section hash.
    pub fn store_contexts(&self, contexts: &[(String, String)]) -> Result<(), IndexError> {
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        for (hash, context) in contexts {
            tx.execute(
                "INSERT INTO contexts (hash, context) VALUES (?1, ?2)
                 ON CONFLICT (hash) DO UPDATE SET context = excluded.context",
                params![hash, context],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Up to `k` of the `project`'s Sections ranked by BM25 against any word of `query`, best
    /// first: (id, ADR ID, Section key).
    pub fn keyword(
        &self,
        project: &str,
        query: &str,
        k: usize,
    ) -> Result<Vec<(i64, String, String)>, IndexError> {
        let mut terms = words(query);
        terms.sort();
        terms.dedup();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        // Each word quoted (FTS5 syntax in a query is never interpreted) and any of them may
        // match; BM25 rewards the Sections that match more, and rarer, words.
        let expression = terms
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(" OR ");
        let conn = self.conn()?;
        let mut statement = conn.prepare(
            "SELECT s.id, s.adr_id, s.section FROM sections_fts f
             JOIN sections s ON s.id = f.rowid
             WHERE sections_fts MATCH ?1 AND s.project_id = ?2
             ORDER BY bm25(sections_fts), s.id
             LIMIT ?3",
        )?;
        let rows = statement.query_map(params![expression, project, k as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Up to `k` of the `project`'s Sections nearest to `vector` by cosine distance, nearest
    /// first: (id, ADR ID, Section key). None before [`Index::use_model`].
    pub fn nearest(
        &self,
        project: &str,
        vector: &[f32],
        k: usize,
    ) -> Result<Vec<(i64, String, String)>, IndexError> {
        let conn = self.conn()?;
        if !has_vectors(&conn)? {
            return Ok(Vec::new());
        }
        let mut statement = conn.prepare(
            "SELECT s.id, s.adr_id, s.section FROM (
                 SELECT section_id, distance FROM vectors
                 WHERE embedding MATCH ?1 AND k = ?2 AND project_id = ?3
             ) v JOIN sections s ON s.id = v.section_id
             ORDER BY v.distance, s.id",
        )?;
        let rows = statement.query_map(params![as_bytes(vector), k as i64, project], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

fn has_vectors(conn: &Connection) -> Result<bool, rusqlite::Error> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'vectors')",
        [],
        |r| r.get(0),
    )
}

/// A vector as sqlite-vec reads it: little-endian 32-bit floats.
fn as_bytes(vector: &[f32]) -> Vec<u8> {
    vector.iter().flat_map(|x| x.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(values: &[f32]) -> Vec<f32> {
        let mut v = [0.0f32; 4];
        v[..values.len()].copy_from_slice(values);
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / norm).collect()
    }

    fn index_with_two() -> Index {
        let index = Index::open(None).unwrap();
        index.use_model("m", 4).unwrap();
        index.put("p", "A1", "summary", "h1", None, "Refunds are retried nightly").unwrap();
        index.put("p", "A2", "summary", "h2", None, "The logo is blue").unwrap();
        index.put("other", "B1", "summary", "h3", None, "Refunds elsewhere").unwrap();
        index
    }

    #[test]
    fn keyword_search_stems_and_stays_in_its_project() {
        let index = index_with_two();
        let found = index.keyword("p", "refund retry", 10).unwrap();
        let ids: Vec<&str> = found.iter().map(|(_, adr, _)| adr.as_str()).collect();
        assert_eq!(ids, ["A1"]);
        // FTS5 syntax in the query is taken as words.
        assert!(index.keyword("p", "\"NEAR( * OR", 10).unwrap().is_empty());
    }

    #[test]
    fn nearest_neighbours_are_ranked_by_cosine_distance_within_the_project() {
        let index = index_with_two();
        let rows = index.unembedded("p", "m").unwrap();
        assert_eq!(rows.len(), 2);
        index.set_vector(rows[0].0, "p", "m", &unit(&[1.0, 0.0])).unwrap();
        index.set_vector(rows[1].0, "p", "m", &unit(&[0.0, 1.0])).unwrap();
        let near: Vec<String> = index
            .nearest("p", &unit(&[0.2, 1.0]), 5)
            .unwrap()
            .into_iter()
            .map(|(_, adr, _)| adr)
            .collect();
        assert_eq!(near, ["A2", "A1"]);
        assert!(index.unembedded("p", "m").unwrap().is_empty());
    }

    #[test]
    fn rewriting_a_section_drops_its_vector_and_a_new_model_drops_them_all() {
        let index = index_with_two();
        for (id, _) in index.unembedded("p", "m").unwrap() {
            index.set_vector(id, "p", "m", &unit(&[1.0])).unwrap();
        }
        index.put("p", "A1", "summary", "h1b", Some("ctx"), "Refunds, now hourly").unwrap();
        assert_eq!(index.unembedded("p", "m").unwrap().len(), 1);
        index.use_model("m2", 4).unwrap();
        assert_eq!(index.unembedded("p", "m2").unwrap().len(), 2);
        let held = index.indexed("p").unwrap();
        let a1 = &held[&("A1".to_owned(), "summary".to_owned())];
        assert_eq!((a1.hash.as_str(), a1.context.as_deref()), ("h1b", Some("ctx")));
    }

    #[test]
    fn removed_sections_are_found_by_neither_search() {
        let index = index_with_two();
        let (id, _) = index.unembedded("p", "m").unwrap()[0].clone();
        index.set_vector(id, "p", "m", &unit(&[1.0])).unwrap();
        index.remove(&[id]).unwrap();
        assert!(index.keyword("p", "refunds", 5).unwrap().is_empty());
        assert!(index.nearest("p", &unit(&[1.0]), 5).unwrap().iter().all(|(i, _, _)| *i != id));
    }

    #[test]
    fn contexts_are_kept_by_hash() {
        let index = Index::open(None).unwrap();
        assert_eq!(index.context("h").unwrap(), None);
        index.store_contexts(&[("h".into(), "About refunds.".into())]).unwrap();
        assert_eq!(index.context("h").unwrap().as_deref(), Some("About refunds."));
    }
}
