//! Shared Lua helpers every `d.*` module reads.
//!
//! The chunk builds one table of checks and the `empty_dict` marker, so
//! `d.fn`, `d.list`, `d.tbl` and the serializers agree on what a list and an
//! empty map are.

use mlua::{Lua, Table};

const HELPERS_LUA: &str = include_str!("helpers.lua");

/// The helper field holding the metatable that marks an empty map.
pub(crate) const EMPTY_DICT_MT_KEY: &str = "empty_dict_mt";

/// Evaluates the helper chunk into one table.
pub(crate) fn load(lua: &Lua) -> mlua::Result<Table> {
    lua.load(HELPERS_LUA).eval()
}
