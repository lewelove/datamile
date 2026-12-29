//! The instance lock is the one-daemon rule.

use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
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

/// A lock file whose pid cannot be written fails acquisition with the path.
///
/// This catches a pid write failure that leaves the lock silently held.
#[test]
fn unwritable_pid_file_fails_acquisition() {
    let dir = tempfile::tempdir().expect("temp");
    let path = lock_at(dir.path());
    let parent = path.parent().expect("lock parent");
    fs::create_dir_all(parent).expect("lock parent dir");
    let raw_path = CString::new(path.as_os_str().as_bytes()).expect("fifo path");
    // SAFETY: mkfifo reads the NUL-terminated path and returns a status code.
    let result = unsafe { libc::mkfifo(raw_path.as_ptr(), 0o600) };
    assert_eq!(result, 0, "mkfifo must create the lock path");

    let error = InstanceLock::acquire_at(&path)
        .expect_err("a fifo cannot be truncated as a pid file");

    assert!(
        matches!(&error, InstanceError::Io { path: failed, .. } if failed == &path),
        "unexpected: {error}"
    );
    assert!(
        error.to_string().contains(&path.display().to_string()),
        "the error must name the lock path: {error}"
    );
}

/// A busy lock reports a pid file read or parse failure with the lock path.
///
/// This catches an unreadable pid file that looks like an unknown process.
#[test]
fn busy_lock_reports_pid_read_and_parse_failures() {
    let dir = tempfile::tempdir().expect("temp");
    let path = lock_at(dir.path());
    let _holder = InstanceLock::acquire_at(&path).expect("first lock");

    fs::write(&path, [0xff, 0xfe]).expect("write invalid utf-8");
    let read_error = InstanceLock::acquire_at(&path).expect_err("second lock");
    assert!(
        matches!(&read_error, InstanceError::Busy { holder, .. }
            if holder.contains("cannot read pid file")
                && holder.contains(&path.display().to_string())),
        "unexpected: {read_error}"
    );

    fs::write(&path, "not a pid").expect("write invalid pid");
    let parse_error = InstanceLock::acquire_at(&path).expect_err("second lock");
    assert!(
        matches!(&parse_error, InstanceError::Busy { holder, .. }
            if holder.contains("does not hold a process id")
                && holder.contains(&path.display().to_string())),
        "unexpected: {parse_error}"
    );
    let holder_error = InstanceLock::holder_at(&path)
        .expect_err("holder_at must report the unreadable pid");
    assert!(
        matches!(&holder_error, InstanceError::Pid { path: failed, message }
            if failed == &path && message.contains("does not hold a process id")),
        "unexpected: {holder_error}"
    );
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
