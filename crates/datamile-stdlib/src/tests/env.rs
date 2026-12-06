//! The isolated script environment.

use std::fs;
use std::path::{Path, PathBuf};

use mlua::{Lua, Table};

use crate::{
    EnvHooks, exec_in_env, install, install_isolated_env, promote_env_baseline,
    reset_env_overlay,
};

/// Every path the environment loaded, in load order.
struct Loaded(Vec<PathBuf>);

fn record_load(lua: &Lua, path: &Path) -> mlua::Result<()> {
    let Some(mut loaded) = lua.app_data_mut::<Loaded>() else {
        return Err(mlua::Error::RuntimeError(String::from(
            "the test must install a Loaded recorder",
        )));
    };

    loaded.0.push(path.to_path_buf());

    Ok(())
}

/// Evaluates `code` in the isolated environment.
///
/// This reaches into the crate on purpose: a unit test may drive internal
/// plumbing, and the public API only ever executes chunks for their effects.
fn eval_in_env(lua: &Lua, code: &str) -> Option<String> {
    let env: Table = crate::env_control(lua)
        .expect("the environment must be installed")
        .get("env")
        .expect("the control table holds the environment");

    lua.load(code)
        .set_environment(env)
        .eval()
        .expect("evaluate in the isolated environment")
}

fn isolated_lua() -> Lua {
    let lua = Lua::new();

    lua.set_app_data(Loaded(Vec::new()));
    install(&lua).expect("install the d table");
    install_isolated_env(
        &lua,
        EnvHooks {
            on_load: Some(record_load),
        },
    )
    .expect("install the isolated environment");

    lua
}

/// A chunk reads the config baseline, and its own writes vanish on reset.
#[test]
fn overlay_globals_do_not_escape_an_entity() {
    let lua = isolated_lua();

    exec_in_env(&lua, "BASE = 'config'", "init.lua").expect("run init.lua");
    promote_env_baseline(&lua).expect("promote the baseline");

    exec_in_env(&lua, "HOOK = 'entity one'", "hook.lua").expect("run the hook");

    assert_eq!(eval_in_env(&lua, "return BASE").as_deref(), Some("config"));
    assert_eq!(
        eval_in_env(&lua, "return HOOK").as_deref(),
        Some("entity one")
    );

    reset_env_overlay(&lua).expect("reset the overlay");

    assert_eq!(
        eval_in_env(&lua, "return BASE").as_deref(),
        Some("config"),
        "the baseline survives a reset"
    );
    assert_eq!(
        eval_in_env(&lua, "return HOOK"),
        None,
        "an entity global is gone after the reset"
    );
}

/// A chunk that sets a global to `nil` hides the config value for that entity
/// only, and the config value returns after a reset.
#[test]
fn a_deleted_global_does_not_reveal_the_baseline() {
    let lua = isolated_lua();

    exec_in_env(&lua, "BASE = 'config'", "init.lua").expect("run init.lua");
    promote_env_baseline(&lua).expect("promote the baseline");

    exec_in_env(&lua, "BASE = nil", "hook.lua").expect("delete the global");
    assert_eq!(eval_in_env(&lua, "return BASE"), None);

    reset_env_overlay(&lua).expect("reset the overlay");
    assert_eq!(eval_in_env(&lua, "return BASE").as_deref(), Some("config"));
}

/// Nothing a chunk writes reaches the real `_G`, and `_G` cannot be replaced.
#[test]
fn chunks_cannot_leak_into_the_real_globals() {
    let lua = isolated_lua();

    exec_in_env(&lua, "LEAK = 1", "hook.lua").expect("write a global");

    let leaked: Option<i64> = lua.globals().get("LEAK").expect("read the real global");
    assert!(leaked.is_none(), "a chunk must not write the real _G");

    exec_in_env(&lua, "_G = nil", "hook.lua").expect("replace _G");
    assert_eq!(
        eval_in_env(&lua, "return type(_G)").as_deref(),
        Some("table"),
        "_G must keep naming the environment"
    );
}

/// `require`, `dofile` and `loadfile` run their chunks in the environment and
/// report the canonical path of every script they load.
#[test]
fn require_dofile_and_loadfile_load_into_the_environment() {
    let dir = tempfile::tempdir().expect("temp dir");

    let module = dir.path().join("probe_module.lua");
    fs::write(&module, "MODULE_VALUE = 'from require'").expect("write the module");

    let script = dir.path().join("probe_script.lua");
    fs::write(&script, "SCRIPT_VALUE = 'from dofile'").expect("write the script");

    let lua = isolated_lua();

    let search_path = dir.path().join("?.lua");
    lua.load(format!("package.path = '{}'", search_path.display()))
        .exec()
        .expect("point package.path at the temp dir");

    exec_in_env(&lua, "require('probe_module')", "hook.lua").expect("require the module");
    assert_eq!(
        eval_in_env(&lua, "return MODULE_VALUE").as_deref(),
        Some("from require")
    );

    let dofile_code = format!("dofile('{}')", script.display());
    exec_in_env(&lua, &dofile_code, "hook.lua").expect("run dofile");
    assert_eq!(
        eval_in_env(&lua, "return SCRIPT_VALUE").as_deref(),
        Some("from dofile")
    );

    let loadfile_code = format!("loadfile('{}')()", script.display());
    exec_in_env(&lua, &loadfile_code, "hook.lua").expect("run loadfile");

    let loaded = lua.app_data_ref::<Loaded>().expect("load hooks ran");
    let module_path = module.canonicalize().expect("canonical module path");
    let script_path = script.canonicalize().expect("canonical script path");

    assert!(
        loaded.0.contains(&module_path),
        "require must report {}: {:?}",
        module_path.display(),
        loaded.0
    );
    assert!(
        loaded.0.contains(&script_path),
        "dofile and loadfile must report {}: {:?}",
        script_path.display(),
        loaded.0
    );
}

/// A module a hook loaded is required again after a reset. `require` caches it
/// in `package.loaded`, but its globals lived in the overlay that the reset
/// drops, so a cache hit would hand the next entity a module with no globals.
#[test]
fn a_module_loaded_by_a_hook_is_required_again_after_a_reset() {
    let dir = tempfile::tempdir().expect("temp dir");
    let module = dir.path().join("reset_probe.lua");
    fs::write(&module, "RESET_PROBE = 'loaded'").expect("write the module");

    let lua = isolated_lua();
    let search_path = dir.path().join("?.lua");
    lua.load(format!("package.path = '{}'", search_path.display()))
        .exec()
        .expect("point package.path at the temp dir");

    exec_in_env(&lua, "require('reset_probe')", "hook.lua")
        .expect("require in entity one");
    assert_eq!(
        eval_in_env(&lua, "return RESET_PROBE").as_deref(),
        Some("loaded")
    );

    reset_env_overlay(&lua).expect("reset the overlay");
    assert_eq!(eval_in_env(&lua, "return RESET_PROBE"), None);

    exec_in_env(&lua, "require('reset_probe')", "hook.lua")
        .expect("require in entity two");
    assert_eq!(
        eval_in_env(&lua, "return RESET_PROBE").as_deref(),
        Some("loaded"),
        "the module must run again for the new entity"
    );
}

/// A module `init.lua` loaded keeps its `package.loaded` entry after a reset,
/// because its globals are part of the config baseline.
#[test]
fn a_module_loaded_by_the_config_stays_a_baseline() {
    let dir = tempfile::tempdir().expect("temp dir");
    let module = dir.path().join("baseline_probe.lua");
    fs::write(&module, "BASELINE_PROBE = 'loaded'").expect("write the module");

    let lua = isolated_lua();
    let search_path = dir.path().join("?.lua");
    lua.load(format!("package.path = '{}'", search_path.display()))
        .exec()
        .expect("point package.path at the temp dir");

    exec_in_env(&lua, "require('baseline_probe')", "init.lua")
        .expect("require in init.lua");
    promote_env_baseline(&lua).expect("promote the baseline");

    reset_env_overlay(&lua).expect("reset the overlay");

    assert_eq!(
        eval_in_env(&lua, "return BASELINE_PROBE").as_deref(),
        Some("loaded"),
        "a config module stays readable after a reset"
    );
}

/// Executing in the environment before it exists fails loudly instead of
/// silently running in the real globals.
#[test]
fn exec_in_env_without_install_fails_loudly() {
    let lua = Lua::new();

    let err =
        exec_in_env(&lua, "return 1", "hook.lua").expect_err("no environment installed");

    assert!(
        format!("{err}").contains("install_isolated_env"),
        "unexpected error: {err}"
    );
}
