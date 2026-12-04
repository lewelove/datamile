//! Locates the `init.lua` a run should use.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

#[cfg(test)]
mod tests;

/// Checks that `dir` holds an `init.lua` and returns it.
fn init_lua_in(dir: &Path) -> Result<PathBuf> {
    if !dir.exists() {
        anyhow::bail!("config directory does not exist: {}", dir.display());
    }

    if !dir.is_dir() {
        anyhow::bail!(
            "config path must be a directory containing init.lua, got a file: {}",
            dir.display()
        );
    }

    let init = dir.join("init.lua");
    if !init.is_file() {
        anyhow::bail!("no init.lua in config directory: {}", dir.display());
    }

    Ok(init)
}

/// Explicit override, then `DATAMILE_CONFIG_PATH`, then `~/.config/datamile`,
/// then the nearest `config/init.lua` or `init.lua` above the working directory.
///
/// An explicit override that does not resolve is an error, never a silent
/// fallback: running against a different config than the one asked for is worse
/// than not running at all.
pub(crate) fn resolve_config(
    flag_dir: Option<&Path>,
    env_dir: Option<&Path>,
    home_init: Option<&Path>,
    cwd: &Path,
) -> Result<Option<PathBuf>> {
    if let Some(dir) = flag_dir {
        return init_lua_in(dir).map(Some);
    }

    if let Some(dir) = env_dir {
        return init_lua_in(dir).map(Some);
    }

    if home_init.is_some_and(Path::is_file) {
        return Ok(home_init.map(Path::to_path_buf));
    }

    let mut curr = cwd;
    loop {
        let local_nested = curr.join("config/init.lua");
        if local_nested.is_file() {
            return Ok(Some(local_nested));
        }

        let local_root = curr.join("init.lua");
        if local_root.is_file() {
            return Ok(Some(local_root));
        }

        let Some(parent) = curr.parent() else {
            return Ok(None);
        };
        curr = parent;
    }
}

/// Finds the `init.lua` to run from the command line and the environment.
///
/// `flag_dir` is the `--config` directory from the command line, if any. The
/// caller resolves the path once and passes it down as a value, so no global
/// static holds it.
pub fn resolve_config_path(flag_dir: Option<&Path>) -> Result<PathBuf> {
    let env_dir = std::env::var_os("DATAMILE_CONFIG_PATH").map(PathBuf::from);
    let home_init = dirs::home_dir().map(|home| home.join(".config/datamile/init.lua"));

    // The search below walks up from the working directory. A failure here is
    // fatal: guessing `.` would silently search a different tree.
    let cwd = std::env::current_dir().context("Failed to read the working directory")?;

    resolve_config(flag_dir, env_dir.as_deref(), home_init.as_deref(), &cwd)?
        .ok_or_else(|| anyhow::anyhow!("Could not locate init.lua"))
}
