//! The typed event stream: rendering, serialization and the bounded per-client
//! queue. Plus the scope and external-index rules the pass builds on.

use std::collections::BTreeSet;
use std::path::PathBuf;

use datamile_cache::EntityKey;
use datamile_server::UpdateRequest;

use super::{StreamSink, UpdateEvent, UpdateSink, scope_for_request};
use crate::deps::{ExternalIndex, UpdateScope, index_entity, unindex_entity};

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

/// Every event renders as one readable line.
#[test]
fn events_render_as_one_line_each() {
    assert_eq!(
        UpdateEvent::Started {
            discovered: 3,
            dirty: 1
        }
        .to_string(),
        "Verifying 3 roots (1 dirty)..."
    );
    assert_eq!(added().to_string(), "Added album 'Artist - A' (/music/A)");
    assert_eq!(
        UpdateEvent::Removed {
            media_type: "album".to_string(),
            dir: PathBuf::from("/music/A")
        }
        .to_string(),
        "Removed album (/music/A)"
    );
    assert_eq!(
        UpdateEvent::Failed {
            media_type: "album".to_string(),
            dir: None,
            error: "bad state".to_string()
        }
        .to_string(),
        "Failed album: bad state"
    );
    assert!(
        finished(1)
            .to_string()
            .starts_with("Finished: 2 discovered")
    );
}

/// A client stream carries one JSON event per line and ends when its queue is
/// full, so a slow client is unregistered instead of blocking the pass.
#[tokio::test]
async fn stream_sink_unregisters_a_full_queue() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(1);
    let sink = StreamSink::new(tx);

    sink.event(&added());
    sink.event(&added());
    sink.event(&added());

    assert!(rx.recv().await.is_some(), "the first event fits");
    assert!(rx.recv().await.is_none(), "the stream ends after the drop");
}

/// Each event reaches the client as one JSON object on its own line.
#[tokio::test]
async fn stream_sink_sends_one_json_object_per_event() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(4);
    let sink = StreamSink::new(tx);

    sink.event(&added());

    let line = rx.recv().await.expect("one line");
    assert!(!line.contains('\n'), "a line must not wrap: {line}");
    let value: serde_json::Value = serde_json::from_str(&line).expect("json object");
    assert_eq!(value["event"], serde_json::json!("added"));
    assert_eq!(value["id"], serde_json::json!("Artist - A"));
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

fn all(media_type: Option<&str>) -> UpdateScope {
    UpdateScope::All {
        media_type: media_type.map(str::to_string),
    }
}

fn paths(media_type: Option<&str>, entries: &[&str]) -> UpdateScope {
    UpdateScope::Paths {
        paths: entries.iter().map(PathBuf::from).collect(),
        media_type: media_type.map(str::to_string),
    }
}

fn scoped(entries: &[(&str, &str)]) -> UpdateScope {
    UpdateScope::Entities(keys(entries))
}

/// Coalesced requests keep the narrowest scope covering both, and widen to a
/// full pass as soon as the two disagree on a media type or a path.
#[test]
fn update_scope_merge_follows_the_matrix() {
    let album = "album";
    let movie = "movie";
    let cases = [
        // An existing full pass absorbs everything.
        (all(None), all(None), all(None)),
        (all(None), all(Some(album)), all(None)),
        (all(None), paths(Some(album), &["/x"]), all(None)),
        (all(None), scoped(&[(album, "/x")]), all(None)),
        // An incoming full pass absorbs every existing scope.
        (all(Some(album)), all(None), all(None)),
        (paths(Some(album), &["/x"]), all(None), all(None)),
        (scoped(&[(album, "/x")]), all(None), all(None)),
        // Same media type stays narrow, a different one widens.
        (all(Some(album)), all(Some(album)), all(Some(album))),
        (all(Some(album)), all(Some(movie)), all(None)),
        (
            all(Some(album)),
            paths(Some(album), &["/x"]),
            all(Some(album)),
        ),
        (all(Some(album)), paths(Some(movie), &["/x"]), all(None)),
        (all(Some(album)), paths(None, &["/x"]), all(None)),
        (all(Some(album)), scoped(&[(album, "/x")]), all(Some(album))),
        (all(Some(album)), scoped(&[(movie, "/x")]), all(None)),
        (
            paths(Some(album), &["/x"]),
            all(Some(album)),
            all(Some(album)),
        ),
        (paths(Some(album), &["/x"]), all(Some(movie)), all(None)),
        (
            paths(Some(album), &["/x"]),
            paths(Some(album), &["/y"]),
            paths(Some(album), &["/x", "/y"]),
        ),
        (
            paths(Some(album), &["/x"]),
            paths(Some(movie), &["/y"]),
            all(None),
        ),
        (
            paths(Some(album), &["/x"]),
            scoped(&[(album, "/y")]),
            all(Some(album)),
        ),
        (
            paths(Some(album), &["/x"]),
            scoped(&[(movie, "/y")]),
            all(None),
        ),
        (scoped(&[(album, "/x")]), all(Some(album)), all(Some(album))),
        (scoped(&[(album, "/x")]), all(Some(movie)), all(None)),
        (
            scoped(&[(album, "/x")]),
            paths(Some(album), &["/y"]),
            all(Some(album)),
        ),
        (
            scoped(&[(album, "/x")]),
            paths(Some(movie), &["/y"]),
            all(None),
        ),
        (
            scoped(&[(album, "/x")]),
            scoped(&[(album, "/y")]),
            scoped(&[(album, "/x"), (album, "/y")]),
        ),
    ];

    for (existing, incoming, expected) in cases {
        let mut merged = existing.clone();
        merged.merge(incoming.clone());
        assert_eq!(merged, expected, "{existing:?} + {incoming:?}");
    }
}

/// Explicit entity keys win over the path, so forcing one entity never
/// recompiles its sibling media types in the same directory.
#[test]
fn request_entities_take_precedence_over_path_and_media_type() {
    let request = UpdateRequest {
        path: Some("/media/A".to_string()),
        media_type: Some("movie".to_string()),
        entities: vec![key("album", "/media/A")],
        force: true,
        jobs: None,
    };

    assert_eq!(
        scope_for_request(&request),
        scoped(&[("album", "/media/A")])
    );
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
