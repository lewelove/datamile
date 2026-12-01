//! Canonical compiled lock envelope.
//!
//! A lock is the single artifact every consumer reads: the media compiler
//! writes it, ingestion, logic, the server and action libraries read it. This
//! crate owns its shape, so no consumer re-implements a JSON pointer.

mod entity;
mod error;
mod lock_file;

#[cfg(test)]
mod tests;

pub use entity::{
    EntityLocation, EntityLock, ImageEdit, ImageEntry, ImageSource, ImageSourceFile,
    Images, Location, NodeLock, Nodes, Objects, TagScalar, TagValue, Tags,
};
pub use error::LockError;
pub use lock_file::{LOCK_SUFFIX, LockFile, WriteOutcome, is_lock_file, lock_path};
