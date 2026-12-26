//! The instance lock is the one-daemon rule.

use std::path::Path;

use super::{InstanceError, InstanceLock};

fn lock_at(dir: &Path) -> std::path::PathBuf {
    dir.join("state/datamile/instance.lock")
}

/// The first holder owns the lock; a second holder is refused.
#[test]
fn second_acquire_is_refused() {
    let dir = tempfile::tempdir().expect("temp");
    let path = lock_at(dir.path());

    let first = InstanceLock::acquire_at(&path).expect("first lock");
    let err = InstanceLock::acquire_at(&path).expect_err("second lock");

    assert!(
        matches!(err, InstanceError::Busy { .. }),
        "unexpected: {err}"
    );
    drop(first);
}

/// The kernel releases the lock when the holder goes away, so the next taker
/// succeeds even though the file is still there.
#[test]
fn released_lock_is_acquirable() {
    let dir = tempfile::tempdir().expect("temp");
    let path = lock_at(dir.path());

    let first = InstanceLock::acquire_at(&path).expect("first lock");
    drop(first);

    assert!(path.exists(), "the lock file is not deleted");
    InstanceLock::acquire_at(&path).expect("lock after release");
}

/// `holder_at` reports the holder without keeping the lock, and reports none
/// when it is free.
#[test]
fn holder_reports_the_live_holder_only() {
    let dir = tempfile::tempdir().expect("temp");
    let path = lock_at(dir.path());

    assert_eq!(InstanceLock::holder_at(&path).expect("probe"), None);

    let lock = InstanceLock::acquire_at(&path).expect("lock");
    assert_eq!(
        InstanceLock::holder_at(&path).expect("probe"),
        Some(std::process::id())
    );

    drop(lock);
    assert_eq!(InstanceLock::holder_at(&path).expect("probe"), None);
}
