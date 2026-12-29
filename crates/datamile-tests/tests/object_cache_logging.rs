//! Object cache failure warnings, tested in their own process so the capture
//! logger is the one process logger.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use datamile_cache::read_or_compute_cached;
use serde::{Deserialize, Serialize};

struct CaptureLogger(Arc<Mutex<Vec<String>>>);

impl log::Log for CaptureLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.0
            .lock()
            .expect("log records")
            .push(record.args().to_string());
    }

    fn flush(&self) {}
}

fn install_logger() -> Arc<Mutex<Vec<String>>> {
    let records = Arc::new(Mutex::new(Vec::new()));
    log::set_boxed_logger(Box::new(CaptureLogger(Arc::clone(&records))))
        .expect("the test installs the one process logger");
    log::set_max_level(log::LevelFilter::Trace);

    records
}

fn cache_files(cache_root: &Path) -> Vec<PathBuf> {
    let Ok(dir) = fs::read_dir(cache_root.join("objects")) else {
        return Vec::new();
    };

    dir.map(|entry| entry.expect("cache entry").path())
        .collect()
}

fn read_text(path: &Path) -> std::io::Result<String> {
    fs::read_to_string(path)
}

fn warning_naming(records: &Arc<Mutex<Vec<String>>>, prefix: &str, path: &Path) -> bool {
    let records = records.lock().expect("log records");
    let path_text = path.display().to_string();

    records
        .iter()
        .any(|line| line.starts_with(prefix) && line.contains(&path_text))
}

#[derive(Deserialize)]
struct BadSerialize;

impl Serialize for BadSerialize {
    fn serialize<S>(&self, _serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        Err(serde::ser::Error::custom("serialize boom"))
    }
}

/// Every cache write, removal, and serialize failure logs a warning that names
/// the cache path, while the computed value still returns to the caller.
///
/// The failure this catches is a cache directory or cache file problem that
/// looks like a working cache and leaves no trace for an operator.
#[test]
fn cache_failures_log_warnings_and_return_the_computed_value() {
    let records = install_logger();

    let write_dir = tempfile::tempdir().expect("temp dir");
    let source = write_dir.path().join("doc.txt");
    fs::write(&source, "payload").expect("source file");
    let blocked_root = write_dir.path().join("cache-file");
    fs::write(&blocked_root, "not a directory").expect("cache blocker");

    let value = read_or_compute_cached(&source, &blocked_root, "read_text", read_text)
        .expect("computed value returns on a cache write failure");
    let expected_cache = blocked_root.join("objects");

    assert_eq!(value, "payload");
    assert!(!expected_cache.exists());
    assert!(warning_naming(
        &records,
        "Failed to write object cache file",
        &expected_cache
    ));

    let remove_dir = tempfile::tempdir().expect("temp dir");
    let source = remove_dir.path().join("doc.txt");
    fs::write(&source, "payload").expect("source file");
    let cache_root = remove_dir.path().join("cache");
    read_or_compute_cached(&source, &cache_root, "read_text", read_text)
        .expect("first read");
    let cache_file = cache_files(&cache_root)
        .into_iter()
        .next()
        .expect("one cache file");
    fs::write(&cache_file, "{corrupt").expect("corrupt cache file");
    let objects = cache_root.join("objects");
    fs::set_permissions(&objects, fs::Permissions::from_mode(0o555))
        .expect("lock the cache directory");

    let value = read_or_compute_cached(&source, &cache_root, "read_text", read_text)
        .expect("computed value returns on a failed removal");
    fs::set_permissions(&objects, fs::Permissions::from_mode(0o755))
        .expect("restore the cache directory");

    assert_eq!(value, "payload");
    assert!(cache_file.exists());
    assert!(warning_naming(
        &records,
        "Failed to remove unparsable object cache file",
        &cache_file
    ));

    let serialize_dir = tempfile::tempdir().expect("temp dir");
    let source = serialize_dir.path().join("doc.txt");
    fs::write(&source, "payload").expect("source file");
    let cache_root = serialize_dir.path().join("cache");

    let _value: BadSerialize =
        read_or_compute_cached(&source, &cache_root, "read_bad", |_| {
            Ok::<BadSerialize, std::io::Error>(BadSerialize)
        })
        .expect("computed value returns on a serialize failure");

    assert_eq!(cache_files(&cache_root).len(), 0);
    assert!(warning_naming(
        &records,
        "Failed to serialize object cache entry for",
        &cache_root.join("objects")
    ));
}
