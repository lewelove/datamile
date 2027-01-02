//! The typed event stream: rendering and serialization. Plus the scope and
//! external-index rules the pass builds on.

use std::collections::BTreeSet;
use std::path::PathBuf;

use datamile_lock::EntityKey;

use super::{UpdateEvent, encode_line};
use crate::deps::{ExternalIndex, index_entity, unindex_entity};

fn added() -> UpdateEvent {
    UpdateEvent::Added {
        media_type: "album".to_string(),
        id: "Artist - A".to_string(),
        dir: PathBuf::from("/music/A"),
    }
}

fn finished(failed: usize) -> UpdateEvent {
    UpdateEvent::Finished {
        discovered: 2,
        added: 1,
        updated: 1,
        unchanged: 0,
        removed: 0,
        failed,
    }
}

/// Every event carries its exact Display text.
///
/// The failure this catches is a log line whose wording or field order drifts
/// between the CLI and the daemon.
#[test]
fn every_event_renders_its_exact_display_text() {
    let cases = [
        (
            UpdateEvent::Started {
                discovered: 3,
                dirty: 1,
            },
            "Verifying 3 roots (1 dirty)...",
        ),
        (added(), "Added album 'Artist - A' (/music/A)"),
        (
            UpdateEvent::Updated {
                media_type: "album".to_string(),
                id: "Artist - A".to_string(),
                dir: PathBuf::from("/music/A"),
            },
            "Updated album 'Artist - A' (/music/A)",
        ),
        (
            UpdateEvent::Unchanged {
                media_type: "album".to_string(),
                id: "Artist - A".to_string(),
                dir: PathBuf::from("/music/A"),
            },
            "Unchanged album 'Artist - A' (/music/A)",
        ),
        (
            UpdateEvent::Removed {
                media_type: "album".to_string(),
                dir: PathBuf::from("/music/A"),
            },
            "Removed album (/music/A)",
        ),
        (
            UpdateEvent::Failed {
                media_type: "album".to_string(),
                dir: Some(PathBuf::from("/music/A")),
                error: "bad hook".to_string(),
            },
            "Failed album (/music/A): bad hook",
        ),
        (
            UpdateEvent::Failed {
                media_type: "album".to_string(),
                dir: None,
                error: "bad state".to_string(),
            },
            "Failed album: bad state",
        ),
        (
            finished(1),
            "Finished: 2 discovered, 1 added, 1 updated, 0 unchanged, 0 removed, 1 failed.",
        ),
    ];

    for (event, expected) in cases {
        assert_eq!(event.to_string(), expected);
    }
}

/// Every event encodes as one JSON line without a trailing newline.
///
/// The failure this catches is an encoder that returns no line or adds bytes
/// that break the LF-framed control protocol.
#[test]
fn every_event_encodes_to_one_json_line_without_a_newline() {
    let cases = [
        (
            UpdateEvent::Started {
                discovered: 2,
                dirty: 1,
            },
            r#"{"event":"started","discovered":2,"dirty":1}"#,
        ),
        (
            added(),
            r#"{"event":"added","media_type":"album","id":"Artist - A","dir":"/music/A"}"#,
        ),
        (
            UpdateEvent::Updated {
                media_type: "album".to_string(),
                id: "Artist - A".to_string(),
                dir: PathBuf::from("/music/A"),
            },
            r#"{"event":"updated","media_type":"album","id":"Artist - A","dir":"/music/A"}"#,
        ),
        (
            UpdateEvent::Unchanged {
                media_type: "album".to_string(),
                id: "Artist - A".to_string(),
                dir: PathBuf::from("/music/A"),
            },
            r#"{"event":"unchanged","media_type":"album","id":"Artist - A","dir":"/music/A"}"#,
        ),
        (
            UpdateEvent::Removed {
                media_type: "album".to_string(),
                dir: PathBuf::from("/music/A"),
            },
            r#"{"event":"removed","media_type":"album","dir":"/music/A"}"#,
        ),
        (
            UpdateEvent::Failed {
                media_type: "album".to_string(),
                dir: Some(PathBuf::from("/music/A")),
                error: "bad hook".to_string(),
            },
            r#"{"event":"failed","media_type":"album","dir":"/music/A","error":"bad hook"}"#,
        ),
        (
            UpdateEvent::Failed {
                media_type: "-".to_string(),
                dir: None,
                error: "boom".to_string(),
            },
            r#"{"event":"failed","media_type":"-","dir":null,"error":"boom"}"#,
        ),
        (
            finished(1),
            r#"{"event":"finished","discovered":2,"added":1,"updated":1,"unchanged":0,"removed":0,"failed":1}"#,
        ),
    ];

    for (event, expected) in cases {
        let line = encode_line(&event);
        assert_eq!(line, expected);
        assert!(!line.contains('\n'), "a line must not carry a newline");
    }
}

// ---------------------------------------------------------- update scope ----

fn key(media_type: &str, dir: &str) -> EntityKey {
    EntityKey {
        media_type: media_type.to_string(),
        dir: PathBuf::from(dir),
    }
}

fn keys(entries: &[(&str, &str)]) -> BTreeSet<EntityKey> {
    entries.iter().map(|(media, dir)| key(media, dir)).collect()
}

/// One external file read by two entities keeps both owners; dropping one owner
/// leaves the other in place.
#[test]
fn external_index_keeps_every_owner_of_a_shared_file() {
    let shared_file = PathBuf::from("/media/genre.toml");
    let album_a = key("album", "/media/A");
    let album_b = key("album", "/media/B");
    let mut index = ExternalIndex::new();

    index_entity(&mut index, &album_a, std::slice::from_ref(&shared_file));
    index_entity(&mut index, &album_b, std::slice::from_ref(&shared_file));
    assert_eq!(
        index[&shared_file],
        keys(&[("album", "/media/A"), ("album", "/media/B")])
    );

    unindex_entity(&mut index, &album_a);
    assert_eq!(index[&shared_file], keys(&[("album", "/media/B")]));
}
