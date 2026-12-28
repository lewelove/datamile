//! The `d.fs` path rule: tilde expansion, lexical normalization, and
//! longest-existing-prefix canonicalization.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::path_rule::{expand_tilde, resolve_with_base};

/// `~` and `~/...` expand to the home directory, and `~user` stays literal.
///
/// This catches a tilde rule that expands another user's home or rewrites a
/// plain path.
#[test]
fn tilde_expands_only_the_current_user_form() {
    if let Some(home) = dirs::home_dir() {
        assert_eq!(expand_tilde(Path::new("~")), home);
        assert_eq!(expand_tilde(Path::new("~/music")), home.join("music"));
    }

    assert_eq!(
        expand_tilde(Path::new("~user/music")),
        PathBuf::from("~user/music")
    );
    assert_eq!(expand_tilde(Path::new("/abs")), PathBuf::from("/abs"));
    assert_eq!(expand_tilde(Path::new("rel")), PathBuf::from("rel"));
}

/// A relative path joins the base, and `..` and `.` segments collapse before
/// any filesystem access.
///
/// This catches a resolver that leaves `..` in the path or ignores the base.
#[test]
fn relative_paths_join_the_base_and_normalize_lexically() {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("canonical base");

    assert_eq!(
        resolve_with_base(Path::new("a/../b/./c"), &base),
        base.join("b/c")
    );
    assert_eq!(
        resolve_with_base(Path::new("~user/music"), &base),
        base.join("~user/music")
    );
    assert_eq!(resolve_with_base(Path::new("/"), &base), PathBuf::from("/"));
}

/// An existing path resolves its symlinks, and a missing path keeps the
/// canonical existing prefix plus the missing suffix.
///
/// This catches a resolver that returns the lexical path for an existing
/// symlink or drops the missing suffix.
#[test]
fn symlinks_canonicalize_and_missing_suffixes_stay_absolute() {
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("canonical base");
    let real = base.join("real");
    fs::create_dir(&real).expect("create real dir");
    fs::write(real.join("file.txt"), "data").expect("write file");
    let alias = base.join("alias");
    symlink(&real, &alias).expect("create symlink");

    let canon_real = real.canonicalize().expect("canonical real dir");

    assert_eq!(
        resolve_with_base(Path::new("alias/file.txt"), &base),
        canon_real.join("file.txt")
    );
    assert_eq!(
        resolve_with_base(Path::new("alias/missing/deep.txt"), &base),
        canon_real.join("missing/deep.txt")
    );

    let absolute = real.join("file.txt");
    assert_eq!(
        resolve_with_base(&absolute, Path::new("/ignored-base")),
        absolute.canonicalize().expect("canonical file")
    );
}
