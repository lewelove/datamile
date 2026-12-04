//! `build_table` and `install` against a bare VM.

use mlua::{Lua, Table};

/// `build_table` returns a usable `d` table and leaves `_G` untouched, so a
/// host can mount the library in its own namespace.
#[test]
fn build_table_leaves_globals_alone() {
    let lua = Lua::new();

    let datamile: Table = crate::build_table(&lua).expect("build the d table");

    let global_d: Option<Table> = lua.globals().get("d").expect("read _G.d");
    assert!(global_d.is_none(), "build_table must not bind _G.d");
    assert!(datamile.get::<Table>("fn").is_ok(), "d.fn must exist");
}

/// `install` binds `_G.d` and `_G.datamile` to the same table, so both aliases
/// resolve to one library.
#[test]
fn install_binds_both_aliases_to_one_table() {
    let lua = Lua::new();

    crate::install(&lua).expect("install the d table");

    let same: bool = lua
        .load("return d == datamile and d.fn == datamile.fn")
        .eval()
        .expect("compare the aliases");

    assert!(same);
}

/// Every module the crate ships is reachable through the installed table.
#[test]
fn install_exposes_every_module() {
    let lua = Lua::new();

    crate::install(&lua).expect("install the d table");

    let missing: Table = lua
        .load(
            r"
            local wanted = { 'fn', 'fmt', 'fs', 'get', 'json', 'str', 'system', 'tbl', 'list', 'toml' }
            local missing = {}
            for _, name in ipairs(wanted) do
                if d[name] == nil then
                    missing[#missing + 1] = name
                end
            end
            return missing
            ",
        )
        .eval()
        .expect("scan the modules");

    assert_eq!(missing.raw_len(), 0, "every module must be present");
}
