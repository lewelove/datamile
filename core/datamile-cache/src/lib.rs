use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use thiserror::Error;

mod stat;

/// Every cached reader result lives here, regardless of media type.
const OBJECTS_DIR: &str = "objects";

#[cfg(test)]
mod tests;

pub use stat::{
    EntityKey, FileStat, RootState, RootStates, calculate_path_hash, load_state,
    root_files, root_is_dirty, save_state, walk_files,
};

#[derive(Error, Debug)]
pub enum CacheError {
    #[error("Invalid file extension: Expected '{expected}' in {path}")]
    InvalidFileExtension { path: PathBuf, expected: String },

    #[error("IO Error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Parse Error: Failed to parse JSON in {path}: {source}")]
    JsonParse {
        path: PathBuf,
        source: serde_json::Error,
    },

    #[error("Parse Error: Failed to parse TOML in {path}: {source}")]
    TomlParse {
        path: PathBuf,
        source: toml::de::Error,
    },

    #[error("Serialization Error: {0}")]
    JsonSerialize(#[from] serde_json::Error),
}

/// File format a cached object reader parses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectFormat {
    Json,
    Toml,
}

impl ObjectFormat {
    /// Reader name from the stdlib `d.fs` API, used as the cache entry key.
    const fn reader_key(self) -> &'static str {
        match self {
            Self::Json => "read_json",
            Self::Toml => "read_toml",
        }
    }
}

/// Separates the key bytes from the stat bytes in the cache hash.
const HASH_SEPARATOR: u8 = 0;

/// Reads a JSON or TOML document, parsing it at most once per
/// `(reader, canonical path, size, mtime)`.
///
/// The requested format comes from `path`, so a symlink is parsed as the reader
/// asked for, not as the target's extension.
pub fn read_object_cached_canonical(
    path: &Path,
    canon_path: &Path,
    cache_root: &Path,
) -> Result<Value, CacheError> {
    let format = object_format(path)?;

    read_object_cached_canonical_with_format(path, canon_path, cache_root, format)
}

/// [`read_object_cached_canonical`] with a caller-chosen format.
///
/// A host reader such as `d.fs.read_json` already knows the format, so the
/// file extension must not override it. A `.txt` file read by `read_json` is
/// parsed as JSON, and the cache entry still belongs to the JSON reader.
pub fn read_object_cached_canonical_with_format(
    path: &Path,
    canon_path: &Path,
    cache_root: &Path,
    format: ObjectFormat,
) -> Result<Value, CacheError> {
    read_or_compute_cached_at(
        path,
        canon_path,
        cache_root,
        format.reader_key(),
        |source| parse_object(source, format),
    )
}

fn object_format(path: &Path) -> Result<ObjectFormat, CacheError> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");

    if ext.eq_ignore_ascii_case("json") {
        return Ok(ObjectFormat::Json);
    }

    if ext.eq_ignore_ascii_case("toml") {
        return Ok(ObjectFormat::Toml);
    }

    Err(CacheError::InvalidFileExtension {
        path: path.to_path_buf(),
        expected: "json or toml".to_string(),
    })
}

/// Returns the cached value for `path` under the reader `key`, or computes
/// and persists it.
///
/// The key also covers the file's size, nanosecond mtime and canonical path,
/// so an edit misses at once and distinct readers never share a file.
pub fn read_or_compute_cached<T, E, F>(
    path: &Path,
    cache_root: &Path,
    key: &str,
    compute: F,
) -> Result<T, E>
where
    T: Serialize + DeserializeOwned,
    E: From<std::io::Error>,
    F: FnOnce(&Path) -> Result<T, E>,
{
    let canon_path = canonical_path(path);

    read_or_compute_cached_at(path, &canon_path, cache_root, key, compute)
}

/// [`read_or_compute_cached`] for a path that is already canonical.
pub fn read_or_compute_cached_canonical<T, E, F>(
    canon_path: &Path,
    cache_root: &Path,
    key: &str,
    compute: F,
) -> Result<T, E>
where
    T: Serialize + DeserializeOwned,
    E: From<std::io::Error>,
    F: FnOnce(&Path) -> Result<T, E>,
{
    read_or_compute_cached_at(canon_path, canon_path, cache_root, key, compute)
}

fn read_or_compute_cached_at<T, E, F>(
    path: &Path,
    canon_path: &Path,
    cache_root: &Path,
    key: &str,
    compute: F,
) -> Result<T, E>
where
    T: Serialize + DeserializeOwned,
    E: From<std::io::Error>,
    F: FnOnce(&Path) -> Result<T, E>,
{
    let stat = FileStat::from(&fs::metadata(path)?);
    let cache_file = disk_cache_file(cache_root, canon_path, key, stat);

    if let Some(cached) = read_cached_value(&cache_file) {
        return Ok(cached);
    }

    let computed = compute(path)?;

    if let Ok(json_str) = serde_json::to_string(&computed) {
        let _ = datamile_fs::write_atomic(&cache_file, &json_str);
    }

    Ok(computed)
}

fn canonical_path(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// One file per `(reader, stat, canonical path)`: a stale or sibling reader
/// simply misses instead of reading someone else's payload.
fn disk_cache_file(
    cache_root: &Path,
    canon_path: &Path,
    key: &str,
    stat: FileStat,
) -> PathBuf {
    let mut hasher = blake3::Hasher::new();
    hasher.update(key.as_bytes());
    hasher.update(&[HASH_SEPARATOR]);
    hasher.update(&stat.size.to_le_bytes());
    hasher.update(&stat.mtime.to_le_bytes());
    hasher.update(canon_path.as_os_str().as_encoded_bytes());

    cache_root
        .join(OBJECTS_DIR)
        .join(format!("{}.json", hasher.finalize().to_hex()))
}

/// The stored value, or `None` after dropping a file that no longer parses.
fn read_cached_value<T: DeserializeOwned>(cache_file: &Path) -> Option<T> {
    let content = fs::read_to_string(cache_file).ok()?;
    let parsed = serde_json::from_str(&content);

    if parsed.is_err() {
        let _ = fs::remove_file(cache_file);
    }

    parsed.ok()
}

fn parse_object(path: &Path, format: ObjectFormat) -> Result<Value, CacheError> {
    let raw = fs::read_to_string(path)?;

    if raw.trim().is_empty() {
        return Ok(Value::Null);
    }

    match format {
        ObjectFormat::Json => {
            serde_json::from_str::<Value>(&raw).map_err(|source| CacheError::JsonParse {
                path: path.to_path_buf(),
                source,
            })
        }
        ObjectFormat::Toml => {
            let toml_val = toml::from_str::<toml::Value>(&raw).map_err(|source| {
                CacheError::TomlParse {
                    path: path.to_path_buf(),
                    source,
                }
            })?;

            Ok(datamile_fs::toml_to_json(toml_val))
        }
    }
}
