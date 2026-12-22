use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use datamile_fs::SelfWrites;
use serde::de::{self, Deserializer};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};

use crate::error::LockError;
use crate::{EntityLock, Step};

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

    /// Parses the envelope, checks it names `media_type`, and refuses a
    /// relative Node Location path so an old lock must be recompiled.
    pub fn from_json_str(media_type: &str, raw: &str) -> Result<Self, LockError> {
        let lock: Self = serde_json::from_str(raw)?;
        if lock.media_type != media_type {
            return Err(LockError::MediaTypeMismatch {
                expected: media_type.to_string(),
                found: lock.media_type,
            });
        }

        if let Some(path) = lock.entity.relative_node_path() {
            return Err(LockError::RelativeNodeLocation {
                media_type: lock.media_type.clone(),
                id: lock.entity.id.clone(),
                path: path.to_path_buf(),
            });
        }

        Ok(lock)
    }

    /// Pretty JSON with the entity's key order, ready to write byte for byte.
    pub fn to_json_pretty(&self) -> Result<String, LockError> {
        Ok(serde_json::to_string_pretty(self)?)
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

    /// Walks `path` from this lock's root and fails when a step does not land.
    ///
    /// The first step must name this lock's media type. Every later key reads
    /// an object field and every later 1-based index reads an array item.
    pub fn validate_path(&self, path: &[Step]) -> Result<(), LockError> {
        crate::path::validate_path(&self.media_type, &self.entity, path)
    }

    /// Drops `nodes` below `depth` levels of children, mutating in place.
    ///
    /// `0` drops the root's nodes, `1` keeps the children but drops theirs.
    pub fn truncate(&mut self, depth: usize) {
        self.entity.truncate(depth);
    }

    /// [`truncate`](Self::truncate) on a copy, for a read-only response body.
    #[must_use]
    pub fn truncated(&self, depth: usize) -> Self {
        let mut lock = self.clone();
        lock.truncate(depth);

        lock
    }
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
            return Err(de::Error::custom(format!(
                "a lock holds exactly one media type, found {}",
                entries.len()
            )));
        }

        let (media_type, entity) = entries
            .pop_first()
            .ok_or_else(|| de::Error::custom("a lock holds exactly one media type"))?;

        Ok(Self { media_type, entity })
    }
}
