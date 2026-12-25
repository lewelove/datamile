//! The typed event stream: rendering and serialization. Plus the scope and
//! external-index rules the pass builds on.

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

use datamile_lock::EntityKey;

use super::UpdateEvent;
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

fn all() -> UpdateScope {
    UpdateScope::All
}

fn removal(entries: &[&str]) -> UpdateScope {
    UpdateScope::Removal {
        paths: entries.iter().map(PathBuf::from).collect(),
    }
}

fn scoped(entries: &[(&str, &str)]) -> UpdateScope {
    UpdateScope::Entities(keys(entries))
}

/// Coalesced requests keep the narrowest scope covering both, and mix the
/// incompatible shapes into a full pass.
#[test]
fn update_scope_merge_follows_the_matrix() {
    let album = "album";
    let movie = "movie";
    let cases = [
        (all(), all(), all()),
        (all(), removal(&["/x"]), all()),
        (all(), scoped(&[(album, "/x")]), all()),
        (removal(&["/x"]), all(), all()),
        (scoped(&[(album, "/x")]), all(), all()),
        (
            removal(&["/x"]),
            removal(&["/y"]),
            UpdateScope::Removal {
                paths: HashSet::from([PathBuf::from("/x"), PathBuf::from("/y")]),
            },
        ),
        (
            scoped(&[(album, "/x")]),
            scoped(&[(movie, "/y")]),
            scoped(&[(album, "/x"), (movie, "/y")]),
        ),
        (removal(&["/x"]), scoped(&[(album, "/y")]), all()),
        (scoped(&[(album, "/y")]), removal(&["/x"]), all()),
    ];

    for (existing, incoming, expected) in cases {
        let mut merged = existing.clone();
        merged.merge(incoming.clone());
        assert_eq!(merged, expected, "{existing:?} + {incoming:?}");
    }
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
