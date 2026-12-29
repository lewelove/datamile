//! Incremental update passes through `run_local`, the same entrypoint the CLI
//! uses: dirty detection, state files, removals, failures and force mode.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use datamile_domain::{ForceMode, MediaEngine, PassResult, UpdateEvent};
use datamile_tests::{TestEnv, media};
use serde_json::json;

/// Collects every event a pass emits, for membership and count assertions.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<UpdateEvent>>,
}

impl Recorder {
    fn event(&self, event: &UpdateEvent) {
        self.events.lock().expect("events").push(event.clone());
    }
}

/// The standard album schema from the `album_basic` fixture.
fn fixture() -> Result<TestEnv> {
    TestEnv::new("album_basic")
}

/// One pass through the CLI's own path, which is what emits `Finished`.
fn local_pass(
    engine: &MediaEngine,
    force: ForceMode,
) -> Result<(PassResult, Vec<UpdateEvent>)> {
    let recorder = Recorder::default();
    let result =
        datamile_domain::update::run_local(&engine.shared(), force, None, &|event| {
            recorder.event(event);
        })?;
    Ok((result, recorder.events.into_inner().expect("events")))
}

fn event_count(events: &[UpdateEvent], matches: impl Fn(&UpdateEvent) -> bool) -> usize {
    events.iter().filter(|event| matches(event)).count()
}

/// Restores a directory's permissions when it drops, even after a panic, so
/// `TempDir` cleanup never fails on a read-only directory.
struct RestorePermissions {
    dir: PathBuf,
}

impl RestorePermissions {
    fn deny(dir: PathBuf) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500))?;
        Ok(Self { dir })
    }
}

impl Drop for RestorePermissions {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        // Cleanup only: the test already passed or failed for its own reason.
        let _ =
            std::fs::set_permissions(&self.dir, std::fs::Permissions::from_mode(0o700));
    }
}

/// One state file per media root, and a pass emits `Started` first and
/// `Finished` last with counts that match the events in between.
#[test]
fn pass_emits_a_started_and_a_finished_event() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;

    let (result, events) = local_pass(&engine, ForceMode::Force)?;

    assert!(matches!(events.first(), Some(UpdateEvent::Started { .. })));
    assert!(matches!(events.last(), Some(UpdateEvent::Finished { .. })));
    assert_eq!(result.discovered, 1);
    assert_eq!(result.added, 1);
    assert_eq!(
        event_count(&events, |event| matches!(event, UpdateEvent::Added { .. })),
        1
    );

    assert!(
        env.path("library/A/album.lock.json").exists(),
        "the first pass writes the lock"
    );

    let file = env.state_file("album")?;
    assert!(file.exists(), "one state file per media root");
    let states = datamile_domain::load_state(&file)?;
    assert!(states.contains_key(&env.library().join("A").canonicalize()?));

    Ok(())
}

/// A clean pass counts every verified root as unchanged, so the Finished counts
/// add up to `discovered` instead of all reading zero.
#[test]
fn clean_pass_counts_unchanged_roots() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;

    assert_eq!(result.discovered, 2);
    assert_eq!(
        result.unchanged, 2,
        "clean roots are unchanged, not missing"
    );

    let finished = events.last().expect("last event");
    let UpdateEvent::Finished {
        discovered,
        added,
        updated,
        unchanged,
        removed,
        failed,
    } = finished
    else {
        panic!("the last event must be Finished, got {finished:?}");
    };
    assert_eq!(*discovered, 2);
    assert_eq!(*unchanged, 2);
    assert_eq!(
        added + updated + unchanged + removed + failed,
        *discovered,
        "every discovered root is accounted for"
    );

    Ok(())
}

/// A root that reads a file outside itself is clean on the second pass: the
/// external entry lives in the same map as the walked files.
#[test]
fn external_file_is_clean_on_the_second_pass() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;

    let (_, first) = local_pass(&engine, ForceMode::Force)?;
    assert_eq!(
        event_count(&first, |event| matches!(event, UpdateEvent::Added { .. })),
        1
    );

    let (result, second) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.failed, 0);
    assert_eq!(
        event_count(&second, |event| matches!(
            event,
            UpdateEvent::Unchanged { .. }
        )),
        1,
        "a clean root still emits its outcome"
    );
    assert!(matches!(second.first(), Some(UpdateEvent::Started { .. })));
    assert!(matches!(second.last(), Some(UpdateEvent::Finished { .. })));

    Ok(())
}

/// Editing the external file recompiles its root exactly once.
#[test]
fn external_file_change_recompiles_exactly_once() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    env.write("external/genre.toml", "genre = \"Jazz\"\n")?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.updated, 1);
    assert_eq!(
        event_count(&events, |event| matches!(
            event,
            UpdateEvent::Updated { .. }
        )),
        1
    );

    let (result, _) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.updated, 0, "a second pass must not recompile");

    Ok(())
}

/// A removed root entity loses its state entry, is reported after the diff, and
/// keeps its lock.
#[test]
fn removed_root_loses_its_entry_and_keeps_its_lock() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    env.remove("library/A/album.toml")?;

    // A reload is what the daemon does before a pass, and it is what drops the
    // vanished root from discovery.
    let engine = media::media_engine(&env)?;
    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.removed, 1);

    let removed = events
        .iter()
        .position(|event| matches!(event, UpdateEvent::Removed { .. }))
        .expect("Removed");
    let finished = events
        .iter()
        .position(|event| matches!(event, UpdateEvent::Finished { .. }))
        .expect("Finished");
    assert!(removed < finished, "Removed comes before Finished");

    assert!(
        env.path("library/A/album.lock.json").exists(),
        "locks are never deleted"
    );

    let states = datamile_domain::load_state(&env.state_file("album")?)?;
    assert!(states.is_empty(), "the entry is dropped");

    Ok(())
}

/// A root that comes back has a lock but no state entry, so it is `Added` and
/// its lock bytes are not rewritten.
#[test]
fn returning_root_is_added_and_its_lock_is_not_rewritten() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let lock = env.path("library/A/album.lock.json");
    let before = std::fs::read(&lock)?;
    let touched = std::fs::metadata(&lock)?.modified()?;

    std::fs::remove_file(env.state_file("album")?)?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.added, 1);
    assert_eq!(
        event_count(&events, |event| matches!(event, UpdateEvent::Added { .. })),
        1
    );
    assert_eq!(std::fs::read(&lock)?, before);
    assert_eq!(std::fs::metadata(&lock)?.modified()?, touched);

    Ok(())
}

/// A shared directory with one album root and one book root.
fn shared_type_fixture() -> Result<TestEnv> {
    let env = TestEnv::new("multi_type")?;
    env.write(
        "library/A/album.toml",
        "album = \"Album A\"\nalbumartist = \"Artist\"\n",
    )?;
    env.write("library/A/book.toml", "title = \"Book A\"\n")?;
    Ok(env)
}

/// A full pass covers every root, including two Media types in one directory.
///
/// The failure this catches is a pass that compiles only one Media type in a
/// shared directory.
#[test]
fn full_pass_covers_every_type_in_a_shared_directory() -> Result<()> {
    let env = shared_type_fixture()?;
    env.write(
        "library/A/album.toml",
        "album = \"Album A2\"\nalbumartist = \"Artist\"\n",
    )?;
    env.write("library/A/book.toml", "title = \"Book A2\"\n")?;
    let engine = media::media_engine(&env)?;

    let (result, events) = local_pass(&engine, ForceMode::Force)?;

    assert_eq!(result.discovered, 2);
    assert_eq!(result.added, 2);
    assert_eq!(
        event_count(&events, |event| matches!(event, UpdateEvent::Added { .. })),
        2
    );
    assert_eq!(
        env.read_lock("A", "album")?["album"]["id"],
        json!("Artist - Album A2")
    );
    assert_eq!(env.read_lock("A", "book")?["book"]["id"], json!("Book A2"));
    Ok(())
}

/// A pass reports removals of every Media type and keeps clean siblings in a
/// shared directory unchanged.
///
/// The failure this catches is a pass that drops the other Media type's
/// removal or recompiles a clean sibling.
#[test]
fn pass_reports_removals_of_every_media_type() -> Result<()> {
    let env = shared_type_fixture()?;
    env.write("library/B/book.toml", "title = \"Book B\"\n")?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    env.remove("library/B")?;
    let engine = media::media_engine(&env)?;
    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;

    assert_eq!(result.removed, 1);
    assert_eq!(result.unchanged, 2);
    assert!(events.iter().any(|event| matches!(
        event,
        UpdateEvent::Removed { media_type, .. } if media_type == "book"
    )));
    Ok(())
}

/// A compile failure is reported, counted, and leaves the state entry as it was.
#[test]
fn failed_compile_keeps_the_state_entry() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let file = env.state_file("album")?;
    let before = std::fs::read(&file)?;

    env.write("library/A/album.toml", "this is not toml [[[")?;
    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;

    assert_eq!(result.failed, 1);
    assert_eq!(
        event_count(&events, |event| matches!(event, UpdateEvent::Failed { .. })),
        1
    );
    let expected_dir = env.library().join("A").canonicalize()?;
    assert!(events.iter().any(|event| matches!(
        event,
        UpdateEvent::Failed {
            media_type,
            dir: Some(dir),
            ..
        } if media_type == "album" && dir == &expected_dir
    )));
    assert_eq!(std::fs::read(&file)?, before);

    Ok(())
}

/// The pass records the lock stat of every compiled root, so a deleted or
/// hand-edited lock recompiles the entity even with unchanged sources.
#[test]
fn lock_stat_is_recorded_and_a_missing_lock_recompiles() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let file = env.state_file("album")?;
    let key = env.library().join("A").canonicalize()?;
    let entry = datamile_domain::load_state(&file)?
        .remove(&key)
        .expect("entry");
    assert!(entry.lock_stat.is_some(), "the lock stat is recorded");
    assert!(
        !entry.files.keys().any(|path| path.ends_with(".lock.json")),
        "a lock never enters the file map"
    );

    std::fs::remove_file(env.path("library/A/album.lock.json"))?;

    let (result, _) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.updated, 1, "a missing lock makes the entity dirty");
    assert!(
        env.path("library/A/album.lock.json").exists(),
        "the pass rewrote the lock"
    );

    let (result, _) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.updated, 0, "the rewritten lock is clean");
    assert_eq!(result.unchanged, 1);

    Ok(())
}

/// A dirty root that compiles to identical bytes still refreshes `lock_stat`,
/// so the next pass is clean instead of recompiling forever.
#[test]
fn recompile_to_identical_bytes_refreshes_the_lock_stat() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    // A stale stat, as if the lock had been rewritten with the same bytes.
    let path = env.state_file("album")?;
    let mut states = datamile_domain::load_state(&path)?;
    let key = env.library().join("A").canonicalize()?;
    states.get_mut(&key).expect("entry").lock_stat =
        Some(datamile_domain::FileStat::default());
    datamile_domain::save_state(&states, &path)?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.failed, 0);
    assert_eq!(
        event_count(&events, |event| matches!(
            event,
            UpdateEvent::Updated { .. }
        )),
        0,
        "identical bytes are not an update"
    );

    let (result, _) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(
        result.unchanged, 1,
        "the refreshed stat makes the root clean"
    );
    assert_eq!(result.updated, 0);

    Ok(())
}

/// A read-only entity dir fails only that entity, names the path, and keeps its
/// previous state entry so the next pass retries it.
#[test]
fn read_only_entity_fails_alone_and_keeps_its_state_entry() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let state_file = env.state_file("album")?;
    let before = datamile_domain::load_state(&state_file)?;

    for name in ["A", "B"] {
        env.write(
            &format!("library/{name}/album.toml"),
            &format!("album = \"{name}\"\nalbumartist = \"Changed\"\n"),
        )?;
    }
    let _restore = RestorePermissions::deny(env.library().join("A"))?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;

    assert_eq!(result.failed, 1);
    assert_eq!(result.updated, 1, "the sibling still recompiles");

    let message = events
        .iter()
        .find_map(|event| match event {
            UpdateEvent::Failed { dir, error, .. } => (dir.as_deref()
                == Some(env.library().join("A").as_path()))
            .then(|| error.clone()),
            _ => None,
        })
        .expect("the read-only entity failed");
    assert!(message.contains("read-only path"), "unexpected: {message}");

    let after = datamile_domain::load_state(&state_file)?;
    let key = env.library().join("A").canonicalize()?;
    assert_eq!(
        after.get(&key),
        before.get(&key),
        "a failed entity keeps its previous entry"
    );

    Ok(())
}

/// A corrupt state file is a failure without a dir; the pass still finishes.
#[test]
fn corrupt_state_file_fails_without_a_dir() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let file = env.state_file("album")?;
    std::fs::write(&file, "not json")?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;

    assert_eq!(result.failed, 1);
    let failed = events
        .iter()
        .find_map(|event| match event {
            UpdateEvent::Failed { dir, .. } => Some(dir),
            _ => None,
        })
        .expect("Failed");
    assert!(failed.is_none(), "a media root failure carries no dir");
    assert!(matches!(events.last(), Some(UpdateEvent::Finished { .. })));

    Ok(())
}

/// A config edit no longer stages a rebuild. `--force` is the only way to
/// recompile hooks, so a preserve pass leaves the old lock in place.
#[test]
fn config_change_requires_force_to_recompile() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    // A hook edit that the old lock does not contain.
    let mut init = std::fs::read_to_string(env.config_path())?;
    init.push_str("\nalbum.tag(\"extra\", function(_ctx) return \"x\" end)\n");
    env.write_config(&init)?;

    local_pass(&engine, ForceMode::Preserve)?;

    let lock = env.read_lock("B", "album")?;
    assert!(
        lock["album"]["tags"].get("extra").is_none(),
        "a config change alone must not recompile"
    );

    local_pass(&engine, ForceMode::Force)?;

    let lock = env.read_lock("B", "album")?;
    assert_eq!(
        lock["album"]["tags"]["extra"],
        json!("x"),
        "a force pass rebuilds with the new hooks"
    );

    Ok(())
}

/// A removal whose state write fails is reported `Failed`, never `Removed`: the
/// entry is still there, so the next pass must report the removal again.
#[test]
fn failed_state_removal_is_not_reported_as_removed() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let state_dir = env.state_file("album")?;
    let state_dir = state_dir.parent().expect("parent").to_path_buf();
    env.remove("library/B")?;

    // Reload so B is no longer a discovered root.
    let engine = media::media_engine(&env)?;
    let _restore = RestorePermissions::deny(state_dir)?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;

    assert_eq!(result.failed, 1);
    assert_eq!(result.removed, 0);
    assert_eq!(
        event_count(&events, |event| matches!(event, UpdateEvent::Failed { .. })),
        1
    );
    assert_eq!(
        event_count(&events, |event| matches!(
            event,
            UpdateEvent::Removed { .. }
        )),
        0
    );

    Ok(())
}

/// A config with two media roots, each on its own `init` directory.
fn two_type_dsl(albums: &Path, shows: &Path, cache: &Path) -> String {
    format!(
        r#"
d.config({{
    storage = {{ cache = "{cache}" }},
    mpd = {{ enabled = false }},
}})

local track = d.node("track", {{
    select = function(ctx)
        return d.fs.files(ctx.path, {{ ext = "flac", paths_only = true }})
    end,
}})
track.tag("title", function(ctx) return ctx.location.path end)

local album = d.media("album", {{
    init = "{albums}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.album end,
    nodes = {{ "track" }},
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)

local episode = d.node("episode", {{
    select = function(ctx)
        return d.fs.files(ctx.path, {{ ext = "mkv", paths_only = true }})
    end,
}})
episode.tag("title", function(ctx) return ctx.location.path end)

local show = d.media("show", {{
    init = "{shows}",
    select = function(dir) return d.fs.roots(dir, "show.toml") end,
    id = function(ctx) return ctx.tags.show end,
    nodes = {{ "episode" }},
}})
show.tag("show", function(ctx)
    return d.fs.read_toml(ctx.path .. "/show.toml").show
end)
"#,
        cache = cache.display(),
        albums = albums.display(),
        shows = shows.display(),
    )
}

/// Each media root owns its own state file, so a change under one `init` does
/// not invalidate the other.
#[test]
fn media_roots_with_different_inits_do_not_invalidate_each_other() -> Result<()> {
    let env = TestEnv::blank()?;
    let albums = env.path("albums");
    let shows = env.path("shows");
    std::fs::create_dir_all(&albums)?;
    std::fs::create_dir_all(&shows)?;
    env.write_config(&two_type_dsl(&albums, &shows, env.cache()))?;

    env.write(
        "albums/A/album.toml",
        "album = \"A\"\nalbumartist = \"Artist\"\n",
    )?;
    env.write("albums/A/01.flac", "audio")?;
    env.write("shows/S/show.toml", "show = \"S\"\n")?;
    env.write("shows/S/E01.mkv", "video")?;

    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let album_state = env.state_file("album")?;
    let show_state = env.state_file("show")?;
    assert!(album_state.exists(), "one state file per media root");
    assert!(show_state.exists());
    assert_ne!(album_state, show_state);

    env.write("albums/A/01.flac", "changed audio")?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.updated, 1, "only the album root recompiles");
    assert_eq!(
        event_count(&events, |event| {
            matches!(
                event,
                UpdateEvent::Added { media_type, .. }
                    | UpdateEvent::Updated { media_type, .. }
                    | UpdateEvent::Unchanged { media_type, .. }
                    if media_type == "show"
            )
        }),
        1,
        "the show root is clean, so it emits one unchanged outcome"
    );

    Ok(())
}

fn root_outcome_dirs(events: &[UpdateEvent]) -> Vec<PathBuf> {
    events
        .iter()
        .filter_map(|event| match event {
            UpdateEvent::Added { dir, .. }
            | UpdateEvent::Updated { dir, .. }
            | UpdateEvent::Unchanged { dir, .. }
            | UpdateEvent::Failed { dir: Some(dir), .. } => Some(dir.clone()),
            _ => None,
        })
        .collect()
}

fn assert_finished_matches_events(events: &[UpdateEvent]) {
    let Some(UpdateEvent::Finished {
        discovered,
        added,
        updated,
        unchanged,
        removed,
        failed,
    }) = events.last()
    else {
        panic!("the last event must be Finished");
    };
    assert_eq!(
        *added,
        event_count(events, |event| matches!(event, UpdateEvent::Added { .. }))
    );
    assert_eq!(
        *updated,
        event_count(events, |event| matches!(event, UpdateEvent::Updated { .. }))
    );
    assert_eq!(
        *unchanged,
        event_count(events, |event| matches!(
            event,
            UpdateEvent::Unchanged { .. }
        ))
    );
    assert_eq!(
        *removed,
        event_count(events, |event| matches!(event, UpdateEvent::Removed { .. }))
    );
    assert_eq!(
        *failed,
        event_count(events, |event| matches!(event, UpdateEvent::Failed { .. }))
    );
    let Some(UpdateEvent::Started {
        discovered: started_discovered,
        ..
    }) = events.first()
    else {
        panic!("the first event must be Started");
    };
    assert_eq!(discovered, started_discovered);
}

/// Root outcomes follow discovery order even when the compile pool finishes
/// roots in another order, and `Finished` matches the event lines.
///
/// The failure this catches is an event order that follows worker completion
/// or count lines that disagree with the stream.
#[test]
fn root_outcomes_keep_discovery_order_and_finished_matches_lines() -> Result<()> {
    let env = TestEnv::blank()?;
    for name in ["A", "B", "C"] {
        env.add_album(name, &["01.flac"])?;
    }
    let dir_a = env.library().join("A").canonicalize()?;
    let dir_b = env.library().join("B").canonicalize()?;
    let dir_c = env.library().join("C").canonicalize()?;
    env.write_config(&format!(
        r#"
d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
local album = d.media("album", {{
    init = "{}",
    select = function()
        local selected = {{}}
        for _, dir in ipairs({{ "{}", "{}", "{}" }}) do
            if d.fs.exists(dir) then
                table.insert(selected, dir)
            end
        end
        return selected
    end,
    id = function(ctx) return ctx.tags.album end,
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
"#,
        env.cache().display(),
        env.library().display(),
        dir_b.display(),
        dir_a.display(),
        dir_c.display()
    ))?;
    let engine = media::media_engine(&env)?;
    let (result, events) = local_pass(&engine, ForceMode::Force)?;
    assert_eq!(result.added, 3);
    assert_eq!(
        root_outcome_dirs(&events),
        vec![dir_b.clone(), dir_a.clone(), dir_c.clone()]
    );
    assert_finished_matches_events(&events);

    env.remove("library/A")?;
    env.remove("library/C")?;
    let engine = media::media_engine(&env)?;
    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.removed, 2);
    let removed_dirs: Vec<PathBuf> = events
        .iter()
        .filter_map(|event| match event {
            UpdateEvent::Removed { dir, .. } => Some(dir.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(removed_dirs, vec![dir_a, dir_c]);
    assert!(matches!(events.first(), Some(UpdateEvent::Started { .. })));
    assert!(matches!(events.last(), Some(UpdateEvent::Finished { .. })));
    assert_finished_matches_events(&events);
    Ok(())
}

/// Removal events are ordered by Media type and then Entity dir.
///
/// The failure this catches is removal events that follow state write order.
#[test]
fn removal_events_are_ordered_by_media_type_and_dir() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    for name in ["A", "B"] {
        env.write(
            &format!("library/{name}/album.toml"),
            &format!("album = \"{name}\"\nalbumartist = \"Artist\"\n"),
        )?;
        env.write(&format!("library/{name}/book.toml"), "title = \"Book\"\n")?;
    }
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let dir_a = env.library().join("A").canonicalize()?;
    let dir_b = env.library().join("B").canonicalize()?;
    env.remove("library/A")?;
    env.remove("library/B")?;
    let engine = media::media_engine(&env)?;
    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;
    assert_eq!(result.removed, 4);

    let removed: Vec<(String, PathBuf)> = events
        .iter()
        .filter_map(|event| match event {
            UpdateEvent::Removed { media_type, dir } => {
                Some((media_type.clone(), dir.clone()))
            }
            _ => None,
        })
        .collect();
    let mut expected: Vec<(String, PathBuf)> = vec![
        ("album".to_string(), dir_a.clone()),
        ("album".to_string(), dir_b.clone()),
        ("book".to_string(), dir_a),
        ("book".to_string(), dir_b),
    ];
    expected.sort();
    assert_eq!(removed, expected);
    assert_finished_matches_events(&events);
    Ok(())
}

/// A state file write failure emits one Failed event for the Entity dir and
/// keeps the old state entry.
///
/// The failure this catches is a state record failure that loses its Entity
/// dir or corrupts the old state entry.
#[test]
fn state_record_failure_reports_the_entity_dir() -> Result<()> {
    let env = fixture()?;
    env.add_album("A", &["01.flac"])?;
    let engine = media::media_engine(&env)?;
    local_pass(&engine, ForceMode::Force)?;

    let state_file = env.state_file("album")?;
    let before = std::fs::read(&state_file)?;
    env.write(
        "library/A/album.toml",
        "album = \"A changed\"\nalbumartist = \"Artist\"\n",
    )?;
    let state_dir = state_file.parent().expect("state parent").to_path_buf();
    let _restore = RestorePermissions::deny(state_dir)?;

    let (result, events) = local_pass(&engine, ForceMode::Preserve)?;

    assert_eq!(result.updated, 1);
    assert_eq!(result.failed, 1);
    let failed_dirs: Vec<PathBuf> = events
        .iter()
        .filter_map(|event| match event {
            UpdateEvent::Failed {
                media_type, dir, ..
            } if media_type == "album" => dir.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(failed_dirs, vec![env.library().join("A").canonicalize()?]);
    assert_eq!(std::fs::read(&state_file)?, before);
    assert_finished_matches_events(&events);
    Ok(())
}
