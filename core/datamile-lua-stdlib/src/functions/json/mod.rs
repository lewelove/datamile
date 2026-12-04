#[cfg(test)]
mod tests;

use mlua::{Lua, Table};

use crate::serde_lua;

pub(crate) fn register(
    lua: &Lua,
    datamile: &Table,
    empty_dict_mt: &Table,
) -> mlua::Result<()> {
    let json = lua.create_table()?;

    json.set(
        "decode",
        serde_lua::decoder(lua, empty_dict_mt, serde_lua::from_json)?,
    )?;
    json.set("encode", serde_lua::encoder(lua, serde_lua::to_json)?)?;

    datamile.set("json", json)
}
