//! Contract of the canonical lock: key order, strict tags, normalization,
//! depth truncation and the atomic write path.

use std::path::PathBuf;

use datamile_fs::SelfWrites;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    EntityLocation, EntityLock, LOCK_SUFFIX, LockFile, TagScalar, TagValue, is_lock_file,
    lock_path,
};

fn minimal() -> LockFile {
    LockFile {
        media_type: "album".to_string(),
        entity: EntityLock {
            id: "x".to_string(),
            location: EntityLocation::new(PathBuf::from("/lib/A"))
                .expect("absolute path"),
            tags: crate::Tags::default(),
            objects: crate::Objects::default(),
            images: crate::Images::default(),
            nodes: crate::Nodes::default(),
        },
    }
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
                {"tags": {"title": "T"}, "location": {"mtime": 9, "byte_size": 5, "path": "a.flac", "kind": "file"}},
                {"tags": {"title": "First"}}
            ]},
            "images": {"main": [{
                "source": {"file": {"mtime": 7, "byte_size": 3, "path": "cover.jpg"}},
                "edit": {"filter": "lanczos", "fit": "crop"},
                "height": 4, "width": 4, "address": "abc"
            }]},
            "objects": {"info": {"b": 1, "a": 2}},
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
              "path": "cover.jpg",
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
            "path": "a.flac",
            "byte_size": 5,
            "mtime": 9
          },
          "tags": {
            "title": "T"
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

/// Only a `dir` with an absolute path can locate a lock's own relative paths.
#[test]
fn entity_location_rejects_a_file_kind_or_relative_path() {
    let file_kind = r#"{"album":{"id":"x","location":{"kind":"file","path":"/lib/A"}}}"#;
    let relative = r#"{"album":{"id":"x","location":{"kind":"dir","path":"lib/A"}}}"#;

    assert!(parse(file_kind).is_err(), "a file root must be refused");
    assert!(parse(relative).is_err(), "a relative root must be refused");
}

/// A lock names exactly one media type, and the requested type must match.
#[test]
fn lock_requires_one_matching_media_type() {
    let two = r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"}},
        "vinyl":{"id":"x","location":{"kind":"dir","path":"/lib/A"}}}"#;

    assert!(parse(two).is_err(), "two media types are not one lock");
    assert!(
        LockFile::from_json_str("vinyl", two).is_err(),
        "the envelope must hold one key"
    );

    let album = r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"}}}"#;
    assert!(
        LockFile::from_json_str("vinyl", album).is_err(),
        "the requested media type must match the envelope"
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
    let tags = &lock.entity.tags;
    assert_eq!(
        tags.get("s"),
        Some(&TagValue::Scalar(TagScalar::String("a".to_string())))
    );
    assert_eq!(tags.get("i"), Some(&TagValue::Scalar(TagScalar::Int(3))));
    assert_eq!(
        tags.get("f"),
        Some(&TagValue::Scalar(TagScalar::Float(1.5)))
    );
    assert_eq!(
        tags.get("b"),
        Some(&TagValue::Scalar(TagScalar::Bool(true)))
    );
    assert_eq!(
        tags.get("nums"),
        Some(&TagValue::List(vec![TagScalar::Int(1), TagScalar::Int(2)]))
    );
    assert_eq!(
        tags.get("mixed_numbers"),
        Some(&TagValue::List(vec![
            TagScalar::Int(1),
            TagScalar::Float(2.5)
        ])),
        "integers and floats are one numeric list"
    );
    assert_eq!(tags.len(), 7, "the four empty tags are omitted");
}

/// A tag is a scalar or a homogeneous scalar list; anything else is refused.
#[test]
fn tags_reject_nested_tables_mixed_lists_and_non_scalars() {
    let cases = [
        (r#"{"a":1}"#, "tag 'bad'"),
        (r#"[1,"a"]"#, "homogeneous"),
        (r"[[1]]", "scalars or scalar lists"),
        (r"1.0e400", ""),
    ];

    for (bad, expected) in cases {
        let raw = format!(
            r#"{{"album":{{"id":"x","location":{{"kind":"dir","path":"/lib/A"}},"tags":{{"bad":{bad}}}}}}}"#
        );
        let error = parse(&raw).expect_err("an invalid tag must fail");
        let message = error.to_string();
        assert!(
            expected.is_empty() || message.contains(expected),
            "{bad}: unexpected error: {message}"
        );
    }
}

/// Empty objects and arrays are stripped at every depth and keys are sorted.
#[test]
fn objects_strip_empty_values_recursively_and_sort_keys() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "objects":{
            "info":{"z":1,"a":2,"drop":"","nested":{"b":3,"a":4}},
            "drop":null,
            "empty":{},
            "list":["keep","",null,[],{"q":1}]
        }
    }}"#;

    let lock = parse(raw).expect("valid objects");
    let serialized = serde_json::to_value(&lock.entity.objects).expect("json");
    let expected = json!({
        "info": {"a": 2, "nested": {"a": 4, "b": 3}, "z": 1},
        "list": ["keep", {"q": 1}]
    });

    assert_eq!(serialized, expected);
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

/// `truncate` drops only `nodes` below the requested depth.
#[test]
fn truncate_keeps_depth_levels_of_nodes() {
    let none = nested().truncated(0);
    assert!(none.entity.nodes.is_empty(), "depth 0 drops the root nodes");
    assert_eq!(none.entity.tags.len(), 1, "unrelated fields survive");

    let one = nested().truncated(1);
    let tracks = one.entity.nodes.get("track").expect("track level kept");
    assert_eq!(tracks.len(), 1);
    assert!(
        tracks[0].nodes.is_empty(),
        "depth 1 drops the track's children"
    );

    let two = nested().truncated(2);
    let tracks = two.entity.nodes.get("track").expect("track level kept");
    let bonus = tracks[0].nodes.get("bonus").expect("bonus level kept");
    assert_eq!(bonus.len(), 1);

    assert_eq!(two, nested(), "a deep enough depth changes nothing");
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

    let value: Value = serde_json::from_str(&bytes).expect("json");
    assert_eq!(value["album"]["id"], json!("x"));
}
