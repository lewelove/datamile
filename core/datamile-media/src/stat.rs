//! State entries: what one root entity looked like at the end of the last
//! compile pass, so the next pass can tell a clean root from a dirty one.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use datamile_lock::is_lock_file;
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// Change detector for one file: its nanosecond mtime and its byte size.
#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct FileStat {
    pub mtime: u128,
    pub size: u64,
}

impl FileStat {
    /// Reads the stat of `meta`.
    ///
    /// A failed read is an error, never a guessed zero: the value keys a
    /// cache entry and decides whether a root entity is dirty.
    pub fn read(meta: &std::fs::Metadata) -> std::io::Result<Self> {
        let stamp = datamile_fs::file_stamp(meta)?;

        Ok(Self {
            mtime: stamp.mtime_ns,
            size: stamp.byte_size,
        })
    }
}

#[must_use]
pub(crate) fn calculate_path_hash(path: &Path) -> String {
    blake3::hash(path.as_os_str().as_encoded_bytes())
        .to_hex()
        .to_string()
}

/// Fingerprints for one root entity: the walked files plus the external files.
///
/// A path outside the root entity's directory is an external dependency; root
/// entities cannot nest, so every path is internal to at most one of them.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Eq, Debug)]
pub struct RootState {
    pub files: BTreeMap<PathBuf, FileStat>,
    /// Stat of `<dir>/<media_type>.lock.json` at the end of the last pass.
    ///
    /// `None` means the entry predates lock tracking, so the root recompiles
    /// once after an upgrade.
    #[serde(default)]
    pub lock_stat: Option<FileStat>,
}

/// One media root's state file, keyed by root entity directory.
pub type RootStates = BTreeMap<PathBuf, RootState>;

/// Every source file under `dir`, keyed by absolute path.
///
/// Compiled locks are skipped: they are outputs, so they never fingerprint an
/// entity and adding one must not make the entity dirty. A walk or stat error
/// is returned, never skipped: dropping a file from the map would leave the
/// root looking clean and it would never recompile.
pub(crate) fn walk_files(dir: &Path) -> Result<BTreeMap<PathBuf, FileStat>> {
    let mut files = BTreeMap::new();

    for entry in walkdir::WalkDir::new(dir).follow_links(true) {
        let entry = entry.with_context(|| format!("failed to walk {}", dir.display()))?;
        if !entry.file_type().is_file() || is_lock_file(entry.path()) {
            continue;
        }

        let meta = entry
            .metadata()
            .with_context(|| format!("failed to stat {}", entry.path().display()))?;
        files.insert(entry.path().to_path_buf(), FileStat::read(&meta)?);
    }

    Ok(files)
}

/// The full fingerprint map for a root entity.
///
/// Its walked files plus the stat of every external file it read. An external
/// file that no longer exists is dropped, which makes the next pass retry the
/// compile.
pub(crate) fn root_files(
    dir: &Path,
    external: &[PathBuf],
) -> Result<BTreeMap<PathBuf, FileStat>> {
    let mut files = walk_files(dir)?;

    for dep in external {
        match fs::metadata(dep) {
            Ok(meta) => {
                files.insert(dep.clone(), FileStat::read(&meta)?);
            }
            // A vanished external file drops out so the next pass retries the
            // compile. Any other read error is real and must fail the pass.
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to stat {}", dep.display()));
            }
        }
    }

    Ok(files)
}

/// The dirty rule: no state entry, no recorded lock stat, a changed walked set,
/// a changed or missing external file, or a missing or changed lock on disk.
#[must_use]
pub(crate) fn root_is_dirty(
    dir: &Path,
    media_type: &str,
    walked: &BTreeMap<PathBuf, FileStat>,
    entry: Option<&RootState>,
) -> bool {
    let Some(entry) = entry else {
        return true;
    };
    let Some(lock_stat) = entry.lock_stat else {
        return true;
    };

    walked_changed(dir, walked, entry)
        || external_changed(dir, entry)
        || lock_changed(dir, media_type, lock_stat)
}

/// The walked set must match the internal part of the recorded map exactly.
fn walked_changed(
    dir: &Path,
    walked: &BTreeMap<PathBuf, FileStat>,
    entry: &RootState,
) -> bool {
    let internal = entry
        .files
        .keys()
        .filter(|path| path.starts_with(dir))
        .count();

    if internal != walked.len() {
        return true;
    }

    walked
        .iter()
        .any(|(path, stat)| entry.files.get(path) != Some(stat))
}

/// An external file that changed or vanished invalidates the root.
fn external_changed(dir: &Path, entry: &RootState) -> bool {
    entry
        .files
        .iter()
        .filter(|(path, _)| !path.starts_with(dir))
        .any(|(path, stat)| {
            fs::metadata(path)
                .and_then(|meta| FileStat::read(&meta))
                .map_or(true, |found| found != *stat)
        })
}

/// A deleted or hand-edited lock means the artifact is not the one this entry
/// recorded, whatever the source files say.
fn lock_changed(dir: &Path, media_type: &str, recorded: FileStat) -> bool {
    let path = datamile_lock::lock_path(dir, media_type);

    fs::metadata(path)
        .and_then(|meta| FileStat::read(&meta))
        .map_or(true, |found| found != recorded)
}

/// Reads a state file. A missing file is empty; an unparsable one is an error,
/// because treating it as empty would report every root entity as removed.
pub fn load_state(path: &Path) -> anyhow::Result<RootStates> {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content)
            .with_context(|| format!("failed to parse state file {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RootStates::new()),
        Err(e) => Err(e)
            .with_context(|| format!("failed to read state file {}", path.display())),
    }
}

/// Writes a state file atomically, sorted, and skipped when the bytes match.
pub fn save_state(states: &RootStates, path: &Path) -> anyhow::Result<()> {
    let content = serde_json::to_string_pretty(states)?;
    if fs::read_to_string(path).is_ok_and(|old| old == content) {
        return Ok(());
    }
    datamile_fs::write_atomic(path, &content)?;

    Ok(())
}
