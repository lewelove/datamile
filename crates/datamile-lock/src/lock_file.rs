use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use datamile_fs::SelfWrites;
use serde::de::{self, Deserializer};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use crate::EntityLock;
use crate::error::LockError;

/// Suffix of a compiled lock: one lock per media type per entity dir.
pub const LOCK_SUFFIX: &str = ".lock.json";

/// Whether `path` names a compiled lock file.
///
/// A lock is always an output: scanning skips these and a compile may not read
/// one, so a lock can never feed the next lock.
#[must_use]
pub fn is_lock_file(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with(LOCK_SUFFIX))
}

/// `<dir>/<media_type>.lock.json`, the one place a lock path is built.
#[must_use]
pub fn lock_path(dir: &Path, media_type: &str) -> PathBuf {
    dir.join(format!("{media_type}{LOCK_SUFFIX}"))
}

/// One compiled lock: the media type that produced it and its root entity.
///
/// On disk it is the single-key envelope `{ "<media_type>": EntityLock }`.
#[derive(Debug, Clone, PartialEq)]
pub struct LockFile {
    pub media_type: String,
    pub entity: EntityLock,
}

impl LockFile {
    /// Reads `<dir>/<media_type>.lock.json` and checks the envelope names the
    /// requested media type.
    pub fn read(dir: &Path, media_type: &str) -> Result<Self, LockError> {
        let path = lock_path(dir, media_type);
        let raw = std::fs::read_to_string(&path).map_err(|source| LockError::Read {
            path: path.clone(),
            source,
        })?;

        Self::from_json_str(media_type, &raw)
    }

    /// Parses one stored lock from JSON text.
    ///
    /// The text must be valid JSON with a one-key envelope and absolute
    /// Entity and Node location paths. The returned lock takes its Media type
    /// from the envelope.
    pub fn parse(raw: &str) -> Result<Self, LockError> {
        let mut entries: BTreeMap<String, EntityLock> =
            serde_json::from_str(raw).map_err(json_error)?;

        if entries.len() != 1 {
            return Err(LockError::MediaTypeMismatch(envelope_error(entries.len())));
        }

        let (media_type, entity) = entries
            .pop_first()
            .expect("the envelope held exactly one key");
        let lock = Self { media_type, entity };
        lock.check_paths()?;

        Ok(lock)
    }

    /// Parses one stored lock and checks that its envelope names `media_type`.
    pub fn from_json_str(media_type: &str, raw: &str) -> Result<Self, LockError> {
        let lock = Self::parse(raw)?;
        if lock.media_type != media_type {
            return Err(LockError::MediaTypeMismatch(format!(
                "Lock names media type '{}' but '{media_type}' was requested",
                lock.media_type
            )));
        }

        Ok(lock)
    }

    /// Checks that the Entity and Node location paths are absolute.
    fn check_paths(&self) -> Result<(), LockError> {
        let root = self.entity.location.path();
        if !root.is_absolute() {
            return Err(LockError::RelativeLocation(root.to_path_buf()));
        }

        if let Some(path) = self.entity.relative_node_path() {
            return Err(LockError::RelativeNodeLocation {
                media_type: self.media_type.clone(),
                id: self.entity.id.clone(),
                path: path.to_path_buf(),
            });
        }

        if let Some((namespace, path)) = self.entity.relative_image_source() {
            return Err(LockError::Shape(format!(
                "entity '{}' image '{namespace}' source path must be absolute: {}",
                self.entity.id,
                path.display()
            )));
        }

        Ok(())
    }

    /// Pretty JSON with the entity's key order, ready to write byte for byte.
    pub fn to_json_pretty(&self) -> Result<String, LockError> {
        serde_json::to_string_pretty(self).map_err(|error| {
            LockError::Shape(format!("lock cannot be serialized: {error}"))
        })
    }

    /// Writes the lock only when its bytes differ from disk.
    ///
    /// An `active_writes` set records the temp path and the target before
    /// either exists, so a filesystem watcher ignores this process's own write.
    pub fn write_if_changed(
        &self,
        dir: &Path,
        active_writes: Option<&SelfWrites>,
    ) -> Result<WriteOutcome, LockError> {
        let path = lock_path(dir, &self.media_type);
        let json = self.to_json_pretty()?;

        if std::fs::read_to_string(&path).is_ok_and(|old| old == json) {
            return Ok(WriteOutcome { modified: false });
        }

        let written = active_writes.map_or_else(
            || datamile_fs::write_atomic(&path, &json),
            |writes| datamile_fs::write_atomic_declared(&path, &json, writes),
        );

        written.map_err(|source| write_error(path, source))?;

        Ok(WriteOutcome { modified: true })
    }
}

/// Maps a JSON read failure to its error identifier.
///
/// A syntax failure is `Parse` and keeps the parser line and column. A data
/// failure is `Shape` because the text is valid JSON that breaks a lock field
/// or value rule.
fn json_error(error: serde_json::Error) -> LockError {
    if matches!(
        error.classify(),
        serde_json::error::Category::Syntax | serde_json::error::Category::Eof
    ) {
        return LockError::Parse(error);
    }

    LockError::Shape(error.to_string())
}

/// The message for an envelope that does not hold exactly one key.
fn envelope_error(count: usize) -> String {
    format!("a lock holds exactly one media type, found {count}")
}

fn write_error(path: PathBuf, source: std::io::Error) -> LockError {
    match source.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => {
            LockError::ReadOnly { path }
        }
        _ => LockError::Write { path, source },
    }
}

/// Whether [`LockFile::write_if_changed`] touched the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteOutcome {
    pub modified: bool,
}

impl Serialize for LockFile {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(&self.media_type, &self.entity)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for LockFile {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut entries = BTreeMap::<String, EntityLock>::deserialize(deserializer)?;
        if entries.len() != 1 {
            return Err(de::Error::custom(envelope_error(entries.len())));
        }

        let (media_type, entity) = entries
            .pop_first()
            .expect("the envelope held exactly one key");
        let lock = Self { media_type, entity };
        lock.check_paths().map_err(de::Error::custom)?;

        Ok(lock)
    }
}
