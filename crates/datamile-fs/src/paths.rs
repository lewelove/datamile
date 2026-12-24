use std::path::{Path, PathBuf};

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
