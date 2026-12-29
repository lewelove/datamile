use std::io::{ErrorKind, Result as IoResult};
use std::path::{Component, Path, PathBuf};

use alphanumeric_sort::compare_path;

#[must_use]
pub fn expand_path(path_str: &str) -> PathBuf {
    if path_str.starts_with('~')
        && let Some(home) = dirs::home_dir()
    {
        if path_str == "~" {
            return home;
        }
        if let Some(stripped) = path_str.strip_prefix("~/") {
            return home.join(stripped);
        }
    }
    PathBuf::from(path_str)
}

/// Canonicalizes `path`, keeping a missing path a `NotFound` error.
///
/// A path that exists but cannot be resolved, such as a dangling symlink,
/// returns an error whose kind is not `NotFound`. The message names `path`
/// and the OS error, so a caller that maps `NotFound` to a missing file still
/// reports the broken link.
pub fn canonical_existing(path: &Path) -> IoResult<PathBuf> {
    match path.canonicalize() {
        Ok(canonical) => Ok(canonical),
        Err(error) => Err(canonical_error(path, &error)),
    }
}

fn canonical_error(path: &Path, error: &std::io::Error) -> std::io::Error {
    let kind = if error.kind() == ErrorKind::NotFound {
        match path.symlink_metadata() {
            Ok(_) => ErrorKind::Other,
            Err(meta_error) => meta_error.kind(),
        }
    } else {
        error.kind()
    };
    let message = format!("{}: {error}", path.display());

    std::io::Error::new(kind, message)
}

/// Collapses `.` and `..` segments without consulting the filesystem.
#[must_use]
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }

    normalized
}

#[must_use]
pub fn resolve_path(path_str: &str, config_dir: &Path) -> PathBuf {
    let expanded = expand_path(path_str);
    if expanded.is_absolute() {
        return expanded;
    }

    let direct = config_dir.join(&expanded);
    if direct.exists() {
        return direct;
    }

    let Ok(entries) = std::fs::read_dir(config_dir) else {
        return direct;
    };

    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            subdirs.push(entry.path());
        }
    }

    subdirs.sort_by(|left, right| compare_path(left, right));
    for subdir in subdirs {
        let candidate = subdir.join(&expanded);
        if candidate.exists() {
            return candidate;
        }
    }

    direct
}
