//! `FsHooks` behaviour around `read_memoized`.

use std::fs;
use std::path::{Path, PathBuf};

use mlua::Lua;

use super::read_text;

/// Host state a hook writes, so a test can see that the hook ran and which path
/// it saw.
struct Seen(PathBuf);

/// A hook that re-enters the VM and inserts app data.
///
/// Both actions fail loudly when the stdlib still holds an app data borrow, so
/// this hook doubles as the borrow probe for [`crate::read_memoized`].
fn record_path(lua: &Lua, path: &Path) -> mlua::Result<()> {
    let marker: i64 = lua.load("return 40 + 2").eval()?;
    assert_eq!(marker, 42, "a hook must be able to call back into Lua");

    lua.set_app_data(Seen(path.to_path_buf()));

    Ok(())
}

/// Refuses lock files, the way a host compile guard does.
fn refuse_lock_files(_lua: &Lua, path: &Path) -> mlua::Result<()> {
    if path.extension().is_some_and(|ext| ext == "lock") {
        return Err(mlua::Error::RuntimeError(String::from(
            "a lock is never an input",
        )));
    }

    Ok(())
}

/// A hook sees the canonical path and runs with no app data borrow held.
#[test]
fn on_read_sees_the_canonical_path_with_no_borrow_held() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("probe.txt");
    fs::write(&path, "data").expect("write the probe");

    let lua = super::lua();
    crate::enable_memo(&lua);
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(record_path),
            ..crate::FsHooks::default()
        },
    );

    assert_eq!(read_text(&lua, &path).expect("read"), "data");

    let seen = lua.app_data_ref::<Seen>().expect("the hook must have run");
    assert_eq!(seen.0, path.canonicalize().expect("canonical probe path"));
}

/// `read_memoized` expands a leading `~` before it canonicalizes, so a host
/// hook never sees a literal `~` in a path.
#[test]
fn on_read_sees_an_expanded_tilde() {
    let Some(home) = dirs::home_dir() else {
        return;
    };

    let lua = super::lua();
    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(record_path),
            ..crate::FsHooks::default()
        },
    );

    let raw = Path::new("~/.datamile-probe-that-does-not-exist");
    let value = crate::read_memoized(&lua, "probe", raw, |_| Ok::<(), anyhow::Error>(()))
        .expect("read the probe");

    assert!(matches!(value, mlua::Value::Nil));

    let seen = lua.app_data_ref::<Seen>().expect("the hook must have run");
    assert_eq!(seen.0, home.join(".datamile-probe-that-does-not-exist"));
}

/// The hook runs before the memo lookup, so a compile guard still refuses a
/// path whose value is already cached.
#[test]
fn on_read_runs_before_the_memo_lookup() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("album.lock");
    fs::write(&path, "x").expect("write the lock stand-in");

    let lua = super::lua();
    crate::enable_memo(&lua);

    assert_eq!(read_text(&lua, &path).expect("read before the guard"), "x");

    crate::set_fs_hooks(
        &lua,
        crate::FsHooks {
            on_read: Some(refuse_lock_files),
            ..crate::FsHooks::default()
        },
    );

    let err = read_text(&lua, &path).expect_err("a refused path must fail");
    assert!(
        format!("{err}").contains("a lock is never an input"),
        "unexpected error: {err}"
    );
}
