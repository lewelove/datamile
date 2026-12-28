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

/// A new VM uses the host process working directory, a host can set a new
/// directory, and the host can restore the saved one.
///
/// This catches a working directory seam that starts empty, leaks between
/// VMs, or cannot return to the previous scope.
#[test]
fn working_dir_defaults_to_the_process_dir_and_restores_previous() {
    let lua = Lua::new();
    let process_dir = std::env::current_dir().expect("read the process dir");

    assert_eq!(
        crate::working_dir(&lua).expect("default working dir"),
        process_dir
    );

    let other = Lua::new();
    let dir = tempfile::tempdir().expect("temp dir");
    let canonical = dir.path().canonicalize().expect("canonical temp dir");
    crate::set_working_dir(&lua, &canonical).expect("set working dir");

    assert_eq!(
        crate::working_dir(&lua).expect("set working dir"),
        canonical
    );
    assert_eq!(
        crate::working_dir(&other).expect("other VM working dir"),
        process_dir
    );

    crate::set_working_dir(&lua, &process_dir).expect("restore working dir");
    assert_eq!(
        crate::working_dir(&lua).expect("restored working dir"),
        process_dir
    );
}

/// A relative working directory is refused at the host boundary.
///
/// This catches a setter that stores a relative base and lets a later path
/// guess the process directory.
#[test]
fn set_working_dir_rejects_a_relative_path() {
    let lua = Lua::new();

    let error = crate::set_working_dir(&lua, std::path::Path::new("relative/dir"))
        .expect_err("a relative working directory must fail");

    assert!(
        format!("{error}").contains("absolute"),
        "unexpected: {error}"
    );
}

/// A non-canonical working directory is refused at the host boundary.
///
/// This catches a setter that stores a symlink path, so the base read from the
/// VM differs from the canonical paths its readers produce.
#[test]
fn set_working_dir_rejects_a_non_canonical_path() {
    let dir = tempfile::tempdir().expect("temp dir");
    let real = dir.path().join("real");
    std::fs::create_dir(&real).expect("create real dir");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("create symlink");

    let lua = Lua::new();
    let error = crate::set_working_dir(&lua, &link)
        .expect_err("a symlink working directory must fail");
    assert!(
        format!("{error}").contains("canonical"),
        "unexpected: {error}"
    );

    let canonical = real.canonicalize().expect("canonical real dir");
    crate::set_working_dir(&lua, &canonical).expect("a canonical dir is accepted");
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
