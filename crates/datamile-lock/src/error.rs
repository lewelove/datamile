use std::path::PathBuf;

use thiserror::Error;

/// Everything that can go wrong while reading, validating or writing a lock.
///
/// Each variant names one failure class for a stored or compiled Lock.
#[derive(Debug, Error)]
pub enum LockError {
    #[error("Failed to read lock {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("Entity location path must be absolute: {}", .0.display())]
    RelativeLocation(PathBuf),

    #[error(
        "Lock '{media_type}' entity '{id}' has relative node path '{}'; recompile the lock",
        path.display()
    )]
    RelativeNodeLocation {
        media_type: String,
        id: String,
        path: PathBuf,
    },

    #[error("Lock JSON parse error: {0}")]
    Parse(serde_json::Error),

    #[error("Lock shape error: {0}")]
    Shape(String),

    #[error("{0}")]
    MediaTypeMismatch(String),

    #[error("Invalid target path: {0}")]
    InvalidTargetPath(String),

    /// A read-only entity is a per-entity failure, not a permission bug: the
    /// caller isolates it and keeps the previous state entry.
    #[error(
        "{} could not be updated; datamile cannot recompile on a read-only path",
        path.display()
    )]
    ReadOnly { path: PathBuf },

    #[error("Failed to write lock {path}: {source}")]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
}
