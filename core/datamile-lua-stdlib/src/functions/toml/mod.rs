#[cfg(test)]
mod tests;

use mlua::{Lua, Table};

use crate::serde_lua;

pub(crate) fn register(
    lua: &Lua,
    datamile: &Table,
    empty_dict_mt: &Table,
) -> mlua::Result<()> {
    let toml = lua.create_table()?;

    toml.set(
        "decode",
        serde_lua::decoder(lua, empty_dict_mt, serde_lua::from_toml)?,
    )?;
    toml.set("encode", serde_lua::encoder(lua, serde_lua::to_toml)?)?;

    datamile.set("toml", toml)
}
