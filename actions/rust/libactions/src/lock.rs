use std::path::{Path, PathBuf};

use datamile_lock::LockFile;

/// Probe order used when the lock carries no image: the names the compiler
/// probes, then the legacy front-cover names.
const COVER_CANDIDATES: &[&str] = &[
    "cover.png",
    "cover.jpg",
    "cover.jpeg",
    "folder.png",
    "folder.jpg",
    "folder.jpeg",
    "front.jpg",
    "front.png",
];

/// Best-effort album artwork: the compiled lock first, filenames second.
#[must_use]
pub fn resolve_album_image(album_dir: &Path) -> Option<PathBuf> {
    resolve_image(album_dir, "album").or_else(|| resolve_cover_candidate(album_dir))
}

/// Resolves `<media_type>.images.main[0].source.file.path` from the lock.
///
/// This is the single place that knows where a lock keeps artwork, so a lock
/// schema change only has to touch this function.
#[must_use]
pub fn resolve_image(dir: &Path, media_type: &str) -> Option<PathBuf> {
    let lock = LockFile::read(dir, media_type).ok()?;
    let path_str = &lock.entity.images.get("main")?.first()?.source.file.path;

    let target = if Path::new(path_str).is_absolute() {
        PathBuf::from(path_str)
    } else {
        dir.join(path_str)
    };

    target.is_file().then_some(target)
}

fn resolve_cover_candidate(album_dir: &Path) -> Option<PathBuf> {
    COVER_CANDIDATES
        .iter()
        .map(|name| album_dir.join(name))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests;
