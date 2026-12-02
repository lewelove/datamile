use std::path::{Path, PathBuf};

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

    if let Ok(entries) = std::fs::read_dir(config_dir) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type()
                && file_type.is_dir()
            {
                let sub_candidate = entry.path().join(&expanded);
                if sub_candidate.exists() {
                    return sub_candidate;
                }
            }
        }
    }

    direct
}
