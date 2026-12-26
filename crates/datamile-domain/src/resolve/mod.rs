//! Locates the `init.lua` a run should use.
//!
//! Only two sources are accepted: the `--config` directory and
//! `~/.config/datamile`. There is no working-directory search, so running a
//! command inside an unrelated tree never picks up an unintended `init.lua`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

#[cfg(test)]
mod tests;

const DEFAULT_HINT: &str =
    "could not locate init.lua: pass --config or create ~/.config/datamile/init.lua";

/// Finds the `init.lua` to run from the command line or the home default.
///
/// `flag_dir` is the `--config` directory from the command line, if any. The
/// caller resolves the path once and passes it down as a value, so no global
/// static holds it.
pub fn resolve_config_path(flag_dir: Option<&Path>) -> Result<PathBuf> {
    let home_dir = dirs::home_dir().map(|home| home.join(".config/datamile"));

    resolve_config(flag_dir, home_dir.as_deref())
}

/// Where the configuration path came from.
#[derive(Clone, Copy)]
enum ConfigSource {
    Explicit,
    Default,
}

/// Resolves the configuration path for one source.
///
/// The selected directory is canonicalized. The final `init.lua` symlink is
/// not resolved, so the configuration path always ends in `init.lua`.
pub(crate) fn resolve_config(
    flag_dir: Option<&Path>,
    home_dir: Option<&Path>,
) -> Result<PathBuf> {
    let (dir, source) = match flag_dir {
        Some(dir) => (dir, ConfigSource::Explicit),
        None => (
            home_dir.ok_or_else(|| anyhow::anyhow!(DEFAULT_HINT))?,
            ConfigSource::Default,
        ),
    };

    let metadata = match std::fs::metadata(dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(missing_directory_error(dir, source));
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!("cannot read config directory '{}'", dir.display())
            });
        }
    };

    if !metadata.is_dir() {
        anyhow::bail!(
            "config path must be a directory containing init.lua, got a file: {}",
            dir.display()
        );
    }

    let canonical = dir.canonicalize().with_context(|| {
        format!("cannot resolve config directory '{}'", dir.display())
    })?;
    ensure_utf8(&canonical, "config directory")?;

    let init = canonical.join("init.lua");
    ensure_utf8(&init, "config path")?;

    let init_metadata = match std::fs::metadata(&init) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(missing_init_error(dir, source));
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!("cannot read config path '{}'", init.display())
            });
        }
    };

    if !init_metadata.is_file() {
        return Err(missing_init_error(dir, source));
    }

    Ok(init)
}

fn missing_directory_error(dir: &Path, source: ConfigSource) -> anyhow::Error {
    missing_config_error(dir, source, "config directory does not exist")
}

fn missing_init_error(dir: &Path, source: ConfigSource) -> anyhow::Error {
    missing_config_error(dir, source, "no init.lua in config directory")
}

fn missing_config_error(
    dir: &Path,
    source: ConfigSource,
    message: &str,
) -> anyhow::Error {
    match source {
        ConfigSource::Explicit => anyhow::anyhow!("{message}: {}", dir.display()),
        ConfigSource::Default => anyhow::anyhow!(DEFAULT_HINT),
    }
}

fn ensure_utf8(path: &Path, label: &str) -> Result<()> {
    if path.to_str().is_none() {
        anyhow::bail!("{label} is not valid UTF-8: {}", path.display());
    }

    Ok(())
}

/// Canonicalizes the parent of `path` while keeping the final file name.
pub(crate) fn canonical_config_path(path: &Path) -> Result<PathBuf> {
    ensure_utf8(path, "config path")?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().ok_or_else(|| {
        anyhow::anyhow!("config path has no file name: {}", path.display())
    })?;
    let canonical_parent = parent.canonicalize().with_context(|| {
        format!("cannot resolve config directory '{}'", parent.display())
    })?;
    ensure_utf8(&canonical_parent, "config directory")?;
    let config_path = canonical_parent.join(name);
    ensure_utf8(&config_path, "config path")?;

    Ok(config_path)
}
