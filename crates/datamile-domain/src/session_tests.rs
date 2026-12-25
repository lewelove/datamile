use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use datamile_lock::Step;
use datamile_logic::OwnerTarget;
use datamile_mpd::{MpdCurrent, MpdItem, MpdSample, PlayerState, SingleMode};

use crate::session::build_session;

fn sample(state: PlayerState, elapsed: Option<f64>, duration: Option<f64>) -> MpdSample {
    MpdSample {
        state,
        volume: 80,
        repeat: false,
        random: false,
        single: SingleMode::Disabled,
        consume: false,
        crossfade: 0.0,
        elapsed,
        duration,
        current: Some(MpdCurrent { position: 0, id: 7 }),
        items: vec![MpdItem {
            id: 7,
            position: 0,
            file: "Album/01 Xtal.flac".to_string(),
            duration: Some(294.0),
            tags: std::collections::BTreeMap::from([(
                "Title".to_string(),
                vec!["Xtal".to_string()],
            )]),
        }],
        sampled_at: Instant::now(),
    }
}

/// A local MPD file joins `music_directory`, gets an absolute path, and finds
/// its sorted owners in the index.
/// This catches a path that stays relative or an owner lookup on the wrong key.
#[test]
fn owns_local_paths_and_translates_them_to_absolute_paths() {
    let sample = sample(PlayerState::Paused, Some(12.0), Some(294.0));
    let base = Path::new("/music");
    let owners = HashMap::from([(
        PathBuf::from("/music/Album/01 Xtal.flac"),
        vec![OwnerTarget {
            media: "album".to_string(),
            id: "SAW 85-92".to_string(),
            steps: vec![
                Step::Key("nodes".to_string()),
                Step::Key("track".to_string()),
                Step::Index(1),
            ],
        }],
    )]);

    let session = build_session(&sample, base, Instant::now(), &owners).expect("session");

    assert_eq!(session.items[0].path, "/music/Album/01 Xtal.flac");
    assert_eq!(session.items[0].owners.len(), 1);
    assert_eq!(session.items[0].tags["Title"], ["Xtal"]);
    assert_eq!(session.current, Some(datamile_domain_current(0, 7)));
    assert_eq!(session.elapsed, 12.0);
}

fn datamile_domain_current(position: usize, id: u64) -> crate::SessionCurrent {
    crate::SessionCurrent { position, id }
}

/// Playing elapsed adds the time since the sample and caps at a positive
/// duration.
/// This catches a frame that freezes elapsed or overruns the track end.
#[test]
fn elapsed_playing_adds_since_sample_and_caps_at_duration() {
    let mut sample = sample(PlayerState::Playing, Some(10.0), Some(12.0));
    sample.sampled_at = Instant::now();
    let session = build_session(
        &sample,
        Path::new("/music"),
        sample.sampled_at + Duration::from_secs(5),
        &HashMap::new(),
    )
    .expect("session");

    assert!((session.elapsed - 12.0).abs() < 1e-6);
}

/// Stopped elapsed is zero, a remote URL stays as MPD sent it, and an absent
/// sample elapsed starts at zero.
/// This catches a stopped player showing the old time or a URL joined to disk.
#[test]
fn stopped_elapsed_is_zero_and_remote_urls_have_no_owners() {
    let mut sample = sample(PlayerState::Stopped, None, Some(100.0));
    sample.items[0].file = "https://example.test/stream".to_string();
    let session = build_session(
        &sample,
        Path::new("/music"),
        Instant::now(),
        &HashMap::new(),
    )
    .expect("session");

    assert_eq!(session.elapsed, 0.0);
    assert_eq!(session.items[0].path, "https://example.test/stream");
    assert_eq!(session.items[0].owners.len(), 0);
}

/// Paused elapsed keeps the sampled value, duration misses stay null, and the
/// current pointer stays null when MPD has no current item.
/// This catches paused drift and guessed zero durations.
#[test]
fn paused_elapsed_and_nullable_fields_keep_the_sample() {
    let mut sample = sample(PlayerState::Paused, Some(7.5), None);
    sample.current = None;
    sample.items[0].duration = None;
    let session = build_session(
        &sample,
        Path::new("/music"),
        Instant::now(),
        &HashMap::new(),
    )
    .expect("session");

    assert_eq!(session.elapsed, 7.5);
    assert_eq!(session.duration, None);
    assert_eq!(session.items[0].duration, None);
    assert_eq!(session.current, None);
}

/// An absolute local path that contains `://` is not a remote URL.
/// This catches remote detection that skips the directory check for such paths.
#[test]
fn remote_url_check_requires_a_uri_scheme() {
    assert!(crate::session::is_remote_url("https://example.test/a.flac"));
    assert!(!crate::session::is_remote_url("/music/a://b.flac"));
    assert!(!crate::session::is_remote_url("Album/01.flac"));
}

/// Two sessions with equal item owner lists compare equal even when player
/// fields and elapsed time differ. This catches an owner comparison that
/// includes fields an index publish cannot change.
#[test]
fn session_owner_comparison_ignores_player_fields_and_elapsed() {
    let sample = sample(PlayerState::Playing, Some(10.0), Some(294.0));
    let owners = HashMap::from([(
        PathBuf::from("/music/Album/01 Xtal.flac"),
        vec![OwnerTarget {
            media: "album".to_string(),
            id: "SAW 85-92".to_string(),
            steps: vec![Step::Key("nodes".to_string())],
        }],
    )]);
    let first = build_session(&sample, Path::new("/music"), Instant::now(), &owners)
        .expect("first session");
    let mut second = first.clone();
    second.state = PlayerState::Paused;
    second.volume = 10;
    second.elapsed = 99.0;
    second.current = None;

    assert!(first.same_item_owners(&second));
}

/// A changed owner list on one queue item compares different. This catches a
/// comparison that looks only at the item count or the first item's owners.
#[test]
fn session_owner_comparison_detects_a_changed_owner_list() {
    let sample = sample(PlayerState::Paused, Some(12.0), Some(294.0));
    let owners = HashMap::from([(
        PathBuf::from("/music/Album/01 Xtal.flac"),
        vec![OwnerTarget {
            media: "album".to_string(),
            id: "SAW 85-92".to_string(),
            steps: Vec::new(),
        }],
    )]);
    let owned = build_session(&sample, Path::new("/music"), Instant::now(), &owners)
        .expect("owned session");
    let unowned = build_session(
        &sample,
        Path::new("/music"),
        Instant::now(),
        &HashMap::new(),
    )
    .expect("unowned session");

    assert!(!owned.same_item_owners(&unowned));
}
