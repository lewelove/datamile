use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use datamile_lock::Step;
use datamile_logic::OwnerTarget;
use datamile_mpd::{MpdCurrent, MpdItem, MpdSample, PlayerState, SingleMode};
use serde_json::json;
use tempfile::TempDir;

use crate::session::{PlayerSession, SessionObject, SessionView, build_session};

fn sample(file: &str, state: PlayerState, elapsed: Option<f64>) -> MpdSample {
    MpdSample {
        state,
        volume: 80,
        repeat: false,
        random: false,
        single: SingleMode::Disabled,
        consume: false,
        crossfade: 0.0,
        elapsed,
        duration: Some(294.0),
        current: Some(MpdCurrent { position: 0, id: 7 }),
        items: vec![MpdItem {
            id: 7,
            position: 0,
            file: file.to_string(),
            duration: Some(294.0),
            tags: std::collections::BTreeMap::from([(
                "Title".to_string(),
                vec!["Xtal".to_string()],
            )]),
        }],
        sampled_at: Instant::now(),
    }
}

fn player(session: SessionObject) -> PlayerSession {
    match session {
        SessionObject::Player(player) => player,
        other => panic!("expected player session, got {other:?}"),
    }
}

fn on(base: &Path, sample: MpdSample) -> SessionView {
    SessionView::On {
        base: base.to_path_buf(),
        sample: Some(sample),
    }
}

fn base_with_file(relative: &str) -> (TempDir, PathBuf) {
    let base = TempDir::new().expect("base");
    let file = base.path().join(relative);
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, "audio").expect("file");
    (base, file)
}

fn owner(media: &str, id: &str, steps: Vec<Step>) -> OwnerTarget {
    OwnerTarget {
        media: media.to_string(),
        id: id.to_string(),
        steps,
    }
}

/// Off, On without a sample, and On with a sample build the three tagged
/// session cases.
///
/// This catches a builder that omits a lifecycle case or drops player fields.
#[test]
fn session_view_cases_build_the_three_session_shapes() {
    let owners = HashMap::new();
    assert_eq!(
        build_session(&SessionView::Off, &owners, Instant::now()).expect("off"),
        SessionObject::Disabled
    );
    assert_eq!(
        build_session(
            &SessionView::On {
                base: PathBuf::from("/music"),
                sample: None,
            },
            &owners,
            Instant::now()
        )
        .expect("unavailable"),
        SessionObject::Unavailable
    );

    let base = TempDir::new().expect("base");
    let file = base.path().join("Album/01 Xtal.flac");
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, "audio").expect("file");
    let built = player(
        build_session(
            &on(
                base.path(),
                sample("Album/01 Xtal.flac", PlayerState::Paused, Some(12.0)),
            ),
            &owners,
            Instant::now(),
        )
        .expect("player"),
    );

    assert_eq!(built.state, PlayerState::Paused);
    assert_eq!(built.volume, 80);
    assert_eq!(built.items[0].tags["Title"], ["Xtal"]);
    assert_eq!(built.elapsed, 12.0);
}

/// A local item inside the base canonicalizes its path and receives sorted
/// owners keyed by that canonical path.
///
/// This catches an unsorted owner list or a lookup on the uncanonicalized
/// path.
#[test]
fn local_items_get_canonical_paths_and_sorted_owners() {
    let (base, file) = base_with_file("Album/01 Xtal.flac");
    let canonical = file.canonicalize().expect("canonical file");
    let owners = HashMap::from([(
        canonical.clone(),
        vec![
            owner("cd", "z", vec![Step::Key("nodes".to_string())]),
            owner("album", "SAW 85-92", vec![Step::Index(1)]),
        ],
    )]);

    let built = player(
        build_session(
            &on(
                base.path(),
                sample("Album/01 Xtal.flac", PlayerState::Paused, Some(12.0)),
            ),
            &owners,
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(built.items[0].path, canonical.to_str().expect("utf8"));
    assert_eq!(built.items[0].owners.len(), 2);
    assert_eq!(built.items[0].owners[0].media, "album");
    assert_eq!(built.items[0].owners[1].media, "cd");
    assert_eq!(
        built.current,
        Some(crate::SessionCurrent { position: 0, id: 7 })
    );
    assert_eq!(built.items[0].owners[1].id, "z");
}

/// An indexed local path with no owners keeps the item and an empty owner
/// list.
///
/// This catches an item that is dropped or given a guessed owner.
#[test]
fn unindexed_path_keeps_the_item_with_empty_owners() {
    let base = TempDir::new().expect("base");
    let file = base.path().join("Album/01 Xtal.flac");
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, "audio").expect("file");

    let built = player(
        build_session(
            &on(
                base.path(),
                sample("Album/01 Xtal.flac", PlayerState::Paused, Some(12.0)),
            ),
            &HashMap::new(),
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(built.items.len(), 1);
    assert_eq!(
        built.items[0].path,
        file.canonicalize()
            .expect("canonical")
            .to_str()
            .expect("utf8")
    );
    assert_eq!(built.items[0].owners.len(), 0);
}

/// An absolute in-base path replaces the base before normalization instead of
/// being joined to it again.
///
/// This catches a join that doubles the base.
#[test]
fn absolute_in_base_path_replaces_the_base() {
    let base = TempDir::new().expect("base");
    let file = base.path().join("A/01.flac");
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, "audio").expect("file");
    let canonical = file.canonicalize().expect("canonical file");

    let built = player(
        build_session(
            &on(
                base.path(),
                sample(
                    canonical.to_str().expect("utf8"),
                    PlayerState::Paused,
                    Some(1.0),
                ),
            ),
            &HashMap::new(),
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(built.items[0].path, canonical.to_str().expect("utf8"));
}

/// A remote URL stays as reported and has no owners even when it looks like a
/// path under the base.
///
/// This catches a remote URL that is joined to the local base.
#[test]
fn remote_urls_stay_as_reported_without_owners() {
    let base = TempDir::new().expect("base");
    let built = player(
        build_session(
            &on(
                base.path(),
                sample(
                    "https://example.test/stream.flac",
                    PlayerState::Stopped,
                    None,
                ),
            ),
            &HashMap::new(),
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(built.items[0].path, "https://example.test/stream.flac");
    assert_eq!(built.items[0].owners.len(), 0);
    assert_eq!(built.elapsed, 0.0);
}

/// A symlink inside the base that resolves to another file inside the base
/// reports the canonical target path and its owners.
///
/// This catches a builder that keeps the symlink path for ownership lookup.
#[test]
fn in_base_symlink_uses_canonical_path_and_owners() {
    let base = TempDir::new().expect("base");
    let target = base.path().join("A/target.flac");
    fs::create_dir_all(target.parent().expect("parent")).expect("dir");
    fs::write(&target, "audio").expect("target");
    symlink(&target, base.path().join("link.flac")).expect("symlink");
    let canonical = target.canonicalize().expect("canonical");
    let owners =
        HashMap::from([(canonical.clone(), vec![owner("album", "a", Vec::new())])]);

    let built = player(
        build_session(
            &on(
                base.path(),
                sample("link.flac", PlayerState::Paused, Some(1.0)),
            ),
            &owners,
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(built.items[0].path, canonical.to_str().expect("utf8"));
    assert_eq!(built.items[0].owners.len(), 1);
}

/// A symlink inside the base that canonicalizes outside keeps the canonical
/// outside path and gets no owners.
///
/// This catches an escaped symlink that keeps the inside owner.
#[test]
fn symlink_escaping_the_base_keeps_canonical_path_without_owners() {
    let base = TempDir::new().expect("base");
    let outside = TempDir::new().expect("outside");
    let target = outside.path().join("target.flac");
    fs::write(&target, "audio").expect("target");
    symlink(&target, base.path().join("escape.flac")).expect("symlink");
    let canonical = target.canonicalize().expect("canonical");
    let owners =
        HashMap::from([(canonical.clone(), vec![owner("album", "a", Vec::new())])]);

    let built = player(
        build_session(
            &on(
                base.path(),
                sample("escape.flac", PlayerState::Paused, Some(1.0)),
            ),
            &owners,
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(built.items[0].path, canonical.to_str().expect("utf8"));
    assert_eq!(built.items[0].owners.len(), 0);
}

/// A path that normalizes outside the base skips canonicalization and keeps
/// its normalized path with no owners.
///
/// This catches an outside path that resolves a symlink or reads owners.
#[test]
fn outside_paths_skip_canonicalization_and_owners() {
    let root = TempDir::new().expect("root");
    let root_path = root.path().canonicalize().expect("canonical root");
    let base = root_path.join("base");
    let outside = root_path.join("outside");
    fs::create_dir_all(&base).expect("base dir");
    fs::create_dir_all(&outside).expect("outside dir");
    let target = outside.join("target.flac");
    fs::write(&target, "audio").expect("target");
    symlink(&target, outside.join("link.flac")).expect("link");
    let owners = HashMap::from([(
        target.canonicalize().expect("canonical target"),
        vec![owner("album", "a", Vec::new())],
    )]);

    let built = player(
        build_session(
            &on(
                &base,
                sample("../outside/link.flac", PlayerState::Paused, Some(1.0)),
            ),
            &owners,
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(
        built.items[0].path,
        outside.join("link.flac").to_str().expect("utf8")
    );
    assert_ne!(
        built.items[0].path,
        target
            .canonicalize()
            .expect("canonical target")
            .to_str()
            .expect("utf8")
    );
    assert_eq!(built.items[0].owners.len(), 0);
}

/// A path inside the base whose target is missing keeps the normalized path
/// and gets no owners.
///
/// This catches failed canonicalization that drops the queue item.
#[test]
fn failed_canonicalization_keeps_the_normalized_path() {
    let base = TempDir::new().expect("base");
    let canonical_base = base.path().canonicalize().expect("canonical base");
    let expected = canonical_base.join("gone.flac");

    let built = player(
        build_session(
            &on(
                &canonical_base,
                sample("missing/../gone.flac", PlayerState::Paused, Some(1.0)),
            ),
            &HashMap::new(),
            Instant::now(),
        )
        .expect("session"),
    );

    assert_eq!(built.items[0].path, expected.to_str().expect("utf8"));
    assert_eq!(built.items[0].owners.len(), 0);
}

/// A canonical path that is not valid UTF-8 fails the build naming that path.
///
/// This catches a lossy path conversion or a dropped queue item.
#[test]
fn invalid_utf8_canonical_path_fails_naming_the_path() {
    let base = TempDir::new().expect("base");
    let bad_name = OsString::from_vec(b"bad\xff.flac".to_vec());
    let target = base.path().join(&bad_name);
    fs::write(&target, "audio").expect("target");
    symlink(&target, base.path().join("link.flac")).expect("symlink");
    let canonical = target.canonicalize().expect("canonical target");

    let error = build_session(
        &on(
            base.path(),
            sample("link.flac", PlayerState::Paused, Some(1.0)),
        ),
        &HashMap::new(),
        Instant::now(),
    )
    .expect_err("non-UTF-8 path must fail");

    assert!(
        error.to_string().contains(&canonical.display().to_string()),
        "{error}"
    );
}

/// Playing elapsed adds the time since the sample and caps at a positive
/// duration; paused keeps the sample and stopped is zero.
///
/// This catches a frame that freezes elapsed or overruns the track end.
#[test]
fn elapsed_follows_the_player_state() {
    let base = TempDir::new().expect("base");
    let mut playing = sample("missing.flac", PlayerState::Playing, Some(10.0));
    playing.duration = Some(12.0);
    playing.sampled_at = Instant::now();
    let built = player(
        build_session(
            &on(base.path(), playing.clone()),
            &HashMap::new(),
            playing.sampled_at + Duration::from_secs(5),
        )
        .expect("session"),
    );
    assert!((built.elapsed - 12.0).abs() < 1e-6);

    let paused = player(
        build_session(
            &on(
                base.path(),
                sample("missing.flac", PlayerState::Paused, Some(7.5)),
            ),
            &HashMap::new(),
            Instant::now(),
        )
        .expect("session"),
    );
    assert_eq!(paused.elapsed, 7.5);

    let stopped = player(
        build_session(
            &on(
                base.path(),
                sample("missing.flac", PlayerState::Stopped, None),
            ),
            &HashMap::new(),
            Instant::now(),
        )
        .expect("session"),
    );
    assert_eq!(stopped.elapsed, 0.0);
}

/// An absolute local path that contains `://` follows the local path rules.
///
/// This catches remote detection that treats an absolute path with a slash
/// before `://` as a URL.
#[test]
fn absolute_local_path_with_double_colon_keeps_its_owners() {
    let (base, file) = base_with_file("a:/b.flac");
    let canonical = file.canonicalize().expect("canonical file");
    let owners =
        HashMap::from([(canonical.clone(), vec![owner("album", "A", Vec::new())])]);
    let absolute = format!("{}/a://b.flac", base.path().display());
    let built = player(
        build_session(
            &on(
                base.path(),
                sample(&absolute, PlayerState::Paused, Some(1.0)),
            ),
            &owners,
            Instant::now(),
        )
        .expect("local session"),
    );

    assert_eq!(
        built.items[0].path,
        canonical.to_str().expect("canonical utf8")
    );
    assert_eq!(built.items[0].owners.len(), 1);
}

/// Lifecycle session objects serialize only their state tag.
///
/// This catches extra player fields or a null session value on lifecycle
/// states.
#[test]
fn lifecycle_sessions_serialize_state_only() {
    assert_eq!(
        serde_json::to_value(SessionObject::Disabled).expect("disabled json"),
        json!({ "state": "disabled" })
    );
    assert_eq!(
        serde_json::to_value(SessionObject::Unavailable).expect("unavailable json"),
        json!({ "state": "unavailable" })
    );
}

/// Player session objects keep the full player fields and state tag.
///
/// This catches a missing value or a shifted field after tagging the session.
#[test]
fn player_session_serializes_the_full_object() {
    let base = TempDir::new().expect("base");
    let session = build_session(
        &on(
            base.path(),
            sample("missing.flac", PlayerState::Playing, Some(10.0)),
        ),
        &HashMap::new(),
        Instant::now(),
    )
    .expect("session");
    let value = serde_json::to_value(session).expect("session json");

    assert_eq!(value["state"], json!("playing"));
    assert_eq!(value["volume"], json!(80));
    assert_eq!(value["items"][0]["tags"]["Title"], json!(["Xtal"]));
}

/// Equal session content outside elapsed compares equal, while a changed
/// owner list compares different.
///
/// This catches a comparison that fires on elapsed or ignores owners.
#[test]
fn session_comparison_ignores_elapsed_and_detects_owner_changes() {
    let base = TempDir::new().expect("base");
    let file = base.path().join("A/01.flac");
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, "audio").expect("file");
    let canonical = file.canonicalize().expect("canonical");
    let owned_map =
        HashMap::from([(canonical, vec![owner("album", "SAW 85-92", Vec::new())])]);
    let view = on(
        base.path(),
        sample("A/01.flac", PlayerState::Playing, Some(10.0)),
    );
    let owned = build_session(&view, &owned_map, Instant::now()).expect("owned session");
    let unowned =
        build_session(&view, &HashMap::new(), Instant::now()).expect("unowned session");
    let mut first_player = player(owned.clone());
    first_player.elapsed = 99.0;
    let second = SessionObject::Player(first_player);

    assert!(owned.same_content_except_elapsed(&second));
    assert!(!owned.same_content_except_elapsed(&unowned));
}
