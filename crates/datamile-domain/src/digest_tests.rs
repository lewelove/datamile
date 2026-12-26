//! Contract of the shared configuration digest.
//!
//! The daemon and CLI compare this value, so equal directory content must give
//! equal values and every included input must change it.

use std::fs::{self, File};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use tempfile::TempDir;

use crate::config_digest;

fn set_mtime(path: &Path, secs: u64) {
    let file = File::options()
        .write(true)
        .open(path)
        .expect("open file for mtime");
    file.set_modified(UNIX_EPOCH + Duration::from_secs(secs))
        .expect("set mtime");
}

/// Equal file content, paths, sizes, and mtimes produce equal digests even
/// when the two directories were created in a different order.
///
/// This catches a digest that includes walk order or the directory path.
#[test]
fn equal_content_produces_equal_digests() {
    let first = TempDir::new().expect("first temp");
    let second = TempDir::new().expect("second temp");

    for (root, order) in [
        (first.path(), ["a.lua", "b.lua"].as_slice()),
        (second.path(), ["b.lua", "a.lua"].as_slice()),
    ] {
        for name in order {
            fs::write(root.join(name), format!("value = '{name}'")).expect("write");
            set_mtime(&root.join(name), 1_700_000_000);
        }
        fs::create_dir(root.join("nested")).expect("nested dir");
        fs::write(root.join("nested/c.lua"), "value = 'c'").expect("nested file");
        set_mtime(&root.join("nested/c.lua"), 1_700_000_100);
    }

    assert_eq!(
        config_digest(first.path()).expect("first digest"),
        config_digest(second.path()).expect("second digest")
    );
}

/// A nested file, a path change, a size change, and an mtime change each
/// produce a different digest.
///
/// This catches a digest that misses nesting or any one of the three inputs.
#[test]
fn each_digest_input_changes_the_value() {
    let root = TempDir::new().expect("temp");

    fs::write(root.path().join("a.lua"), "aa").expect("write a");
    set_mtime(&root.path().join("a.lua"), 1_700_000_000);
    let base = config_digest(root.path()).expect("base digest");

    fs::create_dir(root.path().join("nested")).expect("nested dir");
    fs::write(root.path().join("nested/b.lua"), "bb").expect("write nested");
    set_mtime(&root.path().join("nested/b.lua"), 1_700_000_000);
    let nested = config_digest(root.path()).expect("nested digest");
    assert_ne!(base, nested, "a nested file must change the digest");

    fs::rename(
        root.path().join("nested/b.lua"),
        root.path().join("nested/c.lua"),
    )
    .expect("rename nested");
    let renamed = config_digest(root.path()).expect("renamed digest");
    assert_ne!(nested, renamed, "a relative path must change the digest");

    fs::write(root.path().join("nested/c.lua"), "ccc").expect("write c");
    set_mtime(&root.path().join("nested/c.lua"), 1_700_000_000);
    let resized = config_digest(root.path()).expect("resized digest");
    assert_ne!(renamed, resized, "a byte size must change the digest");

    set_mtime(&root.path().join("nested/c.lua"), 1_700_000_050);
    let touched = config_digest(root.path()).expect("touched digest");
    assert_ne!(resized, touched, "an mtime must change the digest");
}

/// A symlink to a regular file contributes target metadata under the symlink
/// path, and a directory symlink contributes nothing.
///
/// This catches a digest that follows directory links, skips file links, or
/// uses the target's path instead of the symlink path.
#[test]
fn symlinks_follow_the_documented_rules() {
    let root = TempDir::new().expect("config temp");
    let outside = TempDir::new().expect("outside temp");
    fs::write(root.path().join("a.lua"), "aa").expect("write a");
    set_mtime(&root.path().join("a.lua"), 1_700_000_000);
    let plain = config_digest(root.path()).expect("plain digest");

    let external_dir = outside.path().join("folder");
    fs::create_dir(&external_dir).expect("external dir");
    fs::write(external_dir.join("hidden.lua"), "hidden").expect("hidden file");
    symlink(&external_dir, root.path().join("linked-dir")).expect("dir symlink");
    let with_dir_link = config_digest(root.path()).expect("dir link digest");
    assert_eq!(
        plain, with_dir_link,
        "a directory symlink contributes nothing"
    );

    let target = outside.path().join("target.lua");
    fs::write(&target, "target").expect("write target");
    set_mtime(&target, 1_700_000_000);
    symlink(&target, root.path().join("linked-file")).expect("file symlink");
    let with_file_link = config_digest(root.path()).expect("file link digest");
    assert_ne!(plain, with_file_link, "a file symlink contributes metadata");

    fs::write(&target, "target with more bytes").expect("grow target");
    set_mtime(&target, 1_700_000_000);
    let grown = config_digest(root.path()).expect("grown digest");
    assert_ne!(
        with_file_link, grown,
        "a target size change must change the digest"
    );
}

/// A dangling symlink fails the digest and names the dangling path.
///
/// This catches a walk that silently skips a link that points at nothing.
#[test]
fn dangling_symlink_fails_naming_the_path() {
    let root = TempDir::new().expect("temp");
    let dangling = root.path().join("dangling.lua");
    symlink(root.path().join("missing-target"), &dangling).expect("dangling link");

    let error = config_digest(root.path()).expect_err("dangling link must fail");

    assert!(
        error.to_string().contains(&dangling.display().to_string()),
        "{error}"
    );
}
