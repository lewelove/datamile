#[cfg(test)]
mod tests;

use mlua::{Function, Lua, Table};

const LUA_GET: &str = include_str!("mod.lua");

pub(crate) fn register(lua: &Lua, datamile: &Table, helpers: &Table) -> mlua::Result<()> {
    datamile.set("get", super::load::<Function>(lua, LUA_GET, helpers)?)
}
