//! Locates the `init.lua` a run should use.
//!
//! Only three sources are accepted: the `--config` directory, the
//! `DATAMILE_CONFIG_PATH` directory, and `~/.config/datamile`. There is no
//! working-directory search, so running a command inside an unrelated tree
//! never picks up an unintended `init.lua`.

use std::path::{Path, PathBuf};

use anyhow::Result;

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

/// Explicit override, then `DATAMILE_CONFIG_PATH`, then `~/.config/datamile`.
///
/// An explicit override that does not resolve is an error, never a silent
/// fallback: running against a different config than the one asked for is worse
/// than not running at all.
pub(crate) fn resolve_config(
    flag_dir: Option<&Path>,
    env_dir: Option<&Path>,
    home_dir: Option<&Path>,
) -> Result<PathBuf> {
    let dir = [flag_dir, env_dir, home_dir]
        .into_iter()
        .flatten()
        .next()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "could not locate init.lua: pass --config, set DATAMILE_CONFIG_PATH, or create ~/.config/datamile/init.lua"
            )
        })?;

    init_lua_in(dir)
}

/// Finds the `init.lua` to run from the command line and the environment.
///
/// `flag_dir` is the `--config` directory from the command line, if any. The
/// caller resolves the path once and passes it down as a value, so no global
/// static holds it.
pub fn resolve_config_path(flag_dir: Option<&Path>) -> Result<PathBuf> {
    let env_dir = std::env::var_os("DATAMILE_CONFIG_PATH").map(PathBuf::from);
    let home_dir = dirs::home_dir().map(|home| home.join(".config/datamile"));

    resolve_config(flag_dir, env_dir.as_deref(), home_dir.as_deref())
}
