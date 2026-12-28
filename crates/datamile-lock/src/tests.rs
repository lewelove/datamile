//! Contract of the canonical lock: key order, strict tags, normalization, and
//! the atomic write path.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use datamile_fs::SelfWrites;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    EntityKey, LOCK_SUFFIX, Locator, LockError, LockFile, Step, expand_locator,
    is_lock_file, lock_path, parse_locator,
};

fn minimal() -> LockFile {
    parse(r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"}}}"#)
        .expect("minimal lock")
}

fn parse(raw: &str) -> Result<LockFile, crate::LockError> {
    LockFile::from_json_str("album", raw)
}

/// Every level keeps its pinned key order and child node order.
#[test]
fn lock_serializes_keys_in_the_opinionated_order() {
    let raw = r#"{
        "album": {
            "nodes": {"track": [
                {"tags": {"title": "T"}, "info": {"tracknumber": 1}, "location": {"mtime": 9, "byte_size": 5, "path": "/lib/A/a.flac", "kind": "file"}},
                {"tags": {"title": "First"}}
            ]},
            "images": {"main": [{
                "source": {"file": {"mtime": 7, "byte_size": 3, "path": "/lib/A/cover.jpg"}},
                "edit": {"filter": "lanczos", "fit": "crop"},
                "height": 4, "width": 4, "address": "abc"
            }]},
            "objects": {"info": {"b": 1, "a": 2}},
            "info": {"year": 1992, "labels": ["Warp"]},
            "tags": {"album": "A"},
            "location": {"path": "/lib/A", "kind": "dir"},
            "id": "x"
        }
    }"#;

    let lock = parse(raw).expect("valid lock");
    let expected = r#"{
  "album": {
    "id": "x",
    "location": {
      "kind": "dir",
      "path": "/lib/A"
    },
    "tags": {
      "album": "A"
    },
    "info": {
      "labels": [
        "Warp"
      ],
      "year": 1992
    },
    "objects": {
      "info": {
        "a": 2,
        "b": 1
      }
    },
    "images": {
      "main": [
        {
          "address": "abc",
          "width": 4,
          "height": 4,
          "edit": {
            "fit": "crop",
            "filter": "lanczos"
          },
          "source": {
            "file": {
              "path": "/lib/A/cover.jpg",
              "byte_size": 3,
              "mtime": 7
            }
          }
        }
      ]
    },
    "nodes": {
      "track": [
        {
          "location": {
            "kind": "file",
            "path": "/lib/A/a.flac",
            "byte_size": 5,
            "mtime": 9
          },
          "tags": {
            "title": "T"
          },
          "info": {
            "tracknumber": 1
          }
        },
        {
          "tags": {
            "title": "First"
          }
        }
      ]
    }
  }
}"#;

    assert_eq!(lock.to_json_pretty().expect("serialize"), expected);
}

/// Scalars and homogeneous scalar lists are valid Info values, with names
/// sorted in byte order.
#[test]
fn info_accepts_scalars_and_homogeneous_lists() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "info":{
            "text":"Ambient",
            "int":3,
            "float":1.5,
            "flag":true,
            "strings":["a","b"],
            "numbers":[1,2.5],
            "flags":[true,false]
        }
    }}"#;

    let lock = parse(raw).expect("valid info");
    let info = serde_json::to_value(&lock.entity.info).expect("json");

    assert_eq!(
        info,
        json!({
            "flag": true,
            "float": 1.5,
            "int": 3,
            "numbers": [1, 2.5],
            "strings": ["a", "b"],
            "text": "Ambient",
            "flags": [true, false]
        })
    );
}

/// Every invalid Info name or value is a `Shape` failure that names the info
/// map, the field, and the bad value.
#[test]
fn info_rejects_bad_names_and_values_as_shape_errors() {
    let cases = [
        (
            r#"{"empty_text":""}"#,
            vec!["info", "empty_text", "must not be empty", "\"\""],
        ),
        (
            r#"{"none":null}"#,
            vec!["info", "none", "must not be empty", "null"],
        ),
        (
            r#"{"empty_list":[]}"#,
            vec!["info", "empty_list", "must not be empty", "[]"],
        ),
        (
            r#"{"empty_object":{}}"#,
            vec!["info", "empty_object", "must not be empty", "{}"],
        ),
        (
            r#"{"nested":{"a":1}}"#,
            vec!["info", "nested", "nested tables", "{\"a\":1}"],
        ),
        (
            r#"{"nested_item":[1,{"a":2}]}"#,
            vec!["info", "nested_item", "nested tables"],
        ),
        (
            r#"{"mixed":[1,"a"]}"#,
            vec!["info", "mixed", "homogeneous", "[1,\"a\"]"],
        ),
        (
            r#"{"huge":9223372036854775808}"#,
            vec!["info", "huge", "i64 range", "9223372036854775808"],
        ),
        (
            r#"{"huge_float":18446744073709551616}"#,
            vec!["info.huge_float", "i64 range"],
        ),
        (
            r#"{"low_float":-9223372036854775809}"#,
            vec!["info.low_float", "i64 range"],
        ),
        (r#"{"Bad":1}"#, vec!["info", "Bad", "[a-z0-9_]+"]),
        (r#"{"123":1}"#, vec!["info", "123", "all digits"]),
        (r#"{"":1}"#, vec!["info", "", "non-empty string"]),
    ];

    for (info, expected) in cases {
        let raw = format!(
            r#"{{"album":{{"id":"x","location":{{"kind":"dir","path":"/lib/A"}},"info":{info}}}}}"#
        );
        let error = parse(&raw).expect_err("invalid info must fail");
        assert!(matches!(error, LockError::Shape(_)), "{info}: {error:?}");
        let message = error.to_string();
        for part in expected {
            assert!(
                message.contains(part),
                "{info}: '{part}' missing from '{message}'"
            );
        }
    }
}

fn reader_info() -> crate::Info {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "info":{
            "text":"Ambient",
            "int":7,
            "float":1.0,
            "flag":true,
            "list":["a","b"],
            "digits":"007",
            "limit":"9223372036854775807",
            "over":"9223372036854775808",
            "negative":-3,
            "plus":"+7",
            "alpha":"7a"
        }
    }}"#;

    parse(raw).expect("valid info").entity.info
}

/// The Info text reader keeps strings as written, renders numbers as text, and
/// returns absent for booleans, lists, and missing fields.
#[test]
fn info_text_reader_follows_its_rules() {
    let info = reader_info();

    assert_eq!(info.text("text"), Some("Ambient".to_string()));
    assert_eq!(info.text("int"), Some("7".to_string()));
    assert_eq!(info.text("float"), Some("1.0".to_string()));
    assert_eq!(info.text("flag"), None);
    assert_eq!(info.text("list"), None);
    assert_eq!(info.text("missing"), None);
}

/// The Info number reader accepts non-negative integers and ASCII digit
/// strings up to the signed 64-bit limit, and returns absent for other kinds.
#[test]
fn info_number_reader_follows_its_rules() {
    let info = reader_info();

    assert_eq!(info.number("int"), Some(7));
    assert_eq!(info.number("digits"), Some(7));
    assert_eq!(info.number("limit"), Some(i64::MAX as u64));
    assert_eq!(info.number("over"), None);
    assert_eq!(info.number("negative"), None);
    assert_eq!(info.number("float"), None);
    assert_eq!(info.number("flag"), None);
    assert_eq!(info.number("list"), None);
    assert_eq!(info.number("plus"), None);
    assert_eq!(info.number("alpha"), None);
    assert_eq!(info.number("missing"), None);
}

/// An empty Info map is omitted from the serialized entity and does not keep
/// an otherwise empty node alive.
#[test]
fn empty_info_is_omitted_and_empty_nodes_still_prune() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "info":{},
        "nodes":{
            "track":[{"info":{}},{"info":{"tracknumber":1}}]
        }
    }}"#;

    let lock = parse(raw).expect("valid empty info");
    let value = serde_json::to_value(&lock).expect("json");

    assert!(value["album"].get("info").is_none());
    assert_eq!(
        value["album"]["nodes"]["track"],
        json!([{"info": {"tracknumber": 1}}])
    );
}

/// A stored lock root must be a `dir` with an absolute path, because the
/// lock's own paths are read relative to that directory.
///
/// A `file` kind fails as `Shape` and names the kind. A relative path fails as
/// `RelativeLocation` with the path. This catches a root that is accepted
/// without a usable base or reports the wrong identifier.
#[test]
fn entity_location_rejects_a_file_kind_or_relative_path() {
    let file_kind = r#"{"album":{"id":"x","location":{"kind":"file","path":"/lib/A"}}}"#;
    let relative = r#"{"album":{"id":"x","location":{"kind":"dir","path":"lib/A"}}}"#;

    let file_error = parse(file_kind).expect_err("a file root must be refused");
    assert!(matches!(file_error, LockError::Shape(_)), "{file_error:?}");
    assert!(file_error.to_string().contains("file"), "{file_error}");

    let relative_error = parse(relative).expect_err("a relative root must be refused");
    let LockError::RelativeLocation(path) = &relative_error else {
        panic!("expected RelativeLocation, got {relative_error:?}");
    };
    assert_eq!(path, &PathBuf::from("lib/A"));
}

/// A stored lock names exactly one Media type, and a reader that requests a
/// type accepts only that name.
///
/// An empty envelope and a two-key envelope fail as `MediaTypeMismatch` with
/// the key count. A single key that differs from the requested Media type
/// fails with both names. This catches an envelope check that misses the key
/// count or silently accepts another Media type.
#[test]
fn lock_requires_one_matching_media_type() {
    let two = r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"}},
        "vinyl":{"id":"y","location":{"kind":"dir","path":"/lib/B"}}}"#;
    let album = r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"}}}"#;

    let empty = parse("{}").expect_err("an empty envelope is not one lock");
    assert!(
        matches!(empty, LockError::MediaTypeMismatch(_)),
        "{empty:?}"
    );
    assert!(empty.to_string().contains("found 0"), "{empty}");

    let multiple = parse(two).expect_err("two media types are not one lock");
    assert!(
        matches!(multiple, LockError::MediaTypeMismatch(_)),
        "{multiple:?}"
    );
    assert!(multiple.to_string().contains("found 2"), "{multiple}");
    assert!(
        LockFile::parse(two).is_err(),
        "the envelope must hold one key"
    );

    let mismatch = LockFile::from_json_str("vinyl", album)
        .expect_err("the requested media type must match the envelope");
    assert!(
        matches!(mismatch, LockError::MediaTypeMismatch(_)),
        "{mismatch:?}"
    );
    assert!(mismatch.to_string().contains("'album'"), "{mismatch}");
    assert!(mismatch.to_string().contains("'vinyl'"), "{mismatch}");
}

/// Invalid JSON text is a `Parse` failure that keeps the parser line and
/// column.
///
/// The cases are truncated input, trailing text, and a number literal that
/// `serde_json` cannot represent. This catches a parser error that loses its
/// position or lands in the `Shape` class.
#[test]
fn invalid_json_text_is_a_parse_error_with_position() {
    let error = parse("{\"album\": {").expect_err("truncated JSON must fail");
    let LockError::Parse(source) = &error else {
        panic!("expected Parse, got {error:?}");
    };
    assert!(source.line() >= 1, "line missing: {error}");
    assert!(source.column() >= 1, "column missing: {error}");

    let message = error.to_string();
    assert!(message.contains("line"), "{message}");
    assert!(message.contains("column"), "{message}");

    let trailing = parse("{} {}").expect_err("trailing text must fail");
    assert!(matches!(trailing, LockError::Parse(_)), "{trailing:?}");

    let out_of_range = parse(
        r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"},"tags":{"n":1.0e400}}}"#,
    )
    .expect_err("an unrepresentable number must fail");
    assert!(
        matches!(out_of_range, LockError::Parse(_)),
        "{out_of_range:?}"
    );
}

/// Valid JSON that breaks a lock field or value rule is a `Shape` failure.
///
/// The message names the map or field and the bad value. The cases are an
/// empty Entity id, a non-`dir` Entity location kind, and a mixed tag list.
/// This catches shape errors that collapse into `Parse` or hide the bad
/// value.
#[test]
fn invalid_lock_shape_names_the_field_and_bad_value() {
    let cases = [
        (
            r#"{"album":{"id":"","location":{"kind":"dir","path":"/lib/A"}}}"#,
            vec!["id", "\"\""],
        ),
        (
            r#"{"album":{"id":"x","location":{"kind":"file","path":"/lib/A"}}}"#,
            vec!["location kind", "file"],
        ),
        (
            r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"},"tags":{"genre":[1,"a"]}}}"#,
            vec!["genre", "homogeneous", "[1,\"a\"]"],
        ),
    ];

    for (raw, expected) in cases {
        let error = parse(raw).expect_err("a bad lock shape must fail");
        assert!(matches!(error, LockError::Shape(_)), "{raw}: {error:?}");
        let message = error.to_string();
        for part in expected {
            assert!(
                message.contains(part),
                "{raw}: '{part}' missing from '{message}'"
            );
        }
    }
}

/// Lock IO failures keep one class per condition.
///
/// A missing file is `Read`, a write that cannot create the target is `Write`,
/// and a read-only directory is `ReadOnly`. This catches an IO mapping that
/// collapses conditions or turns a permission error into `Write`.
#[test]
fn lock_io_failures_keep_their_error_class() {
    let dir = TempDir::new().expect("temp");

    let read_error =
        LockFile::read(dir.path(), "album").expect_err("missing lock must fail");
    assert!(
        matches!(read_error, LockError::Read { .. }),
        "{read_error:?}"
    );

    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, "not a directory").expect("blocker");
    let write_error = minimal()
        .write_if_changed(&blocker, None)
        .expect_err("a file path is not a lock directory");
    assert!(
        matches!(write_error, LockError::Write { .. }),
        "{write_error:?}"
    );

    let readonly = TempDir::new().expect("temp");
    std::fs::set_permissions(readonly.path(), std::fs::Permissions::from_mode(0o555))
        .expect("chmod");
    let write_result = minimal().write_if_changed(readonly.path(), None);
    std::fs::set_permissions(readonly.path(), std::fs::Permissions::from_mode(0o755))
        .expect("chmod back");
    let readonly_error = write_result.expect_err("a read-only directory must fail");
    assert!(
        matches!(readonly_error, LockError::ReadOnly { .. }),
        "{readonly_error:?}"
    );
}

/// Scalars and scalar lists pass; empty values are dropped, not serialized.
#[test]
fn tags_accept_scalars_and_lists_and_omit_empty_values() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "tags":{
            "s":"a","i":3,"f":1.5,"b":true,
            "text":["a","b"],"nums":[1,2],"mixed_numbers":[1,2.5],
            "empty":"","none":null,"list":[],"map":{}
        }
    }}"#;

    let lock = parse(raw).expect("valid tags");
    let tags = serde_json::to_value(&lock.entity.tags).expect("json");

    // The four empty tags are dropped, and an integer beside a float stays one
    // numeric list.
    assert_eq!(
        tags,
        json!({
            "s": "a",
            "i": 3,
            "f": 1.5,
            "b": true,
            "text": ["a", "b"],
            "nums": [1, 2],
            "mixed_numbers": [1, 2.5]
        })
    );
}

/// One scalar tag reads as text and as a whole number, so a caller never has
/// to serialize the tag map to probe a field.
///
/// A list and a boolean have no single value for these reads, so they return
/// `None`. This catches an accessor that guesses a value out of a list.
#[test]
fn tags_read_as_text_and_whole_numbers() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "tags":{
            "text":"Ambient",
            "num":7,
            "float":2.5,
            "list":["a","b"],
            "flag":true,
            "numeric_text":"12"
        }
    }}"#;
    let tags = parse(raw).expect("valid tags").entity.tags;

    assert_eq!(tags.text("text"), Some("Ambient".to_string()));
    assert_eq!(tags.text("num"), Some("7".to_string()));
    assert_eq!(tags.text("float"), Some("2.5".to_string()));
    assert_eq!(tags.text("list"), None);
    assert_eq!(tags.text("flag"), None);
    assert_eq!(tags.text("missing"), None);

    assert_eq!(tags.number("num"), Some(7));
    assert_eq!(tags.number("numeric_text"), Some(12));
    assert_eq!(tags.number("float"), None);
    assert_eq!(tags.number("list"), None);
    assert_eq!(tags.number("missing"), None);
}

/// A tag is a scalar or a homogeneous scalar list; anything else is refused.
#[test]
fn tags_reject_nested_tables_mixed_lists_and_non_scalars() {
    let cases = [
        (r#"{"a":1}"#, "tag 'bad'"),
        (r#"[1,"a"]"#, "homogeneous"),
        (r"[[1]]", "scalars or scalar lists"),
    ];

    for (bad, expected) in cases {
        let raw = format!(
            r#"{{"album":{{"id":"x","location":{{"kind":"dir","path":"/lib/A"}},"tags":{{"bad":{bad}}}}}}}"#
        );
        let error = parse(&raw).expect_err("an invalid tag must fail");
        assert!(matches!(error, LockError::Shape(_)), "{bad}: {error:?}");
        let message = error.to_string();
        assert!(
            expected.is_empty() || message.contains(expected),
            "{bad}: unexpected error: {message}"
        );
    }
}

/// Empty strings, empty arrays, empty objects, and nulls stay at every depth
/// while object keys sort recursively.
///
/// This catches normalization that drops empty values or leaves nested keys
/// unsorted.
#[test]
fn objects_preserve_empty_and_null_values_and_sort_keys() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "objects":{
            "info":{"z":1,"a":2,"drop":"","nested":{"b":3,"a":4,"none":null}},
            "drop":null,
            "empty":{},
            "empty_string":"",
            "list":["keep","",null,[],{"q":1}]
        }
    }}"#;

    let lock = parse(raw).expect("valid objects");
    let text = serde_json::to_string(&lock.entity.objects).expect("json");
    assert_eq!(
        text,
        concat!(
            "{\"drop\":null,\"empty\":{},\"empty_string\":\"\",",
            "\"info\":{\"a\":2,\"drop\":\"\",\"nested\":{\"a\":4,\"b\":3,\"none\":null},\"z\":1},",
            "\"list\":[\"keep\",\"\",null,[],{\"q\":1}]}"
        )
    );
}

/// A stored object null survives a Lock write and read round-trip.
///
/// This catches a write or parse step that drops a stored object null.
#[test]
fn objects_preserve_null_through_a_round_trip() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "objects":{"meta":{"a":null,"b":{"c":null},"d":[null]}}
    }}"#;

    let lock = parse(raw).expect("valid objects with nulls");
    let text = lock.to_json_pretty().expect("serialize");
    assert!(text.contains("\"a\": null"), "{text}");
    assert!(text.contains("\"c\": null"), "{text}");
    assert_eq!(parse(&text).expect("parse round-trip"), lock);
}

/// A node with no location and no data is pruned; a virtual node with a tag
/// stays.
#[test]
fn empty_node_locks_are_pruned() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "nodes":{
            "track":[{},{"tags":{"title":"kept"}}],
            "gone":[{},{"nodes":{}}]
        }
    }}"#;

    let lock = parse(raw).expect("valid nodes");
    let nodes = serde_json::to_value(&lock.entity.nodes).expect("json");

    assert_eq!(nodes, json!({"track": [{"tags": {"title": "kept"}}]}));
}

fn nested() -> LockFile {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "tags":{"album":"A"},
        "nodes":{"track":[{
            "tags":{"title":"t"},
            "nodes":{"bonus":[{"tags":{"title":"b"}}]}
        }]}
    }}"#;

    parse(raw).expect("valid lock")
}

/// The write path skips identical bytes and records its own writes.
#[test]
fn write_if_changed_skips_identical_bytes_and_declares_writes() {
    let dir = TempDir::new().expect("temp");
    let lock = minimal();
    let path = lock_path(dir.path(), "album");
    let writes = SelfWrites::default();

    let first = lock
        .write_if_changed(dir.path(), Some(&writes))
        .expect("first write");
    assert!(first.modified);
    assert!(path.exists());
    assert!(
        writes.forget(&path),
        "the target is declared so a watcher ignores it"
    );

    let second = lock
        .write_if_changed(dir.path(), Some(&writes))
        .expect("second write");
    assert!(!second.modified, "identical bytes are not rewritten");
    assert!(!writes.forget(&path), "an unchanged lock declares nothing");
}

/// Lock names are built in one place: `<dir>/<media_type>.lock.json`.
#[test]
fn lock_paths_and_detection_use_the_shared_suffix() {
    let dir = PathBuf::from("/lib/A");
    let path = lock_path(&dir, "album");

    assert_eq!(path, dir.join(format!("album{LOCK_SUFFIX}")));
    assert!(is_lock_file(&path));
    assert!(!is_lock_file(&dir.join("album.toml")));
}

/// A fresh `LockFile::read` sees what `write_if_changed` put on disk.
#[test]
fn read_round_trips_a_written_lock() {
    let dir = TempDir::new().expect("temp");
    let lock = minimal();
    lock.write_if_changed(dir.path(), None).expect("write");

    assert_eq!(LockFile::read(dir.path(), "album").expect("read"), lock);
    assert!(
        LockFile::read(dir.path(), "vinyl").is_err(),
        "a missing media type lock is an error"
    );
}

/// The compiled entity is what a reader round-trips: no field is lost.
#[test]
fn entity_round_trips_byte_for_byte() {
    let lock = nested();
    let bytes = lock.to_json_pretty().expect("serialize");
    let parsed = parse(&bytes).expect("parse");

    assert_eq!(parsed, lock);
    assert_eq!(parsed.to_json_pretty().expect("serialize"), bytes);
    assert_eq!(LockFile::parse(&bytes).expect("parse envelope"), lock);

    let value: Value = serde_json::from_str(&bytes).expect("json");
    assert_eq!(value["album"]["id"], json!("x"));
}

/// One directory can hold several media types, so the key keeps them apart:
/// the same dir under two media types is two keys, ordered by media type
/// first, and the key survives a round-trip through JSON.
#[test]
fn entity_key_separates_media_types_in_one_dir() {
    let album = EntityKey {
        media_type: "album".to_string(),
        dir: PathBuf::from("/lib/A"),
    };
    let vinyl = EntityKey {
        media_type: "vinyl".to_string(),
        dir: PathBuf::from("/lib/A"),
    };

    assert_ne!(album, vinyl);
    assert!(album < vinyl, "the media type orders first");

    let raw = serde_json::to_string(&album).expect("serialize");
    assert_eq!(
        serde_json::from_str::<EntityKey>(&raw).expect("parse"),
        album
    );
}

/// A dotted path splits into keys, and a segment of digits becomes a 1-based
/// index. A hyphen stays part of the key, so `release-group.id` reads a
/// MusicBrainz-style document.
#[test]
fn parse_locator_splits_keys_and_positive_indexes() {
    assert_eq!(
        parse_locator("album".into()).expect("root"),
        vec![Step::Key("album".to_string())]
    );
    assert_eq!(
        parse_locator("album.nodes.track.1".into()).expect("nested"),
        vec![
            Step::Key("album".to_string()),
            Step::Key("nodes".to_string()),
            Step::Key("track".to_string()),
            Step::Index(1),
        ]
    );
    assert_eq!(
        parse_locator("release-group.id".into()).expect("hyphen"),
        vec![
            Step::Key("release-group".to_string()),
            Step::Key("id".to_string()),
        ]
    );
}

/// A malformed path fails at parse time. An empty segment, a zero index or a
/// leading zero never reaches the lock, because both would be read as a
/// different key than the caller wrote.
#[test]
fn parse_locator_rejects_empty_segments_and_non_positive_indexes() {
    for raw in [
        "",
        ".a",
        "a.",
        "a..b",
        "0",
        "00",
        "01",
        "a.0",
        "a.01",
        "9007199254740992",
        "99999999999999999999999999",
    ] {
        let error = parse_locator(raw.into()).expect_err("a malformed locator must fail");
        assert!(
            matches!(error, LockError::InvalidTargetPath(_)),
            "'{raw}': {error:?}"
        );
    }
}

/// A dotted string and the same steps as a list parse to the same vector.
#[test]
fn parse_locator_reads_a_string_and_a_list_the_same_way() {
    let from_text = parse_locator("album.nodes.track.1".into()).expect("string");
    let from_list = parse_locator(Locator::Steps(vec![
        Step::Key("album".to_string()),
        Step::Key("nodes".to_string()),
        Step::Key("track".to_string()),
        Step::Index(1),
    ]))
    .expect("list");

    assert_eq!(from_text, from_list);
}

/// An empty step list is the identity path. A bad step in a list fails the
/// same way a bad string segment does.
#[test]
fn parse_locator_accepts_an_empty_list_and_rejects_bad_steps() {
    assert_eq!(
        parse_locator(Locator::Steps(Vec::new())).expect("identity"),
        Vec::<Step>::new()
    );

    for step in [
        Step::Key(String::new()),
        Step::Index(0),
        Step::Index(9_007_199_254_740_992),
    ] {
        let error = parse_locator(Locator::Steps(vec![step.clone()]))
            .expect_err("a bad step must fail");
        assert!(
            matches!(error, LockError::InvalidTargetPath(_)),
            "{step:?}: {error:?}"
        );
    }
}

/// A lock-rooted locator splits into its media type and the steps inside the
/// entity. The split knows no declared media types.
#[test]
fn expand_locator_splits_media_and_steps() {
    let nested = expand_locator("album.tags.genre".into()).expect("nested");
    assert_eq!(nested.media, "album");
    assert_eq!(
        nested.steps,
        vec![
            Step::Key("tags".to_string()),
            Step::Key("genre".to_string()),
        ]
    );

    let root = expand_locator("album".into()).expect("media only");
    assert_eq!(root.media, "album");
    assert_eq!(root.steps, Vec::<Step>::new());

    let unknown = expand_locator("mystery.tags.genre".into()).expect("unknown media");
    assert_eq!(unknown.media, "mystery");
    assert_eq!(
        unknown.steps,
        vec![
            Step::Key("tags".to_string()),
            Step::Key("genre".to_string()),
        ]
    );
}

/// A lock-rooted locator needs a media type as its first step.
#[test]
fn expand_locator_rejects_an_empty_locator_and_an_index_first_step() {
    for locator in [
        Locator::Steps(Vec::new()),
        Locator::Steps(vec![Step::Index(1)]),
        "1.tags".into(),
    ] {
        let error = expand_locator(locator).expect_err("a locator needs a media key");
        assert!(
            matches!(error, LockError::InvalidTargetPath(_)),
            "{error:?}"
        );
    }
}

/// A stored image source path must be absolute so no reader joins it with the
/// Entity root.
///
/// A relative or tilde path fails as `Shape` and names the Entity id, image
/// namespace, and path. This catches a parser that accepts a path needing a
/// hidden base.
#[test]
fn lock_refuses_a_relative_or_tilde_image_source_path() {
    for bad in ["cover.png", "~/cover.png"] {
        let raw = format!(
            r#"{{"album":{{"id":"x","location":{{"kind":"dir","path":"/lib/A"}},"images":{{"main":[{{"address":"abc","width":1,"height":1,"source":{{"file":{{"path":"{bad}","byte_size":1,"mtime":1}}}}}}]}}}}}}"#
        );
        let error = parse(&raw).expect_err("a non-absolute image source must fail");
        assert!(matches!(error, LockError::Shape(_)), "{bad}: {error:?}");
        let message = error.to_string();
        for part in ["x", "main", bad] {
            assert!(
                message.contains(part),
                "{bad}: '{part}' missing from '{message}'"
            );
        }
    }
}

/// A stored Node location path must be absolute so an old lock is recompiled.
///
/// The failure is `RelativeNodeLocation` and names the Media type, the Entity
/// id, the path, and the recompile instruction. This catches a relative Node
/// path that parses as valid or loses its owner in the message.
#[test]
fn lock_with_a_relative_node_path_is_refused() {
    let raw = r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"},"nodes":{"track":[{"location":{"kind":"file","path":"a.flac","mtime":1,"byte_size":2}}]}}}"#;

    let error = parse(raw).expect_err("a relative node path must be refused");
    let LockError::RelativeNodeLocation {
        media_type,
        id,
        path,
    } = &error
    else {
        panic!("expected RelativeNodeLocation, got {error:?}");
    };
    assert_eq!(media_type, "album");
    assert_eq!(id, "x");
    assert_eq!(path, &PathBuf::from("a.flac"));

    let message = error.to_string();
    assert!(message.contains("album"), "{message}");
    assert!(message.contains('x'), "{message}");
    assert!(message.contains("a.flac"), "{message}");
    assert!(message.contains("recompile"), "{message}");
}
