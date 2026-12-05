//! Order and failure modes of the `init.lua` search.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::resolve_config;

/// Creates `<base>/<name>/init.lua` and returns the directory holding it.
fn config_dir(base: &Path, name: &str) -> PathBuf {
    let dir = base.join(name);
    fs::create_dir_all(&dir).expect("create config dir");
    fs::write(dir.join("init.lua"), "").expect("write init.lua");
    dir
}

/// The `--config` directory wins over the environment variable and the home
/// config, so a one-off run never silently loads a different config.
#[test]
fn the_flag_wins_over_env_and_home() {
    let tmp = TempDir::new().expect("temp dir");
    let flag = config_dir(tmp.path(), "flag");
    let env = config_dir(tmp.path(), "env");
    let home = config_dir(tmp.path(), "home");

    let found = resolve_config(Some(&flag), Some(&env), Some(&home)).expect("resolution");

    assert_eq!(found, flag.join("init.lua"));
}

/// `DATAMILE_CONFIG_PATH` wins over the home config.
#[test]
fn the_env_var_wins_over_home() {
    let tmp = TempDir::new().expect("temp dir");
    let env = config_dir(tmp.path(), "env");
    let home = config_dir(tmp.path(), "home");

    let found = resolve_config(None, Some(&env), Some(&home)).expect("resolution");

    assert_eq!(found, env.join("init.lua"));
}

/// The home config is the last accepted source.
#[test]
fn home_resolves_when_nothing_else_is_given() {
    let tmp = TempDir::new().expect("temp dir");
    let home = config_dir(tmp.path(), "home");

    let found = resolve_config(None, None, Some(&home)).expect("resolution");

    assert_eq!(found, home.join("init.lua"));
}

/// A file passed as the config directory is refused, so a typo cannot turn
/// into a silent fallback.
#[test]
fn a_config_file_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = config_dir(tmp.path(), "cfg");

    let err = resolve_config(Some(&dir.join("init.lua")), None, None)
        .expect_err("a file is not a config directory");

    assert!(
        err.to_string().contains("got a file"),
        "unexpected error: {err}"
    );
}

/// A missing config directory is refused.
#[test]
fn a_missing_directory_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");

    let err = resolve_config(Some(&tmp.path().join("gone")), None, None)
        .expect_err("a missing directory cannot be the config root");

    assert!(
        err.to_string().contains("does not exist"),
        "unexpected error: {err}"
    );
}

/// A directory without `init.lua` is refused.
#[test]
fn a_directory_without_init_lua_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).expect("create empty dir");

    let err = resolve_config(Some(&empty), None, None)
        .expect_err("a directory without init.lua is unusable");

    assert!(
        err.to_string().contains("no init.lua"),
        "unexpected error: {err}"
    );
}

/// Nothing configured is an error, not a search of the working directory.
#[test]
fn nothing_configured_is_an_error() {
    let err = resolve_config(None, None, None).expect_err("nothing to resolve");

    assert!(
        err.to_string().contains("pass --config"),
        "unexpected error: {err}"
    );
}

/// An `init.lua` in the working directory is never consulted, so running a
/// command inside a project tree cannot pick up its config.
///
/// The old search looked for `init.lua` and `config/init.lua` in the working
/// directory and every parent, so both must sit there for this test to prove
/// anything.
#[test]
fn a_working_directory_init_lua_is_ignored() {
    let tmp = TempDir::new().expect("temp dir");
    fs::write(tmp.path().join("init.lua"), "").expect("write cwd init.lua");
    config_dir(tmp.path(), "config");

    let previous = std::env::current_dir().expect("read cwd");
    std::env::set_current_dir(tmp.path()).expect("set cwd");
    let result = resolve_config(None, None, None);
    std::env::set_current_dir(&previous).expect("restore cwd");

    let err = result.expect_err("a cwd init.lua must not be used");
    assert!(
        err.to_string().contains("pass --config"),
        "unexpected error: {err}"
    );
}
