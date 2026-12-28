//! Contract of the host seams: installation, filesystem hooks plus the memo,
//! the isolated environment, and the execution working directory.

mod env;
mod hooks;
mod install;
mod memo;
mod paths;

use std::fs;
use std::path::Path;

use mlua::{Lua, LuaSerdeExt, Table};

/// A VM with the `d` table installed.
pub(crate) fn lua() -> Lua {
    let lua = Lua::new();
    crate::install(&lua).expect("install the d table");

    lua
}

/// Reads `path` through [`crate::read_memoized`] as text.
pub(crate) fn read_text(lua: &Lua, path: &Path) -> mlua::Result<String> {
    let value = crate::read_memoized(lua, "text", path, |probe| {
        Ok::<String, anyhow::Error>(fs::read_to_string(probe)?)
    })?;

    lua.from_value(value)
}

/// Renders a path as one Lua string.
pub(crate) fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Returns the names from `names` that `d.<module>` still exposes.
pub(crate) fn removed_names(lua: &Lua, module: &str, names: &[&str]) -> Vec<String> {
    let datamile: Table = lua.globals().get("d").expect("the d table");
    let table: Table = datamile.get(module).expect("the module table");

    names
        .iter()
        .filter(|name| matches!(table.contains_key(**name), Ok(true)))
        .map(|name| (*name).to_string())
        .collect()
}
