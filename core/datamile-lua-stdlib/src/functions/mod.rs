mod fmt;
mod r#fn;
mod fs;
mod get;
mod json;
mod list;
mod str;
mod system;
mod tbl;
mod toml;

use mlua::{FromLuaMulti, Lua, Table};

/// Loads a module chunk and hands it the shared helpers.
///
/// The chunk returns the module table, or one function when the module is a
/// single helper such as `d.get`. The helpers arrive as the chunk's only
/// argument, so a module never reaches into a global to find them.
pub(crate) fn load<R>(lua: &Lua, source: &str, helpers: &Table) -> mlua::Result<R>
where
    R: FromLuaMulti,
{
    lua.load(source).call(helpers.clone())
}

/// Adds every module of the `d` table to `datamile`.
///
/// The shared helpers are evaluated once and handed to every module, so `d.fn`,
/// `d.list` and `d.tbl` agree on what a list and an empty map are.
pub(crate) fn register_all(lua: &Lua, datamile: &Table) -> mlua::Result<()> {
    let helpers = crate::helpers::load(lua)?;
    let empty_dict_mt: Table = helpers.get(crate::helpers::EMPTY_DICT_MT_KEY)?;

    r#fn::register(lua, datamile, &helpers)?;
    fmt::register(lua, datamile, &helpers)?;
    get::register(lua, datamile, &helpers)?;
    str::register(lua, datamile, &helpers)?;
    tbl::register(lua, datamile, &helpers)?;
    list::register(lua, datamile, &helpers)?;
    json::register(lua, datamile, &empty_dict_mt)?;
    toml::register(lua, datamile, &empty_dict_mt)?;
    fs::register(lua, datamile, &helpers, &empty_dict_mt)?;
    system::register(lua, datamile)?;

    Ok(())
}
