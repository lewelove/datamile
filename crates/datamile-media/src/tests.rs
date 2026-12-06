//! Contract of the schema-driven media engine: DSL validation, discovery,
//! single-pass compilation and every hot-reload guard.
//!
//! These are fast in-crate unit tests. Fixture-backed and multi-crate tests
//! live in `crates/datamile-tests/tests/`.

// The fixture guard keeps its `TempDir` alive in an underscore field, and every
// test reads the entity dir through it. Clippy reads that as using an underscore
// binding, which is exactly what the guard is for here.
#![allow(
    clippy::used_underscore_binding,
    reason = "`_fixture` holds a TempDir guard that tests are meant to read through"
)]

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use datamile_lock::{EntityKey, NodeLock};
use datamile_logic::LogicManifest;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::compiler::compile_root;
use crate::config::ActionDeclarations;
use crate::deps::{MediaShared, UpdateScope};
use crate::lua_vm::{EvaluatedDomainData, MediaVm};
use crate::schema::{
    Discovery, MediaManifest, discover_roots, read_media_manifest, validate_media_schema,
};
use crate::stat::{FileStat, load_state, walk_files};
use crate::state::{MediaState, open_engine, state_path};
use crate::update::{ForceMode, PassResult, UpdateEvent, UpdateSink, run_discovered};

fn engine_and_data(config_path: &Path) -> (MediaVm, EvaluatedDomainData) {
    let engine = MediaVm::new().expect("engine");
    let evaluated = engine
        .evaluate_config(config_path)
        .expect("evaluate config");
    (engine, evaluated)
}

fn engine_for(config_path: &Path) -> MediaVm {
    engine_and_data(config_path).0
}

/// Validates a schema with no logic or action declarations attached.
fn validate_schema_alone(media: &MediaManifest) -> anyhow::Result<()> {
    validate_media_schema(media, &LogicManifest::default(), &ActionDeclarations::new())
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    std::fs::write(path, content).expect("write");
}

/// Album DSL used by most tests. `external` is read from outside the root so
/// the dependency graph has something to trigger on.
fn album_dsl(lib: &Path, cache: &Path, state_dir: &Path, external: &Path) -> String {
    format!(
        r#"
d.config({{
    storage = {{ cache = "{cache}", state = "{state}" }}
}})

local function image_file(dir, name)
    local path = d.fs.joinpath(dir, name)
    return d.fs.exists(path) and path or nil
end

local track = d.media.node("track", {{
    select = function(ctx)
        return d.fs.files(ctx.path, {{ ext = "flac", paths_only = true }})
    end,
}})
track.tag("title", function(ctx) return ctx.location.path end)
track.tag("tracknumber", function(ctx)
    return d.str.leading_int(ctx.location.path)
end)
track.object("info", function(_ctx)
    return {{ duration_milliseconds = 60000, duration_formatted = d.fmt.duration(60000) }}
end)

local bonus = d.media.node("bonus", {{
    select = function(_ctx) return {{ {{ title = "Virtual" }} }} end,
}})
bonus.tag("title", function(ctx) return ctx.item.title end)

local album = d.media.root("album", {{
    init = "{lib}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.albumartist .. " - " .. ctx.tags.album end,
    nodes = {{ "track", "bonus" }},
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
album.tag("albumartist", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").albumartist
end)
album.tag("genre", function(ctx)
    local ext = d.fs.read_toml("{external}/genre.toml")
    return ext and ext.genre
end)
album.object("info", function(_ctx) return {{ owned = true }} end)
album.image("main", function(ctx)
    return {{
        edit = {{ fit = {{ "crop", 32, 32 }}, filter = "lanczos" }},
        sources = {{ image_file(ctx.path, "cover.png") }}
    }}
end)
"#,
        cache = cache.display(),
        state = state_dir.display(),
        lib = lib.display(),
        external = external.display(),
    )
}

fn make_album(lib: &Path, name: &str, tracks: &[&str]) {
    let dir = lib.join(name);
    write(
        &dir.join("album.toml"),
        &format!("album = \"{name}\"\nalbumartist = \"Artist\"\n"),
    );
    for track in tracks {
        write(&dir.join(track), "audio");
    }
}

struct Fixture {
    _root: TempDir,
    config: PathBuf,
    lib: PathBuf,
    cache: PathBuf,
    state_dir: PathBuf,
}

fn fixture() -> Fixture {
    let root = TempDir::new().expect("temp");
    let config_dir = root.path().join("config");
    let lib = root.path().join("library");
    let cache = root.path().join("cache");
    let state_dir = root.path().join("state");
    let external = root.path().join("external");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::create_dir_all(&lib).expect("lib");
    std::fs::create_dir_all(&external).expect("external");
    write(&external.join("genre.toml"), "genre = \"Rock\"\n");

    let config = config_dir.join("init.lua");
    write(&config, &album_dsl(&lib, &cache, &state_dir, &external));

    Fixture {
        _root: root,
        config,
        lib,
        cache,
        state_dir,
    }
}

fn media_state(f: &Fixture) -> (MediaState, LogicManifest) {
    let (engine, evaluated) = engine_and_data(&f.config);
    let media = read_media_manifest(&engine).expect("media manifest");
    validate_media_schema(&media, &evaluated.manifest, &evaluated.actions)
        .expect("schema");
    let roots = discover_roots(&engine, &media, f.config.parent().expect("dir"))
        .expect("discovery")
        .roots;

    let state = MediaState {
        config_path: f.config.clone(),
        config_dir: f.config.parent().expect("dir").to_path_buf(),
        cache_root: f.cache.clone(),
        media,
        roots,
        mpd: datamile_mpd::MpdConfig {
            music_directory: Some(f.lib.to_string_lossy().to_string()),
            ..datamile_mpd::MpdConfig::default()
        },
        compiler_jobs: None,
    };

    (state, evaluated.manifest)
}

fn lock_path(lib: &Path, album: &str) -> PathBuf {
    lib.join(album).join("album.lock.json")
}

fn read_lock(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("lock")).expect("json")
}

/// The `seen` tag of a compiled lock, as raw JSON.
fn seen_tag(lock_json: &str) -> Value {
    let lock: Value = serde_json::from_str(lock_json).expect("json");
    lock["album"]["tags"]["seen"].clone()
}

/// One compiled album and the schema needed to read its lock back.
fn compiled_album() -> (Fixture, Value, crate::schema::MediaManifest) {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);

    let engine = engine_for(&f.config);
    let compiled = compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None)
        .expect("compile");
    let lock = serde_json::from_str(&compiled.lock_json).expect("json");
    let media = read_media_manifest(&engine).expect("manifest");

    (f, lock, media)
}

/// A root without `init` and its functions is refused before discovery.
#[test]
fn schema_rejects_missing_init_and_functions() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.media.root("broken", {})
        "#,
    );
    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    let err = validate_schema_alone(&media).expect_err("missing init must fail");
    assert!(err.to_string().contains("init"), "unexpected: {err}");
}

/// A root without `select` or `id` is refused before discovery.
#[test]
fn schema_rejects_missing_select_and_id() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.media.root("broken", { init = "/tmp" })
        "#,
    );
    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    let err = validate_schema_alone(&media).expect_err("missing select/id must fail");
    assert!(
        err.to_string().contains("select") || err.to_string().contains("id"),
        "unexpected: {err}"
    );
}

/// A logic declaration that names an undeclared media type is refused.
#[test]
fn schema_rejects_unknown_logic_media() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.media.root("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end
        })
        d.library("movies", { media = "movie", match = function() return true end })
        "#,
    );
    let (engine, evaluated) = engine_and_data(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    let err = validate_media_schema(&media, &evaluated.manifest, &evaluated.actions)
        .expect_err("unknown media must fail");
    assert!(err.to_string().contains("movie"), "unexpected: {err}");
}

/// An action scoped to a media type no `d.media.root` declares would never
/// resolve, so the schema refuses it before discovery runs.
#[test]
fn schema_rejects_an_action_scoped_to_unknown_media() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.media.root("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end
        })
        d.action("open_book", { media = "book", run = function(_ctx) end })
        "#,
    );
    let (engine, evaluated) = engine_and_data(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    let err = validate_media_schema(&media, &evaluated.manifest, &evaluated.actions)
        .expect_err("unknown action media must fail");

    let message = err.to_string();
    assert!(
        message.contains("declares unknown media type"),
        "unexpected: {message}"
    );
    assert!(message.contains("book"), "unexpected: {message}");
}

/// A media manifest with two valid roots, for target-validation tests.
fn two_root_manifest() -> MediaManifest {
    serde_json::from_value(json!({
        "roots_order": ["album", "book"],
        "roots": {
            "album": { "init": "/tmp/album", "has_select": true, "has_id": true },
            "book": { "init": "/tmp/book", "has_select": true, "has_id": true }
        }
    }))
    .expect("media manifest")
}

/// A library target that does not exist is a typo, not a silent drop from the
/// web app's allowed list.
#[test]
fn schema_rejects_an_unknown_library_target() {
    let media = two_root_manifest();
    let logic: LogicManifest = serde_json::from_value(json!({
        "libraries": {
            "all": { "media": "album", "label": "All", "filters": ["missing"] }
        }
    }))
    .expect("logic manifest");

    let err = validate_media_schema(&media, &logic, &ActionDeclarations::new())
        .expect_err("an unknown target must fail");
    assert!(
        err.to_string().contains("unknown filter 'missing'"),
        "unexpected: {err}"
    );
}

/// A target must cover every media type of the library that references it.
#[test]
fn schema_rejects_a_cross_media_library_target() {
    let media = two_root_manifest();
    let logic: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": "album", "label": "Owned" } },
        "libraries": {
            "all": {
                "media": ["album", "book"],
                "label": "All",
                "filters": ["owned"]
            }
        }
    }))
    .expect("logic manifest");

    let err = validate_media_schema(&media, &logic, &ActionDeclarations::new())
        .expect_err("a cross-media target must fail");
    assert!(
        err.to_string().contains("does not declare media: book"),
        "unexpected: {err}"
    );
}

/// A cabinet shelf target must cover every cabinet media type too.
#[test]
fn schema_rejects_a_cross_media_cabinet_shelf() {
    let media = two_root_manifest();
    let logic: LogicManifest = serde_json::from_value(json!({
        "shelves": { "recent": { "media": "album", "label": "Recent" } },
        "cabinets": {
            "shelf": {
                "media": ["album", "book"],
                "label": "Shelf",
                "shelves": ["recent"]
            }
        }
    }))
    .expect("logic manifest");

    let err = validate_media_schema(&media, &logic, &ActionDeclarations::new())
        .expect_err("a cross-media shelf must fail");
    assert!(
        err.to_string().contains("does not declare media: book"),
        "unexpected: {err}"
    );
}

/// A logic unit with no media never applies, so Phase 0 refuses it.
#[test]
fn schema_rejects_a_logic_unit_without_media() {
    let media = two_root_manifest();
    let logic: LogicManifest = serde_json::from_value(json!({
        "filters": { "x": { "label": "X" } }
    }))
    .expect("logic manifest");

    let err = validate_media_schema(&media, &logic, &ActionDeclarations::new())
        .expect_err("an empty media list must fail");
    assert!(
        err.to_string()
            .contains("must declare at least one media type"),
        "unexpected: {err}"
    );
}

/// Two roots with one name are refused, so the name stays a unique key.
#[test]
fn schema_rejects_duplicate_root_names() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.media.root("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end
        })
        d.media.root("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end
        })
        "#,
    );
    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    let err = validate_schema_alone(&media).expect_err("duplicate names must fail");
    assert!(err.to_string().contains("duplicate"), "unexpected: {err}");
}

/// One directory may be compiled by several media types at once; each type
/// keeps its own root entity there.
#[test]
fn discovery_allows_two_types_in_one_directory() {
    let root = TempDir::new().expect("temp");
    let lib = root.path().join("lib");
    write(&lib.join("A/album.toml"), "album = \"A\"\n");
    let config = root.path().join("init.lua");
    write(
        &config,
        &format!(
            r#"
            d.media.root("album", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end
            }})
            d.media.root("book", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "b" end
            }})
            "#,
            lib = lib.display()
        ),
    );

    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");
    let discovery = discover_roots(&engine, &media, root.path()).expect("shared dir ok");

    assert_eq!(discovery.roots.len(), 2, "both media types keep the dir");
    assert_eq!(discovery.roots[0].media_type, "album");
    assert_eq!(discovery.roots[1].media_type, "book");
    assert_eq!(discovery.roots[0].dir, discovery.roots[1].dir);
}

/// Nested dirs are allowed across media types: a film's soundtrack folder can
/// be its own album.
#[test]
fn discovery_allows_cross_type_nesting() {
    let root = TempDir::new().expect("temp");
    let lib = root.path().join("lib");
    write(&lib.join("Film/movie.toml"), "title = \"Film\"\n");
    write(
        &lib.join("Film/soundtrack/album.toml"),
        "album = \"Soundtrack\"\n",
    );
    let config = root.path().join("init.lua");
    write(
        &config,
        &format!(
            r#"
            d.media.root("movie", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "movie.toml") end,
                id = function() return "m" end
            }})
            d.media.root("album", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end
            }})
            "#,
            lib = lib.display()
        ),
    );

    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");
    let discovery = discover_roots(&engine, &media, root.path()).expect("nesting ok");

    assert_eq!(discovery.roots.len(), 2);
    assert_eq!(discovery.roots[0].media_type, "movie");
    assert_eq!(discovery.roots[1].media_type, "album");
}

/// The lock decides the file, the config only the base: the URI is the entity
/// location joined with the node location, minus `music_directory`.
#[test]
fn playable_uri_is_the_entity_location_relative_to_the_music_directory() {
    let (f, lock, media) = compiled_album();
    let schema = media.roots.get("album").expect("album schema");
    let base = f.lib.canonicalize().expect("canon");
    let dir = lock["album"]["location"]["path"]
        .as_str()
        .expect("entity dir");
    let node = lock["album"]["nodes"]["track"][0]["location"]["path"]
        .as_str()
        .expect("track path");

    let parsed = crate::ingest::parse_lock(
        "album",
        Arc::from(lock.to_string()),
        schema,
        Some(&base),
    )
    .expect("parse")
    .expect("entity");

    assert_eq!(parsed.entity.path, PathBuf::from(dir));
    assert_eq!(
        parsed.playables[0].path,
        Path::new(dir)
            .strip_prefix(&base)
            .expect("entity under the base")
            .join(node)
            .to_string_lossy()
    );
}

/// The entity dict is the surface projection: the id, the entity dir, tags,
/// objects and images, and nothing from the node tree. A client can act on an
/// entity without parsing its lock, matching `GET /api/media/{type}`.
#[test]
fn entity_dict_is_the_surface_projection() {
    let (f, lock, media) = compiled_album();
    let schema = media.roots.get("album").expect("album schema");

    let parsed = crate::ingest::parse_lock(
        "album",
        Arc::from(lock.to_string()),
        schema,
        Some(&f.lib.canonicalize().expect("canon")),
    )
    .expect("parse")
    .expect("entity");

    let dict: Value =
        serde_json::from_str(parsed.entity.dict_raw.get()).expect("dict json");
    assert_eq!(dict["path"], json!(parsed.entity.path.to_string_lossy()));
    assert_eq!(dict["id"], json!(lock["album"]["id"]));
    for key in ["tags", "objects", "images"] {
        let expected = lock["album"].get(key).cloned().unwrap_or_else(|| json!({}));
        assert_eq!(dict[key], expected, "surface '{key}' differs from the lock");
    }
    assert!(
        dict.get("nodes").is_none(),
        "the surface drops the node tree"
    );
}

/// The playable lookup copies only the six fields the MPD bridge reads.
///
/// Lyrics and every other tag stay out. This catches a builder that clones the
/// whole tag map again, which costs kilobytes per track for text no client
/// reads.
#[test]
fn playable_meta_copies_only_the_mpd_fields() {
    let node: NodeLock = serde_json::from_value(json!({
        "location": { "kind": "file", "path": "01.flac", "mtime": 1, "byte_size": 2 },
        "tags": {
            "title": "Song",
            "artist": "Band",
            "albumartist": "Other Band",
            "track_no": 4,
            "disc_no": 2,
            "duration": "1:00",
            "duration_ms": 1000,
            "lyrics": "a very long lyric line",
            "unsynced_lyrics": "another long line"
        },
        "objects": {
            "info": { "duration_formatted": "3:45", "duration_milliseconds": 225_000 }
        }
    }))
    .expect("node parses");

    let meta = crate::ingest::playable_meta(&node);

    assert_eq!(meta.title.as_deref(), Some("Song"));
    assert_eq!(meta.artist.as_deref(), Some("Band"));
    assert_eq!(meta.track_no, 4);
    assert_eq!(meta.disc_no, 2);
    assert_eq!(meta.duration, "3:45", "the probed info duration wins");
    assert_eq!(meta.duration_ms, 225_000, "the probed info duration wins");
}

/// A missing tag falls back to its second key, then to the documented default:
/// no track number, disc 1, no duration.
///
/// This catches a builder that reads only the first spelling of a field.
#[test]
fn playable_meta_applies_key_fallbacks_and_defaults() {
    let node: NodeLock = serde_json::from_value(json!({
        "tags": {
            "albumartist": "Band",
            "tracknumber": "7",
            "duration": "4:00"
        }
    }))
    .expect("node parses");

    let meta = crate::ingest::playable_meta(&node);

    assert_eq!(meta.title, None);
    assert_eq!(meta.artist.as_deref(), Some("Band"));
    assert_eq!(meta.track_no, 7);
    assert_eq!(meta.disc_no, 1);
    assert_eq!(meta.duration, "4:00");
    assert_eq!(meta.duration_ms, 0);
}

/// A file outside `music_directory` keeps its absolute path. Nothing here tries
/// to guess a base: MPD refuses the URI and the refusal lands in the log.
#[test]
fn playable_outside_the_music_directory_stays_absolute() {
    let (f, mut lock, media) = compiled_album();
    let schema = media.roots.get("album").expect("album schema");
    let outside = "/elsewhere/02.flac";
    lock["album"]["nodes"]["track"][0]["location"]["path"] = json!(outside);

    let parsed = crate::ingest::parse_lock(
        "album",
        Arc::from(lock.to_string()),
        schema,
        Some(&f.lib.canonicalize().expect("canon")),
    )
    .expect("parse")
    .expect("entity");

    assert_eq!(parsed.playables[0].path, outside);
}

/// A root location that is not an absolute dir cannot be indexed: its paths
/// would be guesses.
#[test]
fn lock_without_an_absolute_dir_location_is_refused() {
    let (_f, _lock, media) = compiled_album();
    let schema = media.roots.get("album").expect("album schema");

    for raw in [
        r#"{"album":{"id":"x"}}"#,
        r#"{"album":{"id":"x","location":{"kind":"file","path":"/lib/a"}}}"#,
        r#"{"album":{"id":"x","location":{"kind":"dir","path":"relative/a"}}}"#,
    ] {
        let result = crate::ingest::parse_lock("album", Arc::from(raw), schema, None);

        assert!(result.is_err(), "a lock with {raw} must not index");
    }
}

/// A second compile with identical bytes leaves the lock untouched.
#[test]
fn second_compile_without_changes_does_not_rewrite_the_lock() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);

    let engine = engine_for(&f.config);
    let root = f.lib.join("A");
    let first = compile_root(&engine, "album", &root, &f.cache, None).expect("compile");
    assert!(first.modified);

    let second = compile_root(&engine, "album", &root, &f.cache, None).expect("compile");
    assert!(!second.modified, "identical bytes must not be rewritten");
    assert_eq!(first.lock_json, second.lock_json);
}

/// Two album entities and a config whose `seen` tag runs `body`.
///
/// `body` reads `name` (the album title) and returns the tag value, so a test
/// can make one entity fail, write a global, or change config state.
fn two_album_config(f: &Fixture, body: &str) -> String {
    format!(
        r#"
        d.config({{ storage = {{ cache = "{cache}", state = "{state}" }} }})
        -- A config global a hook may overwrite or delete.
        FOO = "config"
        -- A nested config table; a hook that changes it needs a new VM.
        SHARED = {{ broken = false }}
        local album = d.media.root("album", {{
            init = "{lib}",
            select = function(dir) return d.fs.roots(dir, "album.toml") end,
            id = function(ctx) return ctx.tags.album end,
        }})
        album.tag("album", function(ctx)
            return d.fs.read_toml(ctx.path .. "/album.toml").album
        end)
        album.tag("seen", function(ctx)
            local name = d.fs.read_toml(ctx.path .. "/album.toml").album
            {body}
        end)
        "#,
        cache = f.cache.display(),
        state = f.state_dir.display(),
        lib = f.lib.display(),
    )
}

/// A reused VM must compile an entity exactly like a fresh VM does.
#[test]
fn a_reused_engine_compiles_an_entity_like_a_fresh_one() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac", "02.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(&f, "SEEN = (SEEN or 0) + 1\nreturn tostring(SEEN)"),
    );

    let shared = engine_for(&f.config);
    let _first =
        compile_root(&shared, "album", &f.lib.join("A"), &f.cache, None).expect("A");
    let reused =
        compile_root(&shared, "album", &f.lib.join("B"), &f.cache, None).expect("B");

    let fresh = engine_for(&f.config);
    let alone =
        compile_root(&fresh, "album", &f.lib.join("B"), &f.cache, None).expect("B alone");

    assert_eq!(
        reused.lock_json, alone.lock_json,
        "the second entity saw state left by the first"
    );
}

/// A global a hook creates belongs to one entity only.
///
/// A missing `local` is one typo away, and a reused VM would hand the leftover
/// value to every later entity in the same pass.
#[test]
fn a_hook_global_does_not_reach_the_next_entity() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(&f, "SEEN = (SEEN or 0) + 1\nreturn tostring(SEEN)"),
    );

    let engine = engine_for(&f.config);
    for name in ["A", "B"] {
        let compiled = compile_root(&engine, "album", &f.lib.join(name), &f.cache, None)
            .expect("compile");
        let lock: Value = serde_json::from_str(&compiled.lock_json).expect("json");
        assert_eq!(
            lock["album"]["tags"]["seen"],
            json!("1"),
            "entity {name} saw a leaked global"
        );
    }
}

/// A hook may overwrite a config global, but the next entity sees the config.
#[test]
fn a_hook_overwrite_of_a_config_global_is_undone() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(
            &f,
            "if name == \"A\" then FOO = \"violated\" end\nreturn FOO",
        ),
    );

    let engine = engine_for(&f.config);
    let first =
        compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None).expect("A");
    let second =
        compile_root(&engine, "album", &f.lib.join("B"), &f.cache, None).expect("B");

    assert_eq!(
        seen_tag(&first.lock_json),
        json!("violated"),
        "A must see its own write"
    );
    assert_eq!(
        seen_tag(&second.lock_json),
        json!("config"),
        "B saw A's overwrite"
    );
}

/// A hook may delete a config global, but the next entity sees the config.
#[test]
fn a_hook_delete_of_a_config_global_is_undone() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(
            &f,
            "if name == \"A\" then FOO = nil end\nreturn FOO or \"gone\"",
        ),
    );

    let engine = engine_for(&f.config);
    let first =
        compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None).expect("A");
    let second =
        compile_root(&engine, "album", &f.lib.join("B"), &f.cache, None).expect("B");

    assert_eq!(
        seen_tag(&first.lock_json),
        json!("gone"),
        "A must see its own delete"
    );
    assert_eq!(
        seen_tag(&second.lock_json),
        json!("config"),
        "B saw A's delete"
    );
}

/// A global under a non-string key belongs to one entity only.
#[test]
fn a_hook_global_with_a_numeric_key_does_not_reach_the_next_entity() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(
            &f,
            "if name == \"A\" then _G[1] = \"leaked\" end\nreturn tostring(_G[1])",
        ),
    );

    let engine = engine_for(&f.config);
    let first =
        compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None).expect("A");
    let second =
        compile_root(&engine, "album", &f.lib.join("B"), &f.cache, None).expect("B");

    assert_eq!(
        seen_tag(&first.lock_json),
        json!("leaked"),
        "A must see its own key"
    );
    assert_eq!(
        seen_tag(&second.lock_json),
        json!("nil"),
        "B saw A's numeric key"
    );
}

/// A hook that replaces `_G` must not break the environment for later entities.
///
/// `_G` inside user code names the isolated environment, so assigning to it is
/// dropped. Without that, one hook would hand every later entity the real
/// globals table and every write after it would leak.
#[test]
fn a_hook_replacing_the_globals_table_does_not_break_isolation() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(
            &f,
            "if name == \"A\" then _G = nil end\n_G.LEAKED = (_G.LEAKED or 0) + 1\nreturn tostring(_G.LEAKED)",
        ),
    );

    let (first, second) = two_entities_running(&f);
    assert_eq!(seen_tag(&first), json!("1"), "A saw a leaked global");
    assert_eq!(seen_tag(&second), json!("1"), "B saw A's leaked global");
}

/// Compiles entities A and B on one VM and returns both lock JSONs, so a test
/// can compare what A saw with what B saw.
fn two_entities_running(f: &Fixture) -> (String, String) {
    let engine = engine_for(&f.config);
    let first =
        compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None).expect("A");
    let second =
        compile_root(&engine, "album", &f.lib.join("B"), &f.cache, None).expect("B");

    (first.lock_json.to_string(), second.lock_json.to_string())
}

/// A global written by a `require`d helper belongs to one entity only.
///
/// A helper is ordinary user code, so it inherits the same isolated
/// environment a hook runs in.
#[test]
fn a_required_helper_global_does_not_reach_the_next_entity() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config.parent().expect("config dir").join("helper.lua"),
        r"
        local helper = {}
        function helper.mark()
            LEAKED = (LEAKED or 0) + 1
            return tostring(LEAKED)
        end
        return helper
        ",
    );
    write(
        &f.config,
        &two_album_config(&f, "return require(\"helper\").mark()"),
    );

    let (first, second) = two_entities_running(&f);
    assert_eq!(seen_tag(&first), json!("1"), "A saw a leaked global");
    assert_eq!(seen_tag(&second), json!("1"), "B saw A's leaked global");
}

/// A global written by a `dofile`d chunk belongs to one entity only.
#[test]
fn a_dofiled_chunk_global_does_not_reach_the_next_entity() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config.parent().expect("config dir").join("probe.lua"),
        "DOFILED = (DOFILED or 0) + 1\nreturn tostring(DOFILED)\n",
    );
    write(
        &f.config,
        &two_album_config(&f, "return dofile(REGISTRY.config_dir .. \"/probe.lua\")"),
    );

    let (first, second) = two_entities_running(&f);
    assert_eq!(seen_tag(&first), json!("1"), "A saw a leaked global");
    assert_eq!(seen_tag(&second), json!("1"), "B saw A's leaked global");
}

/// A global written by a `loadfile`d chunk belongs to one entity only.
#[test]
fn a_loadfiled_chunk_global_does_not_reach_the_next_entity() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config.parent().expect("config dir").join("probe.lua"),
        "LOADFILED = (LOADFILED or 0) + 1\nreturn tostring(LOADFILED)\n",
    );
    write(
        &f.config,
        &two_album_config(
            &f,
            "return loadfile(REGISTRY.config_dir .. \"/probe.lua\")()",
        ),
    );

    let (first, second) = two_entities_running(&f);
    assert_eq!(seen_tag(&first), json!("1"), "A saw a leaked global");
    assert_eq!(seen_tag(&second), json!("1"), "B saw A's leaked global");
}

/// A global `init.lua` wrote while loading is config state, not a leak.
///
/// The load-time overlay is promoted to the baseline, so a `require` at the top
/// of the config keeps its module state for every entity.
#[test]
fn a_global_from_config_load_time_reaches_every_entity() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config.parent().expect("config dir").join("shared.lua"),
        "SHARED_AT_LOAD = \"config\"\nreturn {}\n",
    );
    write(
        &f.config,
        &format!(
            "{}\nrequire(\"shared\")\n",
            two_album_config(&f, "return SHARED_AT_LOAD")
        ),
    );

    let (first, second) = two_entities_running(&f);
    assert_eq!(
        seen_tag(&first),
        json!("config"),
        "A lost the config global"
    );
    assert_eq!(
        seen_tag(&second),
        json!("config"),
        "B lost the config global"
    );
}

/// A failed compile leaves the VM usable for the next entity.
#[test]
fn a_failed_compile_does_not_break_the_next_entity() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(
            &f,
            "if name == \"A\" then error(\"boom\") end\nreturn \"ok\"",
        ),
    );

    let engine = engine_for(&f.config);
    compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None)
        .expect_err("A must fail");

    let after = compile_root(&engine, "album", &f.lib.join("B"), &f.cache, None)
        .expect("B compiles after A failed");
    let lock: Value = serde_json::from_str(&after.lock_json).expect("json");
    assert_eq!(lock["album"]["tags"]["seen"], json!("ok"));
}

/// Collects every event a pass emits, for membership and count assertions.
#[derive(Default)]
struct Recorder {
    events: std::sync::Mutex<Vec<UpdateEvent>>,
}

impl UpdateSink for Recorder {
    fn event(&self, event: &UpdateEvent) {
        self.events.lock().expect("events").push(event.clone());
    }
}

/// The state the shared slot holds, plus one VM and the discovery it found.
fn discover_on(shared: &Arc<MediaShared>) -> (MediaState, Discovery) {
    let state = shared
        .state
        .read()
        .expect("state")
        .clone()
        .expect("loaded state");
    let vm = open_engine(&state).expect("vm");
    let discovery = state.discover(&vm).expect("discovery");

    (state, discovery)
}

/// One pass over a fresh discovery. It leaves `Finished` out: only a caller
/// that knows the whole update emits it, which is why these tests assert on
/// the per-root events and not on the closing line.
fn pass(
    shared: &Arc<MediaShared>,
    scope: &UpdateScope,
    force: ForceMode,
) -> (PassResult, Vec<UpdateEvent>) {
    let recorder = Recorder::default();
    let (state, discovery) = discover_on(shared);
    let outcome =
        run_discovered(shared, &state, &discovery, scope, force, None, &recorder)
            .expect("pass");

    (
        outcome.result,
        recorder.events.into_inner().expect("events"),
    )
}

fn shared_for(f: &Fixture) -> Arc<MediaShared> {
    let (state, _) = media_state(f);
    let shared = Arc::new(MediaShared::default());
    *shared.state.write().expect("state") = Some(state);
    shared
}

fn state_file(f: &Fixture, media_type: &str, init: &Path) -> PathBuf {
    state_path(&f.cache, &f.config, media_type, init)
}

/// One worker compiling every entity still gives each entity a clean VM.
#[test]
fn one_worker_does_not_leak_a_hook_global_between_entities() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(&f, "SEEN = (SEEN or 0) + 1\nreturn tostring(SEEN)"),
    );

    let shared = shared_for(&f);
    let recorder = Recorder::default();
    let (state, discovery) = discover_on(&shared);
    run_discovered(
        &shared,
        &state,
        &discovery,
        &UpdateScope::All { media_type: None },
        ForceMode::Force,
        Some(1),
        &recorder,
    )
    .expect("pass");

    for name in ["A", "B"] {
        let lock = read_lock(&lock_path(&f.lib, name));
        assert_eq!(
            lock["album"]["tags"]["seen"],
            json!("1"),
            "entity {name} saw a global from the other entity"
        );
    }
}

/// A failed entity may leave the config's own state changed, so the next
/// entity in the chunk must get a fresh VM.
#[test]
fn a_failed_entity_gets_a_fresh_vm_for_the_next_one() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    write(
        &f.config,
        &two_album_config(
            &f,
            r#"if name == "A" then
                 SHARED.broken = true
                 error("boom")
               end
               return SHARED.broken and "broken" or "ok""#,
        ),
    );

    let shared = shared_for(&f);
    let recorder = Recorder::default();
    let (state, discovery) = discover_on(&shared);
    let outcome = run_discovered(
        &shared,
        &state,
        &discovery,
        &UpdateScope::All { media_type: None },
        ForceMode::Force,
        Some(1),
        &recorder,
    )
    .expect("pass");
    assert_eq!(outcome.result.failed, 1);

    // If B ran before A, the check below would pass for the wrong reason.
    let events = recorder.events.into_inner().expect("events");
    let failed_at = events
        .iter()
        .position(|event| matches!(event, UpdateEvent::Failed { dir: Some(dir), .. } if dir.ends_with("A")))
        .expect("A failed");
    let added_at = events
        .iter()
        .position(
            |event| matches!(event, UpdateEvent::Added { dir, .. } if dir.ends_with("B")),
        )
        .expect("B was added");
    assert!(failed_at < added_at, "A must compile before B");

    let lock = read_lock(&lock_path(&f.lib, "B"));
    assert_eq!(
        lock["album"]["tags"]["seen"],
        json!("ok"),
        "B reused the VM that A broke"
    );
}

/// One call records a whole batch, so a pass writes one state file per media
/// type instead of one per root entity.
#[test]
fn record_roots_writes_a_whole_batch() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    let shared = shared_for(&f);
    let state = shared
        .state
        .read()
        .expect("state")
        .clone()
        .expect("media state");

    let entries: Vec<_> = [f.lib.join("A"), f.lib.join("B")]
        .into_iter()
        .map(|dir| {
            let files = walk_files(&dir).expect("walk");
            crate::deps::StateEntry {
                dir,
                files,
                lock_stat: FileStat::default(),
            }
        })
        .collect();

    shared
        .record_roots(&state, "album", entries)
        .expect("record the batch");

    let states = load_state(&state_file(&f, "album", &f.lib)).expect("state");
    assert_eq!(states.len(), 2, "every entry of the batch is written");
}

/// A vanished watcher target reconciles as a removal instead of failing the
/// pass on "no root entity matches the given path".
#[test]
fn entities_scope_reports_a_removed_target_as_a_removal() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let shared = shared_for(&f);
    pass(
        &shared,
        &UpdateScope::All { media_type: None },
        ForceMode::Force,
    );

    let dir = f.lib.join("A").canonicalize().expect("canonical dir");
    std::fs::remove_dir_all(&dir).expect("remove root");

    let scope = UpdateScope::Entities(BTreeSet::from([EntityKey {
        media_type: "album".to_string(),
        dir,
    }]));
    let (result, _) = pass(&shared, &scope, ForceMode::Preserve);

    assert_eq!(result.removed, 1);
    assert_eq!(result.failed, 0);
}

/// An `init` with no discovered entity is still watched, otherwise an album
/// pasted into an empty library is never seen.
#[test]
fn init_dirs_include_a_media_root_with_no_entities() {
    let f = fixture();
    let (state, _) = media_state(&f);

    assert!(state.roots.is_empty());
    assert_eq!(
        state.init_dirs(),
        vec![f.lib.canonicalize().expect("canonical init")]
    );
}

/// The pass and the watcher write one state file through the same serialised
/// writer, so neither loses the other's entry.
#[test]
fn concurrent_state_writers_do_not_lose_entries() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    let shared = shared_for(&f);

    let state = shared
        .state
        .read()
        .expect("state")
        .clone()
        .expect("media state");

    let dirs = [f.lib.join("A"), f.lib.join("B")];
    std::thread::scope(|scope| {
        for dir in &dirs {
            let shared = Arc::clone(&shared);
            let state = state.clone();
            scope.spawn(move || {
                let files = walk_files(dir).expect("walk");
                let lock_stat = FileStat::default();
                shared
                    .record_roots(
                        &state,
                        "album",
                        vec![crate::deps::StateEntry {
                            dir: dir.clone(),
                            files,
                            lock_stat,
                        }],
                    )
                    .expect("record");
            });
        }
    });

    let states = load_state(&state_file(&f, "album", &f.lib)).expect("state");
    assert_eq!(states.len(), 2, "both writers' entries survive");
}

/// Root entities of one media type may not nest, so every file belongs to at
/// most one root entity of that type.
#[test]
fn discovery_rejects_nested_roots_within_one_media_type() {
    let root = TempDir::new().expect("temp");
    let lib = root.path().join("lib");
    write(&lib.join("album.toml"), "album = \"Outer\"\n");
    write(&lib.join("A/album.toml"), "album = \"Inner\"\n");
    let config = root.path().join("init.lua");
    write(
        &config,
        &format!(
            r#"
            d.media.root("album", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function(ctx) return ctx.tags.album end,
            }})
            "#,
            lib = lib.display()
        ),
    );

    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");
    let err =
        discover_roots(&engine, &media, root.path()).expect_err("nesting must fail");
    assert!(err.to_string().contains("nest"), "unexpected: {err}");
}

/// `prune = true` skips nested entity directories, so discovery succeeds
/// where the default walk would fail nesting rejection.
#[test]
fn discovery_allows_pruned_nested_roots() {
    let root = TempDir::new().expect("temp");
    let lib = root.path().join("lib");
    write(&lib.join("album.toml"), "album = \"Outer\"\n");
    write(&lib.join("A/album.toml"), "album = \"Inner\"\n");
    let config = root.path().join("init.lua");
    write(
        &config,
        &format!(
            r#"
            d.media.root("album", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "album.toml", {{ prune = true }}) end,
                id = function(ctx) return ctx.tags.album end,
            }})
            "#,
            lib = lib.display()
        ),
    );

    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");
    let discovery =
        discover_roots(&engine, &media, root.path()).expect("pruned discovery");

    assert_eq!(discovery.roots.len(), 1, "only the outer entity is a root");
}

/// A media type name is used as a path segment, so the character set is
/// restricted.
#[test]
fn schema_rejects_unsafe_media_type_names() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.media.root("Albums/../x", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end
        })
        "#,
    );
    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    let err = validate_schema_alone(&media).expect_err("unsafe names must fail");
    assert!(err.to_string().contains("[a-z0-9_-]+"), "unexpected: {err}");
}

/// Phase 0 rejects a `sort` that is not a function, before any dir is scanned.
#[test]
fn schema_rejects_non_function_node_sort() {
    for (case, value) in [("boolean", "true"), ("string", "\"title\"")] {
        let dir = TempDir::new().expect("temp");
        let config = dir.path().join("init.lua");
        write(
            &config,
            &format!(
                r#"
                local item = d.media.node("item", {{
                    select = function(_ctx) return {{}} end,
                    sort = {value},
                }})
                d.media.root("album", {{
                    init = "/tmp",
                    select = function() return {{}} end,
                    id = function() return "x" end,
                    nodes = {{ "item" }},
                }})
                "#
            ),
        );
        let engine = engine_for(&config);
        let media = read_media_manifest(&engine).expect("manifest");

        let err = validate_schema_alone(&media).expect_err(case);
        let message = err.to_string();
        assert!(message.contains("item"), "{case}: {message}");
        assert!(message.contains("sort"), "{case}: {message}");
    }
}

/// A function `sort` passes Phase 0, and an omitted one stays absent.
#[test]
fn schema_accepts_function_and_omitted_node_sort() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        local sorted = d.media.node("sorted", {
            select = function(_ctx) return {} end,
            sort = function() return nil end,
        })
        d.media.node("plain", { select = function(_ctx) return {} end })
        d.media.root("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end,
            nodes = { "sorted", "plain" },
        })
        "#,
    );
    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    validate_schema_alone(&media).expect("function sort is valid");
}

/// Builds an engine with the fixture loaded, one pass compiled and its entity
/// keys read back, the way the daemon boots.
fn loaded_engine(f: &Fixture) -> (crate::MediaEngine, BTreeSet<EntityKey>, MediaVm) {
    let engine = crate::MediaEngine::new(f.config.clone());
    let (snapshot, vm) = engine.load().expect("load");
    let discovery = snapshot.state.discover(&vm).expect("discovery");
    engine
        .run_discovered(
            &snapshot.state,
            &discovery,
            &UpdateScope::All { media_type: None },
            ForceMode::Force,
            None,
            &Recorder::default(),
        )
        .expect("pass");

    let indexed = engine
        .scan_locks()
        .expect("scan")
        .map(|parsed| EntityKey {
            media_type: parsed.entity.media_type,
            dir: parsed.entity.path,
        })
        .collect();

    (engine, indexed, vm)
}

/// A pass that changes nothing rewrites the state file with identical bytes.
#[test]
fn state_file_is_byte_stable_across_passes() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let shared = shared_for(&f);

    pass(
        &shared,
        &UpdateScope::All { media_type: None },
        ForceMode::Force,
    );
    let file = state_file(&f, "album", &f.lib);
    let before = std::fs::read(&file).expect("state file");

    pass(
        &shared,
        &UpdateScope::All { media_type: None },
        ForceMode::Preserve,
    );

    assert_eq!(std::fs::read(&file).expect("state file"), before);
}

/// A lock this process wrote is drained before resolution, so its own event
/// never starts a second pass.
#[test]
fn self_written_lock_event_is_ignored() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let (engine, indexed, vm) = loaded_engine(&f);

    let lock = lock_path(&f.lib, "A");
    engine.shared().active_writes.record(&lock);

    let outcome = engine
        .resolve_watch(
            std::slice::from_ref(&lock),
            f.config.parent().expect("dir"),
            &HashSet::new(),
            &indexed,
            &vm,
        )
        .expect("resolve");

    assert_eq!(outcome, crate::WatchOutcome::Ignore);
}

/// A duplicate event for a file the state already recorded resolves to
/// `Ignore`. A save that closes with a metadata change sends the same path
/// twice; the second one must not start another pass.
#[test]
fn recorded_unchanged_file_event_is_ignored() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let (engine, indexed, vm) = loaded_engine(&f);

    let manifest = f.lib.join("A/album.toml");
    let outcome = engine
        .resolve_watch(
            std::slice::from_ref(&manifest),
            f.config.parent().expect("dir"),
            &HashSet::new(),
            &indexed,
            &vm,
        )
        .expect("resolve");

    assert_eq!(outcome, crate::WatchOutcome::Ignore);
}

/// A track edit inside a known root resolves to exactly that one entity key,
/// using only the caller's key set and VM.
#[test]
fn watcher_resolves_a_track_edit_to_one_entity_key() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let (engine, indexed, vm) = loaded_engine(&f);

    let track = f.lib.join("A/01.flac");
    std::fs::write(&track, "edited audio").expect("edit the track");
    let outcome = engine
        .resolve_watch(
            std::slice::from_ref(&track),
            f.config.parent().expect("dir"),
            &HashSet::new(),
            &indexed,
            &vm,
        )
        .expect("resolve");

    let expected = EntityKey {
        media_type: "album".to_string(),
        dir: f.lib.join("A").canonicalize().expect("canonical"),
    };

    assert_eq!(
        outcome,
        crate::WatchOutcome::RunUpdate(UpdateScope::Entities(BTreeSet::from([expected])))
    );
}

/// A deleted root resolves from the key set alone: the path no longer exists,
/// so only the indexed key can say what vanished. The caller gets a paths scope
/// that carries the removed dir.
#[test]
fn watcher_resolves_a_deleted_root_from_the_key_set() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let (engine, indexed, vm) = loaded_engine(&f);

    let album = f.lib.join("A").canonicalize().expect("canonical");
    std::fs::remove_dir_all(&album).expect("remove the album");

    let outcome = engine
        .resolve_watch(
            std::slice::from_ref(&album),
            f.config.parent().expect("dir"),
            &HashSet::new(),
            &indexed,
            &vm,
        )
        .expect("resolve");

    assert_eq!(
        outcome,
        crate::WatchOutcome::RunUpdate(UpdateScope::Paths {
            paths: HashSet::from([album]),
            media_type: None,
        })
    );
}

/// One synchronous pass returns its records, and ingest turns them into index
/// records without an entity index. This is the seam the daemon uses to own the
/// entity index itself.
#[test]
fn a_pass_and_its_ingest_need_no_logic_engine() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);

    // Load only: the pass below is the first one, so both roots are new.
    let engine = crate::MediaEngine::new(f.config.clone());
    let (snapshot, vm) = engine.load().expect("load");
    let discovery = snapshot.state.discover(&vm).expect("discovery");
    let recorder = Recorder::default();

    let outcome = engine
        .run_discovered(
            &snapshot.state,
            &discovery,
            &UpdateScope::All { media_type: None },
            ForceMode::Force,
            None,
            &recorder,
        )
        .expect("pass");
    let mut ingested: Vec<String> = engine
        .ingest(&outcome)
        .expect("ingest")
        .map(|parsed| parsed.entity.id)
        .collect();
    ingested.sort();

    assert_eq!(ingested, ["Artist - A", "Artist - B"]);
    assert_eq!(outcome.result.added, 2);

    let mut scanned: Vec<String> = engine
        .scan_locks()
        .expect("scan")
        .map(|parsed| parsed.entity.id)
        .collect();
    scanned.sort();
    assert_eq!(scanned, ingested, "a scan sees the locks the pass wrote");
}

/// A scan reads each lock when the caller asks for it, so a lock deleted after
/// the iterator exists is skipped instead of being held in memory.
#[test]
fn scan_locks_reads_one_lock_at_a_time() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);

    let engine = crate::MediaEngine::new(f.config.clone());
    let (snapshot, vm) = engine.load().expect("load");
    let discovery = snapshot.state.discover(&vm).expect("discovery");
    engine
        .run_discovered(
            &snapshot.state,
            &discovery,
            &UpdateScope::All { media_type: None },
            ForceMode::Force,
            None,
            &Recorder::default(),
        )
        .expect("pass");

    let mut scan = engine.scan_locks().expect("scan");
    assert!(scan.next().is_some(), "the first lock is read");

    // Remove the locks after the iterator exists. A scan that collected every
    // record up front would still yield the remaining one.
    let state = engine.state().expect("state");
    for root in &state.roots {
        let path = datamile_lock::lock_path(&root.dir, &root.media_type);
        if path.exists() {
            std::fs::remove_file(&path).expect("remove lock");
        }
    }

    assert!(scan.next().is_none(), "the scan sees the deleted locks");
}

/// A pass with a media type the loaded state does not know fails before the
/// first record, so the index never takes half a pass.
#[test]
fn ingest_refuses_a_missing_schema_before_the_first_record() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);

    let engine = crate::MediaEngine::new(f.config.clone());
    let (snapshot, vm) = engine.load().expect("load");
    let discovery = snapshot.state.discover(&vm).expect("discovery");
    let mut outcome = engine
        .run_discovered(
            &snapshot.state,
            &discovery,
            &UpdateScope::All { media_type: None },
            ForceMode::Force,
            None,
            &Recorder::default(),
        )
        .expect("pass");

    // Pretend the pass compiled a root for a media type the state never
    // declared.
    let compiled = outcome.compiled.remove(0);
    let mut lock = compiled.lock.clone();
    lock.media_type = "nope".to_string();
    outcome
        .compiled
        .push(crate::compiler::CompiledRoot { lock, ..compiled });

    let error = engine
        .ingest(&outcome)
        .err()
        .expect("a missing schema must fail");
    assert!(
        error.to_string().contains("no schema for 'nope'"),
        "{error}"
    );
}
