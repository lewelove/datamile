use std::fs;
use std::path::PathBuf;

use serde_json::json;

use crate::{
    SelfWrites, expand_path, file_meta, resolve_path, toml_to_json, write_atomic,
};

/// `~` expands to the home directory, `~/x` appends to it, and everything else
/// is taken verbatim.
#[test]
fn expand_path_handles_tilde_and_plain_paths() {
    if let Some(home) = dirs::home_dir() {
        assert_eq!(expand_path("~"), home);
        assert_eq!(expand_path("~/sub"), home.join("sub"));
    }

    assert_eq!(expand_path("/abs/path"), PathBuf::from("/abs/path"));
    assert_eq!(expand_path("rel/path"), PathBuf::from("rel/path"));
}

/// Absolute paths win, an existing direct child wins over a subdirectory, and a
/// dangling relative path falls back to the direct child.
#[test]
fn resolve_path_prefers_existing_candidates() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path();

    let absolute = config_dir.join("abs.toml");
    assert_eq!(
        resolve_path(absolute.to_str().unwrap(), config_dir),
        absolute
    );

    fs::write(config_dir.join("direct.toml"), "").unwrap();
    assert_eq!(
        resolve_path("direct.toml", config_dir),
        config_dir.join("direct.toml")
    );

    fs::create_dir(config_dir.join("nested")).unwrap();
    fs::write(config_dir.join("nested/deep.toml"), "").unwrap();
    assert_eq!(
        resolve_path("deep.toml", config_dir),
        config_dir.join("nested/deep.toml")
    );

    assert_eq!(
        resolve_path("missing.toml", config_dir),
        config_dir.join("missing.toml")
    );
}

/// Sibling configuration subdirectories resolve in natural name order.
///
/// This catches a resolver that picks the first directory from filesystem
/// order when `dir10` exists before `dir2`.
#[test]
fn resolve_path_tries_sibling_directories_in_natural_order() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path();

    let later = config_dir.join("dir10");
    let earlier = config_dir.join("dir2");
    fs::create_dir(&later).unwrap();
    fs::create_dir(&earlier).unwrap();
    fs::write(later.join("shared.toml"), "later").unwrap();
    fs::write(earlier.join("shared.toml"), "earlier").unwrap();

    assert_eq!(
        resolve_path("shared.toml", config_dir),
        earlier.join("shared.toml")
    );
}

/// Missing parents are created and an existing file is replaced without
/// leaving stale bytes behind.
#[test]
fn write_atomic_creates_parents_and_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a/b/c.bin");

    write_atomic(&path, b"\x00\x01binary").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"\x00\x01binary");

    write_atomic(&path, b"shorter").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"shorter");
}

/// A watcher must ignore both the create of the temp file and the rename onto
/// the target, so both names are recorded before either exists.
#[test]
fn write_atomic_records_the_temp_and_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.lock.json");
    let temp = dir.path().join("picked.tmp");
    let writes = SelfWrites::default();

    crate::io::write_atomic_with_temp(&path, b"{}", Some(&writes), &temp).unwrap();

    assert!(writes.forget(&path), "the target is recorded");
    assert!(writes.forget(&temp), "the temp path is recorded too");
}

/// A temp file left by a crash does not block the next write to the target.
#[test]
fn write_atomic_clears_a_stale_temp_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.lock.json");
    let temp = dir.path().join("picked.tmp");
    fs::write(&temp, b"junk").unwrap();

    crate::io::write_atomic_with_temp(&path, b"new", None, &temp).unwrap();

    assert_eq!(fs::read(&path).unwrap(), b"new");
    assert!(!temp.exists());
}

/// A failed write leaves no output and no record, so a later edit of the target
/// is not ignored as a self-write.
#[test]
fn failed_write_removes_the_temp_and_the_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("target");
    fs::create_dir(&path).unwrap();
    let temp = dir.path().join("picked.tmp");
    let writes = SelfWrites::default();

    // Renaming a file onto an existing directory fails after both names are
    // recorded.
    let result = crate::io::write_atomic_with_temp(&path, b"{}", Some(&writes), &temp);

    assert!(result.is_err());
    assert!(!temp.exists());
    assert!(!writes.forget(&path), "the target is no longer recorded");
    assert!(!writes.forget(&temp), "the temp is no longer recorded");
}

/// The rename keeps the temp file's owner-only mode, as the old temp writer
/// did.
#[cfg(unix)]
#[test]
fn write_atomic_target_stays_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.lock.json");

    write_atomic(&path, b"{}").unwrap();

    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

/// Lock metadata is the byte size plus whole seconds since the epoch.
#[test]
fn file_meta_reports_size_and_seconds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    fs::write(&path, b"hello").unwrap();

    let meta = fs::metadata(&path).unwrap();
    let info = file_meta(&meta).unwrap();

    assert_eq!(info.byte_size, 5);
    assert!(info.mtime > 0);
}

/// A nested TOML table and an array keep their shape and types after the
/// conversion to JSON.
///
/// This catches a conversion that drops nesting or turns a number into a
/// string, which would change what the media compiler sees.
#[test]
fn toml_converts_to_json() {
    let source = "name = \"x\"\ncount = 3\nnested = { flag = true }\nitems = [1, 2]\n";
    let toml_val = toml::from_str::<toml::Value>(source).unwrap();

    let json_val = toml_to_json(toml_val);

    assert_eq!(json_val["name"], json!("x"));
    assert_eq!(json_val["count"], json!(3));
    assert_eq!(json_val["nested"]["flag"], json!(true));
    assert_eq!(json_val["items"], json!([1, 2]));
}
