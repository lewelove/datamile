use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

use crate::SelfWrites;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashMode {
    Compute,
    Skip,
}

/// File metadata embedded in locks: whole seconds since the Unix epoch and the
/// byte size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMeta {
    pub mtime: u64,
    pub byte_size: u64,
}

pub fn file_meta(meta: &std::fs::Metadata) -> std::io::Result<FileMeta> {
    let mtime = meta
        .modified()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(std::io::Error::other)?
        .as_secs();

    Ok(FileMeta {
        mtime,
        byte_size: meta.len(),
    })
}

/// Tagged, human-readable digest: `blake3-<standard base64>`.
#[must_use]
pub fn format_blake3_string(raw_hash: &[u8; 32]) -> String {
    format!("blake3-{}", STANDARD.encode(raw_hash))
}

/// Tagged digest of `bytes`; hashes the content when the caller does not
/// already hold it.
#[must_use]
pub fn blake3_string(bytes: &[u8]) -> String {
    format_blake3_string(blake3::hash(bytes).as_bytes())
}

pub fn read_file_info(
    path: &std::path::Path,
    rel_path: &str,
    hash_mode: HashMode,
) -> Result<serde_json::Value, anyhow::Error> {
    let m = std::fs::metadata(path)?;
    let meta = file_meta(&m)?;

    let hash_val = match hash_mode {
        HashMode::Compute => {
            let content = std::fs::read(path)?;
            let hash = blake3::hash(&content);
            let raw = hash.as_bytes();
            let address: String = URL_SAFE_NO_PAD.encode(raw).chars().take(16).collect();
            serde_json::json!({
                "string": format_blake3_string(raw),
                "address": address
            })
        }
        HashMode::Skip => serde_json::Value::Null,
    };

    Ok(serde_json::json!({
        "path": rel_path,
        "hash": hash_val,
        "mtime": meta.mtime,
        "byte_size": meta.byte_size
    }))
}

#[must_use]
pub fn calculate_blake3_address(content: &[u8]) -> String {
    let hash = blake3::hash(content);
    let raw = hash.as_bytes();
    URL_SAFE_NO_PAD.encode(raw).chars().take(16).collect()
}

/// Counter behind [`write_atomic`]'s temp names: the process id and this value
/// keep concurrent writers in one directory apart.
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const TEMP_PREFIX: &str = ".datamile-tmp-";

/// The temp name [`write_atomic`] will use for `path`. It is chosen, not drawn
/// at random, so a caller can record it before the file exists.
fn temp_path(path: &Path) -> PathBuf {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!("{TEMP_PREFIX}{}-{n}", std::process::id()))
}

/// Writes bytes through a temp file in the same directory, then renames.
///
/// A reader must never observe a half-written file: `path.exists()` only
/// becomes true once the whole content is on disk.
pub fn write_atomic(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    write_atomic_with_temp(path, bytes, None, &temp_path(path))
}

/// [`write_atomic`] that tells the watcher the write is its own.
///
/// Both paths it touches, the temp file and the target, are recorded in
/// `writes` before either exists, so a filesystem watcher ignores the create
/// and the rename. Callers writing inside a watched tree must use this one.
pub fn write_atomic_declared(
    path: &Path,
    bytes: impl AsRef<[u8]>,
    writes: &SelfWrites,
) -> io::Result<()> {
    write_atomic_with_temp(path, bytes, Some(writes), &temp_path(path))
}

/// [`write_atomic_declared`] with the caller choosing the temp path. Tests need
/// a name they can plant a stale file at.
pub(crate) fn write_atomic_with_temp(
    path: &Path,
    bytes: impl AsRef<[u8]>,
    writes: Option<&SelfWrites>,
    temp: &Path,
) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid file path: no parent directory",
        )
    })?;

    std::fs::create_dir_all(parent)?;

    if let Some(writes) = writes {
        writes.record(temp);
        writes.record(path);
    }

    // The guard also runs on unwind, so a panic after the records are made
    // removes the temp file and un-records both names.
    let mut guard = WriteGuard {
        temp,
        target: path,
        writes,
        keep: false,
    };

    write_then_rename(temp, bytes.as_ref(), path)?;
    guard.keep = true;

    Ok(())
}

/// Creates `temp` exclusively, writes it and renames it onto `path`.
///
/// A file left at the temp name by a crash is cleared once: only this writer
/// uses that name.
fn write_then_rename(temp: &Path, bytes: &[u8], path: &Path) -> io::Result<()> {
    let mut file = match create_new(temp) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            std::fs::remove_file(temp)?;
            create_new(temp)?
        }
        other => other?,
    };

    file.write_all(bytes)?;
    drop(file);
    std::fs::rename(temp, path)
}

/// Undoes a failed or panicked write: removes the temp file and drops the
/// self-write records, so a later user edit is not ignored.
struct WriteGuard<'a> {
    temp: &'a Path,
    target: &'a Path,
    writes: Option<&'a SelfWrites>,
    keep: bool,
}

impl Drop for WriteGuard<'_> {
    fn drop(&mut self) {
        if self.keep {
            return;
        }

        let _ = std::fs::remove_file(self.temp);
        if let Some(writes) = self.writes {
            writes.forget(self.temp);
            writes.forget(self.target);
        }
    }
}

fn create_new(path: &Path) -> io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    // Same owner-only mode the previous temp-file writer gave the target.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}
