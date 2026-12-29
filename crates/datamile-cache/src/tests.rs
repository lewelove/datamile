use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::Duration;

use serde_json::json;

use crate::{
    CacheError, ObjectFormat, read_object_cached, read_object_cached_with_format,
    read_or_compute_cached,
};

/// Stand-in compute step: the file contents, or the IO error.
fn read_text(path: &Path) -> std::io::Result<String> {
    fs::read_to_string(path)
}

/// Stand-in compute step with a different payload type: the file size.
fn read_len(path: &Path) -> std::io::Result<u64> {
    fs::metadata(path).map(|meta| meta.len())
}

/// Every file stored under `<cache_root>/objects`.
fn cache_files(cache_root: &Path) -> Vec<PathBuf> {
    let Ok(dir) = fs::read_dir(cache_root.join("objects")) else {
        return Vec::new();
    };
    dir.map(|entry| entry.unwrap().path()).collect()
}

/// The single cached file, asserted unique.
fn only_cache_file(cache_root: &Path) -> PathBuf {
    let files = cache_files(cache_root);
    assert_eq!(files.len(), 1, "expected a single cache file");
    files.into_iter().next().unwrap()
}

/// The JSON value stored in one cache file.
fn cached_value(cache_file: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(cache_file).unwrap()).unwrap()
}

/// A computed value is stored flat and served without calling compute again.
#[test]
fn read_or_compute_cached_reuses_the_stored_value() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.txt");
    fs::write(&path, "first").unwrap();

    let calls = std::cell::Cell::new(0);
    let compute = |path: &Path| {
        calls.set(calls.get() + 1);
        read_text(path)
    };

    let value = read_or_compute_cached(&path, &cache_root, "read_text", compute).unwrap();
    assert_eq!(value, "first");

    let again = read_or_compute_cached(&path, &cache_root, "read_text", compute).unwrap();
    assert_eq!(again, "first");
    assert_eq!(calls.get(), 1, "second read must not recompute");
    assert_eq!(cached_value(&only_cache_file(&cache_root)), json!("first"));
}

/// Editing the file misses the old key and writes a second file; old entries
/// are deliberately not collected.
#[test]
fn read_or_compute_cached_recomputes_after_modification() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.txt");
    fs::write(&path, "first").unwrap();

    read_or_compute_cached(&path, &cache_root, "read_text", read_text).unwrap();

    sleep(Duration::from_millis(20));
    fs::write(&path, "second").unwrap();
    let value =
        read_or_compute_cached(&path, &cache_root, "read_text", read_text).unwrap();

    assert_eq!(value, "second");
    assert_eq!(cache_files(&cache_root).len(), 2);
}

/// Two readers with different payload types use separate files and stay warm.
#[test]
fn distinct_reader_keys_use_separate_files() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.txt");
    fs::write(&path, "payload").unwrap();

    let text_calls = std::cell::Cell::new(0);
    let read_text_once = |path: &Path| {
        text_calls.set(text_calls.get() + 1);
        read_text(path)
    };
    let size_calls = std::cell::Cell::new(0);
    let read_size_once = |path: &Path| {
        size_calls.set(size_calls.get() + 1);
        read_len(path)
    };

    let text =
        read_or_compute_cached(&path, &cache_root, "read_toml", read_text_once).unwrap();
    let size =
        read_or_compute_cached(&path, &cache_root, "read_image", read_size_once).unwrap();

    assert_eq!(text, "payload");
    assert_eq!(size, 7);

    // Each key must return its own typed value, not the sibling's payload.
    assert_eq!(
        read_or_compute_cached(&path, &cache_root, "read_toml", read_text_once).unwrap(),
        "payload"
    );
    assert_eq!(
        read_or_compute_cached(&path, &cache_root, "read_image", read_size_once).unwrap(),
        7
    );
    assert_eq!(text_calls.get(), 1);
    assert_eq!(size_calls.get(), 1);

    let files = cache_files(&cache_root);
    assert_eq!(files.len(), 2, "one file per reader key");
    let values: Vec<serde_json::Value> =
        files.iter().map(|file| cached_value(file)).collect();
    assert!(values.contains(&json!("payload")));
    assert!(values.contains(&json!(7)));
}

/// A file that no longer parses as `T` is dropped and rebuilt.
#[test]
fn read_or_compute_cached_rebuilds_corrupt_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.txt");
    fs::write(&path, "payload").unwrap();

    read_or_compute_cached(&path, &cache_root, "read_text", read_text).unwrap();
    let cache_file = only_cache_file(&cache_root);
    fs::write(&cache_file, "{corrupt").unwrap();

    let value =
        read_or_compute_cached(&path, &cache_root, "read_text", read_text).unwrap();
    assert_eq!(value, "payload");
    assert_eq!(cached_value(&cache_file), json!("payload"));
}

/// Corrupting one reader's file leaves the other reader's file intact.
#[test]
fn corrupt_reader_file_does_not_affect_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.txt");
    fs::write(&path, "payload").unwrap();

    read_or_compute_cached(&path, &cache_root, "read_toml", read_text).unwrap();
    read_or_compute_cached(&path, &cache_root, "read_image", read_len).unwrap();

    let files = cache_files(&cache_root);
    assert_eq!(files.len(), 2);
    let image_file = files
        .iter()
        .find(|file| cached_value(file) == json!(7))
        .expect("image cache file");
    fs::write(image_file, "{corrupt").unwrap();

    let value =
        read_or_compute_cached(&path, &cache_root, "read_image", read_len).unwrap();
    assert_eq!(value, 7);
    assert_eq!(cached_value(image_file), json!(7));

    let sibling = files
        .iter()
        .find(|file| *file != image_file)
        .expect("sibling cache file");
    assert_eq!(cached_value(sibling), json!("payload"));
    assert_eq!(cache_files(&cache_root).len(), 2);
}

/// A failed compute leaves no cache file behind.
#[test]
fn failing_compute_leaves_the_cache_unwritten() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.txt");
    fs::write(&path, "payload").unwrap();

    let fail =
        |_: &Path| -> std::io::Result<String> { Err(std::io::Error::other("boom")) };

    read_or_compute_cached(&path, &cache_root, "read_text", fail).unwrap_err();
    assert!(!cache_root.join("objects").exists());
}

/// Concurrent writers of distinct keys each get their own file.
#[test]
fn concurrent_writers_preserve_every_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("doc.txt");
    fs::write(&path, "payload").unwrap();
    let cache_root = dir.path().join("cache");

    std::thread::scope(|scope| {
        for index in 0..8 {
            let path = &path;
            let cache_root = &cache_root;
            scope.spawn(move || {
                let key = format!("read_{index}");
                read_or_compute_cached(path, cache_root, &key, read_text).unwrap();
            });
        }
    });

    assert_eq!(cache_files(&cache_root).len(), 8);
}

/// JSON and TOML documents are parsed once and then served from their cache
/// file without rewriting it.
#[test]
fn valid_documents_are_cached_and_reused() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let json_path = dir.path().join("doc.json");
    fs::write(&json_path, r#"{"a": 1}"#).unwrap();

    assert_eq!(
        read_object_cached(&json_path, &cache_root).unwrap(),
        json!({ "a": 1 })
    );
    let cache_file = only_cache_file(&cache_root);
    assert_eq!(cached_value(&cache_file), json!({ "a": 1 }));
    let first_mtime = fs::metadata(&cache_file).unwrap().modified().unwrap();

    sleep(Duration::from_millis(20));
    assert_eq!(
        read_object_cached(&json_path, &cache_root).unwrap(),
        json!({ "a": 1 })
    );
    assert_eq!(
        fs::metadata(&cache_file).unwrap().modified().unwrap(),
        first_mtime,
        "cache hit must not rewrite the file"
    );

    let toml_path = dir.path().join("doc.toml");
    fs::write(&toml_path, "a = 2\n").unwrap();
    assert_eq!(
        read_object_cached(&toml_path, &cache_root).unwrap(),
        json!({ "a": 2 })
    );
    assert_eq!(cache_files(&cache_root).len(), 2);
}

/// Size and mtime are part of the cache key, so an edited file is re-parsed
/// into a new file and the old one stays untouched.
#[test]
fn changed_size_or_mtime_invalidates_the_cache() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.json");

    fs::write(&path, r#"{"a": 1}"#).unwrap();
    read_object_cached(&path, &cache_root).unwrap();

    sleep(Duration::from_millis(20));
    fs::write(&path, r#"{"a": 1, "b": 2}"#).unwrap();
    assert_eq!(
        read_object_cached(&path, &cache_root).unwrap(),
        json!({ "a": 1, "b": 2 })
    );
    assert_eq!(cache_files(&cache_root).len(), 2);
}

/// An unreadable cache file is dropped and rebuilt from the source.
#[test]
fn corrupt_cache_entries_are_reparsed() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.json");
    fs::write(&path, r#"{"a": 1}"#).unwrap();

    read_object_cached(&path, &cache_root).unwrap();
    let cache_file = only_cache_file(&cache_root);
    fs::write(&cache_file, "not json").unwrap();

    assert_eq!(
        read_object_cached(&path, &cache_root).unwrap(),
        json!({ "a": 1 })
    );
    assert_eq!(cached_value(&cache_file), json!({ "a": 1 }));
}

/// Whitespace-only documents carry no data and read as JSON null.
#[test]
fn empty_documents_read_as_null() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("empty.json");
    fs::write(&path, "  \n").unwrap();

    assert_eq!(read_object_cached(&path, &cache_root).unwrap(), json!(null));
    assert_eq!(read_object_cached(&path, &cache_root).unwrap(), json!(null));
}

/// Only JSON and TOML are cacheable documents.
#[test]
fn unsupported_extensions_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.yaml");
    fs::write(&path, "a: 1").unwrap();

    let err = read_object_cached(&path, &cache_root).unwrap_err();
    assert!(matches!(
        err,
        CacheError::InvalidFileExtension { expected, .. } if expected == "json or toml"
    ));
}

/// A caller that already knows the format overrides the file extension, so a
/// `.txt` document is parsed as the reader asked.
#[test]
fn explicit_format_overrides_the_extension() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let path = dir.path().join("doc.txt");
    fs::write(&path, "a = 3\n").unwrap();

    let value =
        read_object_cached_with_format(&path, &cache_root, ObjectFormat::Toml).unwrap();

    assert_eq!(value, json!({ "a": 3 }));
}

/// A symlinked directory and its target share one cache file.
#[test]
fn symlinked_path_and_target_share_one_cache_file() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("doc.json"), r#"{"a": 1}"#).unwrap();
    symlink(&real, dir.path().join("alias")).unwrap();

    let via_alias =
        read_object_cached(&dir.path().join("alias/doc.json"), &cache_root).unwrap();
    let via_target = read_object_cached(&real.join("doc.json"), &cache_root).unwrap();

    assert_eq!(via_alias, json!({ "a": 1 }));
    assert_eq!(via_target, via_alias);
    assert_eq!(cache_files(&cache_root).len(), 1);
}

/// A broken symlink fails with the path and OS error and stores no cache entry.
#[test]
fn broken_symlink_fails_and_writes_no_cache_entry() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");
    let link = dir.path().join("broken.json");
    symlink(dir.path().join("missing.json"), &link).unwrap();

    let err = read_object_cached(&link, &cache_root).unwrap_err();

    assert!(
        matches!(err, CacheError::Io(ref e) if e.kind() != std::io::ErrorKind::NotFound)
    );
    assert!(err.to_string().contains(&link.display().to_string()));
    assert!(!cache_root.join("objects").exists());
}

/// A missing source file surfaces the underlying not-found IO error.
#[test]
fn missing_files_surface_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");

    let err =
        read_object_cached(&dir.path().join("missing.json"), &cache_root).unwrap_err();
    assert!(
        matches!(err, CacheError::Io(ref e) if e.kind() == std::io::ErrorKind::NotFound)
    );
    assert!(!cache_root.join("objects").exists());
}

/// Malformed documents report which parser failed.
#[test]
fn malformed_documents_report_the_parse_error() {
    let dir = tempfile::tempdir().unwrap();
    let cache_root = dir.path().join("cache");

    let json_path = dir.path().join("bad.json");
    fs::write(&json_path, "{oops").unwrap();
    assert!(matches!(
        read_object_cached(&json_path, &cache_root).unwrap_err(),
        CacheError::JsonParse { .. }
    ));

    let toml_path = dir.path().join("bad.toml");
    fs::write(&toml_path, "= nope").unwrap();
    assert!(matches!(
        read_object_cached(&toml_path, &cache_root).unwrap_err(),
        CacheError::TomlParse { .. }
    ));
}
