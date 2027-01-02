//! Discogs track artist parsing errors.

use std::collections::BTreeMap;

use serde_json::json;

use super::{fill_discogs_album, parse_track_artist};
use crate::models::AlbumData;

/// A malformed track artists value fails instead of dropping the artist.
///
/// The failure this catches is a parse error that is swallowed and writes an
/// album with guessed artist data.
#[test]
fn bad_track_artists_payload_returns_an_error() {
    let mut extra = BTreeMap::new();
    extra.insert("artists".to_string(), json!("not-a-list"));

    let error =
        parse_track_artist(&extra).expect_err("a malformed artists payload must fail");

    assert!(
        error.to_string().contains("Discogs track artists"),
        "{error}"
    );
}

fn track(position: Option<&str>, title: &str) -> discogs_rs::Track {
    discogs_rs::Track {
        duration: None,
        position: position.map(str::to_string),
        title: title.to_string(),
        track_type: None,
        extraartists: None,
        extra: BTreeMap::new(),
    }
}

/// Master and release fill paths share one album and track fill.
///
/// The failure this catches is one Discogs page type that drops or changes a
/// shared album or track field.
#[test]
fn shared_fill_writes_album_and_track_fields() {
    let mut data = AlbumData::default();
    let artist = discogs_rs::ArtistCredit {
        anv: None,
        id: 1,
        join: None,
        name: "Nirvana (2)".to_string(),
        resource_url: String::new(),
        role: None,
        tracks: None,
        extra: BTreeMap::new(),
    };

    fill_discogs_album(
        &mut data,
        "Nevermind".to_string(),
        "1991".to_string(),
        Some(vec![artist]),
        Some(vec![
            track(Some("1"), "First"),
            track(Some("2"), "Second"),
            track(None, "Skipped"),
        ]),
    )
    .expect("fill album");

    assert_eq!(data.album, "Nevermind");
    assert_eq!(data.date, "1991");
    assert_eq!(data.albumartist, "Nirvana");
    assert_eq!(data.tracks.len(), 2);
    assert_eq!(
        (
            data.tracks[0].discnumber,
            data.tracks[0].tracknumber,
            data.tracks[0].title.as_str(),
            data.tracks[0].artist.as_deref()
        ),
        (1, 1, "First", None)
    );
    assert_eq!(
        (data.tracks[1].tracknumber, data.tracks[1].title.as_str()),
        (2, "Second")
    );
}

/// Missing Discogs tracklist and artists keep the existing fields.
///
/// The failure this catches is a fill that invents an artist or track list.
#[test]
fn shared_fill_keeps_missing_fields() {
    let mut data = AlbumData {
        albumartist: "Existing".to_string(),
        ..AlbumData::default()
    };

    fill_discogs_album(&mut data, "Album".to_string(), String::new(), None, None)
        .expect("fill album");

    assert_eq!(data.albumartist, "Existing");
    assert!(data.tracks.is_empty());
}

/// An absent or empty artists value keeps the track artist empty.
#[test]
fn absent_track_artists_stays_empty() {
    let extra = BTreeMap::new();
    assert_eq!(parse_track_artist(&extra).expect("absent artists"), None);

    let mut empty_artists = BTreeMap::new();
    empty_artists.insert("artists".to_string(), json!([]));
    assert_eq!(
        parse_track_artist(&empty_artists).expect("empty artists"),
        None
    );
}
