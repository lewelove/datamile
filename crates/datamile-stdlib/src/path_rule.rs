//! The path rule shared by `d.fs`, `d.system`, and the memoized readers:
//! tilde expansion, lexical normalization, and longest-existing-prefix
//! canonicalization.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// Expands a leading `~` or `~/...` to the home directory.
///
/// `~user` and every other input stay unchanged. A missing home directory
/// leaves the input unchanged.
#[must_use]
pub(crate) fn expand_tilde(path: &Path) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path.to_path_buf();
    };

    if raw == "~" {
        return dirs::home_dir().unwrap_or_else(|| path.to_path_buf());
    }

    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = dirs::home_dir()
    {
        return home.join(rest);
    }

    path.to_path_buf()
}

/// Whether a path argument is `nil`-like, empty, or whitespace only.
#[must_use]
pub(crate) fn is_blank(raw: &str) -> bool {
    raw.trim().is_empty()
}

/// Whether a typed path argument is empty or whitespace only.
#[must_use]
pub(crate) fn path_is_blank(raw: &Path) -> bool {
    raw.to_str().is_some_and(is_blank)
}

/// Resolves one path argument against `base`.
///
/// The steps are: expand a leading tilde, join a relative path to `base`,
/// normalize `.` and `..` lexically, and canonicalize the longest existing
/// prefix. An existing path resolves its symlinks. A missing path keeps its
/// canonical existing prefix plus the missing suffix.
#[must_use]
pub(crate) fn resolve_with_base(raw: &Path, base: &Path) -> PathBuf {
    let expanded = expand_tilde(raw);
    let joined = if expanded.is_absolute() {
        expanded
    } else {
        base.join(expanded)
    };
    let normalized = normalize_lexically(&joined);

    canonicalize_existing_prefix(&normalized)
}

/// Resolves one path argument against `base`, or returns `base` for a blank
/// path without touching the filesystem.
#[must_use]
pub(crate) fn resolve_or_base(raw: &Path, base: &Path) -> PathBuf {
    if path_is_blank(raw) {
        return base.to_path_buf();
    }

    resolve_with_base(raw, base)
}

/// Collapses `.` and `..` without touching the filesystem.
fn normalize_lexically(path: &Path) -> PathBuf {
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

/// Canonicalizes the longest existing prefix and appends the missing suffix.
fn canonicalize_existing_prefix(path: &Path) -> PathBuf {
    let mut missing: Vec<OsString> = Vec::new();
    let mut current = path;

    loop {
        if let Ok(canonical) = current.canonicalize() {
            let mut resolved = canonical;
            for part in missing.iter().rev() {
                resolved.push(part);
            }

            return resolved;
        }

        let (Some(parent), Some(name)) = (current.parent(), current.file_name()) else {
            return path.to_path_buf();
        };

        missing.push(name.to_os_string());
        current = parent;
    }
}
