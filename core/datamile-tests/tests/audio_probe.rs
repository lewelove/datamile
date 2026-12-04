//! `d.fs.read_audio` against a real tagged MPEG file.

use std::fs;
use std::path::{Path, PathBuf};

use datamile_lua_domain::DomainLuaEngine;
use datamile_media::lua_bridge::register_native_helpers;

/// Small tagged MPEG file, copied here so no test reads another crate's tree.
const FIXTURE_MP3: &[u8] = include_bytes!("../fixtures/audio/full_test.mp3");

/// A VM whose audio cache writes under `cache_root`.
fn test_engine(cache_root: &Path) -> DomainLuaEngine {
    let engine =
        DomainLuaEngine::with_cache_root(cache_root.to_path_buf()).expect("engine");
    register_native_helpers(&engine).expect("natives");

    engine
}

/// Writes the fixture under `dir` and returns its path.
fn write_fixture(dir: &Path) -> PathBuf {
    let path = dir.join("sample.mp3");
    fs::write(&path, FIXTURE_MP3).expect("fixture");

    path
}

/// The reader returns the artist tag and the MPEG stream physics.
#[test]
fn read_audio_reports_tags_and_physics() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write_fixture(dir.path());
    let engine = test_engine(&dir.path().join("cache"));
    let lua = &engine.lua;
    lua.globals()
        .set("TEST_AUDIO_PATH", path.to_string_lossy().to_string())
        .expect("path global");

    let audio: mlua::Table = lua
        .load("return d.fs.read_audio(TEST_AUDIO_PATH)")
        .eval()
        .expect("read_audio");
    let physics: mlua::Table = audio.get("physics").expect("physics");
    let tags: mlua::Table = audio.get("tags").expect("tags");

    assert_eq!(
        physics.get::<u32>("sample_rate").expect("sample rate"),
        48_000
    );
    assert_eq!(physics.get::<u8>("channels").expect("channels"), 2);
    assert_eq!(physics.get::<String>("format").expect("format"), "Mpeg");
    assert!(physics.get::<u64>("duration_ms").expect("duration") > 0);
    assert_eq!(tags.get::<String>("artist").expect("artist"), "Foo artist");
}

/// A second read of the same file reuses one cache blob, not one per read.
#[test]
fn read_audio_caches_one_object_per_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = write_fixture(dir.path());
    let cache_root = dir.path().join("cache");
    let engine = test_engine(&cache_root);
    let lua = &engine.lua;
    lua.globals()
        .set("TEST_AUDIO_PATH", path.to_string_lossy().to_string())
        .expect("path global");

    for _ in 0..2 {
        // Clearing the memo forces the second read through the disk cache.
        engine.clear_entity_memo();
        let _: mlua::Table = lua
            .load("return d.fs.read_audio(TEST_AUDIO_PATH)")
            .eval()
            .expect("read_audio");
    }

    let blobs = fs::read_dir(cache_root.join("objects"))
        .expect("objects dir")
        .count();
    assert_eq!(blobs, 1, "expected a single object blob");
}
