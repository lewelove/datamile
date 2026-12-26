//! One shared digest over a configuration directory.
//!
//! The daemon stores the digest of the committed configuration. A CLI computes
//! the same digest before it evaluates `init.lua`, so a changed directory
//! fails before any Lua code runs.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, anyhow};

/// The opaque digest of one configuration directory.
///
/// The walk uses each regular file's relative path, modification time, and
/// byte size. A symlink to a regular file contributes the target metadata
/// under the symlink path. A directory symlink and every other non-regular
/// entry contribute nothing. A dangling symlink or a walk or stat error fails
/// and names the path.
pub fn config_digest(dir: &Path) -> Result<String> {
    let root = dir.canonicalize().with_context(|| {
        format!("cannot resolve configuration directory '{}'", dir.display())
    })?;
    let mut files = Vec::new();
    collect_files(&root, Path::new(""), &mut files)?;
    files.sort_by(|left, right| left.relative.cmp(&right.relative));

    let mut hasher = blake3::Hasher::new();
    for file in files {
        let relative = file.relative.as_os_str().as_encoded_bytes();
        hasher.update(&(relative.len() as u64).to_le_bytes());
        hasher.update(relative);
        hasher.update(&file.mtime_secs.to_le_bytes());
        hasher.update(&file.mtime_nanos.to_le_bytes());
        hasher.update(&file.size.to_le_bytes());
    }

    Ok(hasher.finalize().to_hex().to_string())
}

/// One regular file reached by the digest walk.
struct DigestFile {
    relative: PathBuf,
    mtime_secs: u64,
    mtime_nanos: u32,
    size: u64,
}

fn collect_files(dir: &Path, relative: &Path, files: &mut Vec<DigestFile>) -> Result<()> {
    let entries = std::fs::read_dir(dir).with_context(|| {
        format!("cannot read configuration directory '{}'", dir.display())
    })?;

    for entry in entries {
        let entry = entry
            .with_context(|| format!("cannot read an entry in '{}'", dir.display()))?;
        let path = entry.path();
        let child_relative = relative.join(entry.file_name());
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| anyhow!("cannot stat '{}': {error}", path.display()))?;

        if metadata.file_type().is_symlink() {
            let target = std::fs::metadata(&path)
                .map_err(|error| anyhow!("cannot stat '{}': {error}", path.display()))?;
            if target.is_file() {
                files.push(digest_file(&path, child_relative, &target)?);
            }
            continue;
        }

        if metadata.is_dir() {
            collect_files(&path, &child_relative, files)?;
            continue;
        }

        if metadata.is_file() {
            files.push(digest_file(&path, child_relative, &metadata)?);
        }
    }

    Ok(())
}

fn digest_file(
    path: &Path,
    relative: PathBuf,
    metadata: &std::fs::Metadata,
) -> Result<DigestFile> {
    let modified = metadata
        .modified()
        .map_err(|error| anyhow!("cannot read mtime of '{}': {error}", path.display()))?;
    let since_epoch = modified.duration_since(UNIX_EPOCH).map_err(|error| {
        anyhow!(
            "modification time of '{}' is before the Unix epoch: {error}",
            path.display()
        )
    })?;

    Ok(DigestFile {
        relative,
        mtime_secs: since_epoch.as_secs(),
        mtime_nanos: since_epoch.subsec_nanos(),
        size: metadata.len(),
    })
}
