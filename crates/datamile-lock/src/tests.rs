//! Contract of the canonical lock: key order, strict tags, normalization,
//! depth truncation and the atomic write path.

use std::path::PathBuf;

use datamile_fs::SelfWrites;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::entity::EntityLocation;
use crate::{
    EntityKey, EntityLock, LOCK_SUFFIX, Locator, LockFile, Step, TargetKey,
    expand_locator, is_lock_file, lock_path, parse_locator,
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
                {"tags": {"title": "T"}, "location": {"mtime": 9, "byte_size": 5, "path": "/lib/A/a.flac", "kind": "file"}},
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
            "path": "/lib/A/a.flac",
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

/// Every tag renders as text for the search index: strings stay as written,
/// numbers and booleans read as the wire shows them, and a list joins with
/// `", "`.
///
/// Empty tags are dropped at parse time, so they never reach the index. This
/// catches a renderer that guesses one value for a list or skips a number.
#[test]
fn tags_render_every_value_as_text() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "tags":{
            "album":"Kind of Blue",
            "genre":["Jazz","Modal",""],
            "live":true,
            "rating":2.5,
            "score":2.0,
            "year":1959,
            "empty":"",
            "none":null,
            "list":[]
        }
    }}"#;
    let tags = parse(raw).expect("valid tags").entity.tags;

    // Tag names sort, so the result order is stable.
    assert_eq!(
        tags.text_values(),
        vec![
            "Kind of Blue".to_string(),
            "Jazz, Modal".to_string(),
            "true".to_string(),
            "2.5".to_string(),
            "2.0".to_string(),
            "1959".to_string(),
        ]
    );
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
    let none = serde_json::to_value(&nested().truncated(0).entity).expect("json");
    assert!(none.get("nodes").is_none(), "depth 0 drops the root nodes");
    assert_eq!(
        none["tags"],
        json!({"album": "A"}),
        "unrelated fields survive"
    );

    let one = serde_json::to_value(&nested().truncated(1).entity).expect("json");
    let track = &one["nodes"]["track"][0];
    assert_eq!(
        track["tags"],
        json!({"title": "t"}),
        "the track level stays"
    );
    assert!(
        track.get("nodes").is_none(),
        "depth 1 drops the track's children"
    );

    let two = serde_json::to_value(&nested().truncated(2).entity).expect("json");
    assert_eq!(
        two["nodes"]["track"][0]["nodes"]["bonus"][0]["tags"],
        json!({"title": "b"}),
        "the bonus level stays at depth 2"
    );

    assert_eq!(
        nested().truncated(2),
        nested(),
        "a deep enough depth changes nothing"
    );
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
        assert!(
            parse_locator(raw.into()).is_err(),
            "'{raw}' must be rejected"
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
        assert!(
            parse_locator(Locator::Steps(vec![step.clone()])).is_err(),
            "{step:?} must be rejected"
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
    assert!(expand_locator(Locator::Steps(Vec::new())).is_err());
    assert!(expand_locator(Locator::Steps(vec![Step::Index(1)])).is_err());
    assert!(expand_locator("1.tags".into()).is_err());
}

/// A target key is the JSON pair `[id, path]`. Its path always starts with the
/// media type, so a reader can name the media type without parsing the lock.
#[test]
fn target_key_is_a_two_tuple_with_a_media_first_path() {
    let path = vec![
        Step::Key("album".to_string()),
        Step::Key("nodes".to_string()),
        Step::Key("track".to_string()),
        Step::Index(1),
    ];
    let key = TargetKey::try_from(("x".to_string(), path.clone())).expect("target");

    assert_eq!(key.media_type(), "album");

    let json = serde_json::to_value(&key).expect("serialize");
    assert_eq!(json, json!(["x", ["album", "nodes", "track", 1]]));
    assert_eq!(
        serde_json::from_value::<TargetKey>(json).expect("deserialize"),
        key
    );
}

/// An id and a path are both required, the first step is the media type, and a
/// path never carries an empty key, a zero index or an index above `2^53 - 1`.
#[test]
fn target_key_rejects_an_empty_id_path_or_step() {
    let album = Step::Key("album".to_string());

    for (id, path) in [
        (String::new(), vec![album.clone()]),
        ("x".to_string(), Vec::new()),
        ("x".to_string(), vec![Step::Index(1)]),
        ("x".to_string(), vec![Step::Key(String::new())]),
        ("x".to_string(), vec![album.clone(), Step::Index(0)]),
    ] {
        assert!(
            TargetKey::try_from((id.clone(), path.clone())).is_err(),
            "{id:?} {path:?} must be rejected"
        );
    }

    for invalid in [
        json!(["x", []]),
        json!(["x", ["album", 9_007_199_254_740_992u64]]),
    ] {
        assert!(
            serde_json::from_value::<TargetKey>(invalid.clone()).is_err(),
            "{invalid} must be rejected on the wire"
        );
    }
}

/// A node location path must be absolute. The error names the media type, the
/// entity id and the path, and tells the user to recompile.
#[test]
fn lock_with_a_relative_node_path_is_refused() {
    let raw = r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"},"nodes":{"track":[{"location":{"kind":"file","path":"a.flac","mtime":1,"byte_size":2}}]}}}"#;

    let error = parse(raw)
        .expect_err("a relative node path must be refused")
        .to_string();

    assert!(error.contains("album"), "{error}");
    assert!(error.contains('x'), "{error}");
    assert!(error.contains("a.flac"), "{error}");
    assert!(error.contains("recompile"), "{error}");
}

/// A valid path walks the compiled entity: root, tags, objects, images and
/// nodes, by key or by 1-based index.
#[test]
fn validate_path_walks_the_compiled_entity() {
    let raw = r#"{"album":{
        "id":"x",
        "location":{"kind":"dir","path":"/lib/A"},
        "tags":{"album":"A"},
        "objects":{"info":{"a":1}},
        "images":{"main":[{
            "source":{"file":{"mtime":7,"byte_size":3,"path":"cover.jpg"}},
            "address":"abc","width":4,"height":4
        }]},
        "nodes":{"track":[{"tags":{"title":"t"}}]}
    }}"#;
    let lock = parse(raw).expect("valid lock");

    for path in [
        vec![Step::Key("album".to_string())],
        vec![
            Step::Key("album".to_string()),
            Step::Key("location".to_string()),
            Step::Key("path".to_string()),
        ],
        vec![
            Step::Key("album".to_string()),
            Step::Key("tags".to_string()),
            Step::Key("album".to_string()),
        ],
        vec![
            Step::Key("album".to_string()),
            Step::Key("objects".to_string()),
            Step::Key("info".to_string()),
            Step::Key("a".to_string()),
        ],
        vec![
            Step::Key("album".to_string()),
            Step::Key("images".to_string()),
            Step::Key("main".to_string()),
            Step::Index(1),
            Step::Key("address".to_string()),
        ],
        vec![
            Step::Key("album".to_string()),
            Step::Key("nodes".to_string()),
            Step::Key("track".to_string()),
            Step::Index(1),
            Step::Key("tags".to_string()),
            Step::Key("title".to_string()),
        ],
    ] {
        assert!(lock.validate_path(&path).is_ok(), "{path:?} must resolve");
    }
}

/// A path that names another media type, a missing key, an out-of-bounds
/// index, a zero index or an index into an object is refused.
#[test]
fn validate_path_rejects_missing_keys_and_bad_indexes() {
    let lock = nested();

    for path in [
        Vec::new(),
        vec![Step::Key("vinyl".to_string())],
        vec![
            Step::Key("album".to_string()),
            Step::Key("missing".to_string()),
        ],
        vec![
            Step::Key("album".to_string()),
            Step::Key("nodes".to_string()),
            Step::Key("track".to_string()),
            Step::Index(2),
        ],
        vec![
            Step::Key("album".to_string()),
            Step::Key("nodes".to_string()),
            Step::Key("track".to_string()),
            Step::Index(0),
        ],
        vec![Step::Key("album".to_string()), Step::Index(1)],
        vec![
            Step::Key("album".to_string()),
            Step::Key("tags".to_string()),
            Step::Index(1),
        ],
        vec![
            Step::Key("album".to_string()),
            Step::Key("id".to_string()),
            Step::Key("deeper".to_string()),
        ],
    ] {
        assert!(
            lock.validate_path(&path).is_err(),
            "{path:?} must be rejected"
        );
    }
}
