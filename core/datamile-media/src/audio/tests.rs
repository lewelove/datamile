use std::collections::HashMap;

use serde_json::json;

use super::{AudioMetadata, AudioTagValue, insert_tag, sanitize_key};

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

/// A first value for a key stores one string, and the same value again does
/// not add a duplicate.
///
/// This catches a merge that always appends, which would turn one tag into a
/// list of identical entries.
#[test]
fn one_tag_value_is_stored_once() {
    let mut tags = HashMap::new();
    insert_tag(&mut tags, "artist".to_string(), "Foo");
    insert_tag(&mut tags, "artist".to_string(), "Foo");

    assert_eq!(tags["artist"], AudioTagValue::One("Foo".to_string()));
}

/// A second distinct value turns the tag into a list, a later repeat is
/// dropped, and a third distinct value grows the list.
///
/// This catches a merge that keeps only the last value, stores the same value
/// twice, or stops growing once the list exists.
#[test]
fn distinct_values_promote_a_tag_to_a_list() {
    let mut tags = HashMap::new();
    insert_tag(&mut tags, "genre".to_string(), "Jazz");
    insert_tag(&mut tags, "genre".to_string(), "Modal");
    insert_tag(&mut tags, "genre".to_string(), "Jazz");
    insert_tag(&mut tags, "genre".to_string(), "Blues");

    assert_eq!(
        tags["genre"],
        AudioTagValue::Many(vec![
            "Jazz".to_string(),
            "Modal".to_string(),
            "Blues".to_string(),
        ])
    );
}

/// A cache file written before the typed enum still reads: one string is
/// `One`, and a list of strings is `Many`.
///
/// This catches a payload that only accepts the new in-memory shape and would
/// force every user to drop the object cache after an upgrade.
#[test]
fn cached_payload_with_string_and_list_tags_deserializes() {
    let cached = json!({
        "path": "/lib/A/sample.mp3",
        "tags": {
            "artist": "Foo artist",
            "genre": ["Jazz", "Modal"],
        },
        "physics": {
            "file_size": 1,
            "mtime": 2,
            "duration_ms": 3,
            "sample_rate": 48_000,
            "bit_depth": null,
            "channels": 2,
            "audio_bitrate": 4,
            "overall_bitrate": 5,
            "format": "Mpeg",
        },
    });

    let metadata: AudioMetadata =
        serde_json::from_value(cached.clone()).expect("cached metadata");

    assert_eq!(
        metadata.tags["artist"],
        AudioTagValue::One("Foo artist".to_string())
    );
    assert_eq!(
        metadata.tags["genre"],
        AudioTagValue::Many(vec!["Jazz".to_string(), "Modal".to_string()])
    );

    // The next write keeps the same tag shape, so the cache stays compatible.
    let written = serde_json::to_value(&metadata).expect("metadata json");
    assert_eq!(written["tags"], cached["tags"]);
}
