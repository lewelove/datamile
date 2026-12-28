//! Canonical compiled lock envelope.
//!
//! A lock is the single artifact every consumer reads: the media compiler
//! writes it, ingestion, logic, the server and action libraries read it. This
//! crate owns its shape, so no consumer re-implements a JSON pointer.

mod entity;
mod error;
mod lock_file;
mod path;

#[cfg(test)]
mod tests;

pub use entity::{
    EntityKey, EntityLocation, EntityLock, ImageEdit, ImageEntry, ImageSource,
    ImageSourceFile, Images, Info, Location, NodeLock, Nodes, Objects, TagValueError,
    Tags, info_name_error, info_number_error, tag_value_error,
};
pub use error::LockError;
pub use lock_file::{LOCK_SUFFIX, LockFile, WriteOutcome, is_lock_file, lock_path};
pub use path::{ExpandedLocator, Locator, Step, Steps, expand_locator, parse_locator};
