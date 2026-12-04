#[cfg(test)]
mod tests;

use mlua::{Lua, Table};

const LUA_FMT: &str = include_str!("mod.lua");

pub(crate) fn register(lua: &Lua, datamile: &Table, helpers: &Table) -> mlua::Result<()> {
    datamile.set("fmt", super::load::<Table>(lua, LUA_FMT, helpers)?)
}
