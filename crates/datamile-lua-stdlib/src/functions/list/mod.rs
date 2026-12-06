#[cfg(test)]
mod tests;

use mlua::{Lua, Table};

const LUA_LIST: &str = include_str!("mod.lua");

pub(crate) fn register(lua: &Lua, datamile: &Table, helpers: &Table) -> mlua::Result<()> {
    datamile.set("list", super::load::<Table>(lua, LUA_LIST, helpers)?)
}
