use std::fs;

use serde_json::json;

use super::{probe_file, probe_file_cached_canonical, sanitize_key};

/// Small tagged MPEG file shared with the embed action's tests.
const FIXTURE_MP3: &[u8] =
    include_bytes!("../../../../actions/rust/embed/tests/fixtures/full_test.mp3");

/// Tag keys collapse punctuation, whitespace and uppercase into `snake_case`.
#[test]
fn sanitize_key_normalizes_tag_names() {
    assert_eq!(sanitize_key("Album Artist"), "album_artist");
    assert_eq!(sanitize_key("TPE1"), "tpe1");
    assert_eq!(
        sanitize_key("  --MusicBrainz Release Group ID--  "),
        "musicbrainz_release_group_id"
    );
}

/// Probing the fixture extracts its artist tag and MPEG physics.
#[test]
fn probe_file_reads_tags_and_physics() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.mp3");
    fs::write(&path, FIXTURE_MP3).unwrap();

    let metadata = probe_file(&path).unwrap();

    assert_eq!(metadata.path, path);
    assert_eq!(metadata.physics.sample_rate, 48_000);
    assert_eq!(metadata.physics.channels, 2);
    assert_eq!(metadata.physics.format, "Mpeg");
    assert!(metadata.physics.duration_ms > 0);
    assert_eq!(metadata.tags.get("artist"), Some(&json!("Foo artist")));
}

/// A second probe of the same path reuses one flat object under
/// `<cache_root>/objects`.
#[test]
fn cached_probe_stores_one_flat_object() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.mp3");
    fs::write(&path, FIXTURE_MP3).unwrap();
    let canon_path = fs::canonicalize(&path).unwrap();
    let cache_root = dir.path().join("cache");

    let first = probe_file_cached_canonical(&canon_path, &cache_root).unwrap();
    let second = probe_file_cached_canonical(&canon_path, &cache_root).unwrap();

    assert_eq!(first.physics.sample_rate, second.physics.sample_rate);
    assert_eq!(first.tags, second.tags);
    assert!(!cache_root.join("harvest").exists());

    let cached: Vec<_> = fs::read_dir(cache_root.join("objects"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(cached.len(), 1, "expected a single object blob");

    let stored: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cached[0]).unwrap()).unwrap();
    assert!(
        stored["physics"].is_object(),
        "payload must deserialize directly as AudioMetadata"
    );
}
