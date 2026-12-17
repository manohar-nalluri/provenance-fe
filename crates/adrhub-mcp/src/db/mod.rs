//! Where the Local DB lives: a file on this Mac (the default), or a MongoDB server when
//! `MONGO_URI` is set. Both hold the hub's collections in the same shape.

pub(crate) mod file;

pub use file::FileError;

use crate::config::Backend;

/// An open Local DB.
#[derive(Clone, Debug)]
pub(crate) enum Db {
    Mongo(mongodb::Database),
    File(file::FileDb),
}

impl Db {
    /// Opens the Local DB. A file is created (with every collection) if it doesn't exist yet;
    /// a MongoDB client connects lazily, on first use.
    pub async fn open(backend: &Backend) -> Result<Self, DbError> {
        Ok(match backend {
            Backend::File(path) => Db::File(file::FileDb::open(path)?),
            Backend::Mongo { uri, db } => {
                Db::Mongo(mongodb::Client::with_uri_str(uri).await?.database(db))
            }
        })
    }
}

/// The Local DB failed.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Mongo(#[from] mongodb::error::Error),
    #[error(transparent)]
    File(#[from] FileError),
}
