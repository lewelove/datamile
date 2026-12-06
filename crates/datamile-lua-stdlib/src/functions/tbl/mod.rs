#[cfg(test)]
mod tests;

use mlua::{Lua, Table};

const LUA_TBL: &str = include_str!("mod.lua");

pub(crate) fn register(lua: &Lua, datamile: &Table, helpers: &Table) -> mlua::Result<()> {
    datamile.set("tbl", super::load::<Table>(lua, LUA_TBL, helpers)?)
}
