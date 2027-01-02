//! Resolution of the configuration directory and `init.lua`.
//!
//! These tests cover the two configuration sources, path canonicalization,
//! the final `init.lua` symlink rule, and every source-specific error.

use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::symlink;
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

/// The `--config` directory wins when the home config also exists, and the
/// returned directory is canonical.
///
/// This catches a resolver that falls back to home or returns a `..` path.
#[test]
fn the_flag_wins_over_home_and_is_canonical() {
    let tmp = TempDir::new().expect("temp dir");
    let flag = config_dir(tmp.path(), "flag");
    let home = config_dir(tmp.path(), "home");

    let found = resolve_config(Some(&flag), Some(&home)).expect("resolution");

    assert_eq!(
        found,
        flag.canonicalize()
            .expect("canonical flag")
            .join("init.lua")
    );
}

/// A symlinked configuration directory is canonicalized, while a final
/// `init.lua` symlink keeps the name `init.lua`.
///
/// This catches a resolver that resolves the final link and reports another
/// path as the configuration path.
#[test]
fn config_dir_is_canonical_and_the_init_symlink_keeps_its_name() {
    let tmp = TempDir::new().expect("temp dir");
    let real = tmp.path().join("real");
    fs::create_dir_all(&real).expect("real config dir");
    let target = tmp.path().join("outside.lua");
    fs::write(&target, "").expect("write target");
    symlink(&target, real.join("init.lua")).expect("init symlink");
    let linked = tmp.path().join("linked");
    symlink(&real, &linked).expect("dir symlink");

    let found = resolve_config(Some(&linked), None).expect("resolution");

    assert_eq!(
        found,
        real.canonicalize().expect("canonical").join("init.lua")
    );
    assert!(
        found.ends_with("init.lua"),
        "the final init symlink must not be resolved: {}",
        found.display()
    );
}

/// The home config is the default source when no `--config` flag is present.
///
/// This catches a resolver that ignores the home source.
#[test]
fn home_resolves_when_no_flag_is_given() {
    let tmp = TempDir::new().expect("temp dir");
    let home = config_dir(tmp.path(), "home");

    let found = resolve_config(None, Some(&home)).expect("resolution");

    assert_eq!(
        found,
        home.canonicalize()
            .expect("canonical home")
            .join("init.lua")
    );
}

/// A file passed as the explicit config directory is refused with the
/// not-a-directory error naming the path.
///
/// This catches an explicit path that falls back to the home default.
#[test]
fn an_explicit_file_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let file = tmp.path().join("config-file");
    fs::write(&file, "").expect("write file");

    let err =
        resolve_config(Some(&file), None).expect_err("a file is not a config directory");

    let message = err.to_string();
    assert!(message.contains("got a file"), "{message}");
    assert!(message.contains(&file.display().to_string()), "{message}");
}

/// A missing explicit directory is refused with the explicit missing error.
///
/// This catches a missing explicit path that silently falls back to home.
#[test]
fn a_missing_explicit_directory_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let missing = tmp.path().join("gone");

    let err =
        resolve_config(Some(&missing), None).expect_err("missing directory must fail");

    let message = err.to_string();
    assert!(message.contains("does not exist"), "{message}");
    assert!(
        message.contains(&missing.display().to_string()),
        "{message}"
    );
}

/// An explicit directory without `init.lua` is refused naming the directory.
///
/// This catches a check that accepts a directory with no configuration file.
#[test]
fn an_explicit_directory_without_init_lua_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let empty = tmp.path().join("empty");
    fs::create_dir_all(&empty).expect("empty dir");

    let err = resolve_config(Some(&empty), None).expect_err("missing init.lua must fail");

    let message = err.to_string();
    assert!(message.contains("no init.lua"), "{message}");
    assert!(message.contains(&empty.display().to_string()), "{message}");
}

/// A missing home config, a missing home directory, and a missing home value
/// share the default locating message.
///
/// This catches source errors that tell the user the wrong fix.
#[test]
fn a_missing_default_uses_the_default_locating_error() {
    let tmp = TempDir::new().expect("temp dir");
    let missing = tmp.path().join("no-config");
    let without_init = tmp.path().join("empty-home");
    fs::create_dir_all(&without_init).expect("empty home");

    for home in [Some(missing.as_path()), Some(without_init.as_path()), None] {
        let err = resolve_config(None, home).expect_err("missing default must fail");

        assert_eq!(
            err.to_string(),
            "could not locate init.lua: pass --config or create ~/.config/datamile/init.lua"
        );
    }
}

/// A non-directory default path uses the not-a-directory error.
///
/// This catches a source error that hides that the path is a file.
#[test]
fn a_default_file_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let file = tmp.path().join("home-config");
    fs::write(&file, "").expect("write file");

    let err = resolve_config(None, Some(&file)).expect_err("default file must fail");

    let message = err.to_string();
    assert!(message.contains("got a file"), "{message}");
    assert!(message.contains(&file.display().to_string()), "{message}");
}

/// An `init.lua` symlink to a directory is not a regular file, so it counts as
/// a missing `init.lua`.
///
/// This catches a check that accepts any path that exists.
#[test]
fn init_symlink_to_a_directory_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = tmp.path().join("config");
    fs::create_dir_all(&dir).expect("config dir");
    let target = tmp.path().join("target");
    fs::create_dir_all(&target).expect("target dir");
    symlink(&target, dir.join("init.lua")).expect("init symlink");

    let err =
        resolve_config(Some(&dir), None).expect_err("directory symlink is not init.lua");

    assert!(err.to_string().contains("no init.lua"), "{err}");
}

/// A configuration path that is not valid UTF-8 fails naming the path.
///
/// This catches a non-UTF-8 path that reaches the Lua loader or the digest.
#[test]
fn a_non_utf8_config_path_is_rejected() {
    let tmp = TempDir::new().expect("temp dir");
    let bad = tmp
        .path()
        .join(std::ffi::OsString::from_vec(b"bad\xff".to_vec()));
    fs::create_dir_all(&bad).expect("bad config dir");
    fs::write(bad.join("init.lua"), "").expect("init.lua");

    let err = resolve_config(Some(&bad), None).expect_err("non-UTF-8 path must fail");

    assert!(
        err.to_string().contains(&bad.display().to_string()),
        "{err}"
    );
}

/// A working-directory `init.lua` is never consulted.
///
/// This catches a resolver that searches the working directory upward.
#[test]
fn a_working_directory_init_lua_is_ignored() {
    let tmp = TempDir::new().expect("temp dir");
    fs::write(tmp.path().join("init.lua"), "").expect("write cwd init.lua");

    let err = resolve_config(None, None).expect_err("a cwd init.lua must not be used");

    assert!(err.to_string().contains("pass --config"), "{err}");
}
