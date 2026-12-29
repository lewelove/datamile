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

use datamile_lock::{EntityKey, Step};
use datamile_logic::LogicManifest;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::compiler::compile_root;
use crate::deps::{MediaShared, UpdateScope};
use crate::lua_vm::{EvaluatedDomainData, MediaVm};
use crate::schema::{
    Discovery, MediaManifest, discover_roots, read_media_manifest, validate_media_schema,
};
use crate::stat::{FileStat, load_state, walk_files};
use crate::state::{MediaState, open_engine, state_path};
use crate::update::{ForceMode, PassResult, UpdateEvent, run_local, run_update};

fn engine_and_data(config_path: &Path) -> (MediaVm, EvaluatedDomainData) {
    let content = std::fs::read_to_string(config_path).expect("read config");
    if !content.contains("config(") {
        let with_default =
            format!("d.config({{ mpd = {{ enabled = false }} }})\n{content}");
        write(config_path, &with_default);
    }
    let mut engine = MediaVm::new().expect("engine");
    let evaluated = engine
        .evaluate_config(config_path)
        .expect("evaluate config");
    (engine, evaluated)
}

fn engine_for(config_path: &Path) -> MediaVm {
    engine_and_data(config_path).0
}

/// Validates a schema with no logic declarations attached.
fn validate_schema_alone(media: &MediaManifest) -> anyhow::Result<()> {
    validate_media_schema(media)
}

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mkdir");
    }
    std::fs::write(path, content).expect("write");
}

/// Album DSL used by most tests. `external` is read from outside the root so
/// the dependency graph has something to trigger on.
fn album_dsl(lib: &Path, cache: &Path, external: &Path) -> String {
    format!(
        r#"
d.config({{
    storage = {{ cache = "{cache}" }},
    mpd = {{ enabled = false }},
}})

local function image_file(dir, name)
    local path = d.fs.joinpath(dir, name)
    return d.fs.exists(path) and path or nil
end

local track = d.node("track", {{
    select = function(ctx)
        return d.fs.files(ctx.path, {{ ext = "flac", paths_only = true }})
    end,
}})
track.tag("title", function(ctx) return ctx.location.path end)
track.info("tracknumber", function(ctx)
    return d.str.leading_int(ctx.location.path)
end)
track.info("duration_ms", function(_ctx) return 60000 end)

local bonus = d.node("bonus", {{
    select = function(_ctx) return {{ {{ title = "Virtual" }} }} end,
}})
bonus.tag("title", function(ctx) return ctx.item.title end)

local album = d.media("album", {{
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
album.info("owned", function(_ctx) return true end)
album.image("main", function(ctx)
    return {{
        edit = {{ fit = {{ "crop", 32, 32 }}, filter = "lanczos" }},
        sources = {{ image_file(ctx.path, "cover.png") }}
    }}
end)
"#,
        cache = cache.display(),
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
}

fn fixture() -> Fixture {
    let root = TempDir::new().expect("temp");
    let config_dir = root.path().join("config");
    let lib = root.path().join("library");
    let cache = root.path().join("cache");
    let external = root.path().join("external");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::create_dir_all(&lib).expect("lib");
    std::fs::create_dir_all(&external).expect("external");
    write(&external.join("genre.toml"), "genre = \"Rock\"\n");

    let config = config_dir.join("init.lua");
    write(&config, &album_dsl(&lib, &cache, &external));

    Fixture {
        _root: root,
        config,
        lib,
        cache,
    }
}

fn media_state(f: &Fixture) -> (MediaState, LogicManifest) {
    let (engine, _evaluated) = engine_and_data(&f.config);
    let media = read_media_manifest(&engine).expect("media manifest");
    validate_media_schema(&media).expect("schema");
    let roots = discover_roots(&engine, &media).expect("discovery").roots;
    let inits = crate::schema::media_inits(&media).expect("media inits");

    let state = MediaState {
        config_path: f.config.clone(),
        config_dir: f.config.parent().expect("dir").to_path_buf(),
        cache_root: f.cache.clone(),
        media,
        inits,
        roots,
        mpd: datamile_mpd::MpdConfig {
            music_directory: Some(f.lib.to_string_lossy().to_string()),
            ..datamile_mpd::MpdConfig::default()
        },
        compiler_jobs: None,
    };

    (state, _evaluated.manifest)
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

/// A node target outside the entity dir keeps an absolute path and is
/// recorded as a dependency so the watcher sees it change.
#[test]
fn compile_records_an_outside_node_as_a_dependency() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    write(&f.lib.join("shared.flac"), "audio");
    write(
        &f.config,
        &format!(
            r#"
d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
local item = d.node("item", {{
    select = function(ctx) return {{ ctx.path .. "/../shared.flac" }} end,
}})
local album = d.media("album", {{
    init = "{lib}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return d.fs.read_toml(ctx.path .. "/album.toml").album end,
    nodes = {{ "item" }},
}})
"#,
            cache = f.cache.display(),
            lib = f.lib.display(),
        ),
    );

    let engine = engine_for(&f.config);
    let compiled = compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None)
        .expect("compile");
    let outside = f.lib.join("shared.flac").canonicalize().expect("canon");

    assert!(
        compiled.dependencies.contains(&outside),
        "expected {outside:?} in {:?}",
        compiled.dependencies
    );
}

/// A root without `init` and its functions is refused before discovery.
#[test]
fn schema_rejects_missing_init_and_functions() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.media("broken", {})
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
        d.media("broken", { init = "/tmp" })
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

/// A logic declaration that reads an undeclared media type is refused.
#[test]
fn schema_rejects_unknown_logic_media() {
    let logic: LogicManifest = serde_json::from_value(json!({
        "filters": { "movies": { "reads": "movie.tags" } }
    }))
    .expect("logic manifest");

    let err = logic
        .validate_reads(&["album".to_string(), "book".to_string()])
        .expect_err("unknown media must fail");
    assert!(err.to_string().contains("movie"), "unexpected: {err}");
}

/// A logic unit with no reads never applies, so Phase 0 refuses it.
#[test]
fn schema_rejects_a_logic_unit_without_media() {
    let logic: LogicManifest = serde_json::from_value(json!({
        "filters": { "x": { "reads": [] } }
    }))
    .expect("logic manifest");

    let err = logic
        .validate_reads(&["album".to_string(), "book".to_string()])
        .expect_err("an empty read list must fail");
    assert!(
        err.to_string().contains("must declare at least one read"),
        "unexpected: {err}"
    );
}

/// Two roots with one name are refused, so the name stays a unique key.
#[test]
fn schema_rejects_duplicate_root_names() {
    let media: MediaManifest = serde_json::from_value(json!({
        "roots_order": ["album", "album"],
        "roots": {
            "album": { "init": "/tmp", "has_select": true, "has_id": true }
        }
    }))
    .expect("media manifest");

    let err = validate_schema_alone(&media).expect_err("duplicate names must fail");
    let message = err.to_string();
    assert!(message.contains("album"), "unexpected: {message}");
    assert!(message.contains("twice"), "unexpected: {message}");
}

/// A declared node that no media root lists can never compile, so Phase 0
/// refuses it instead of leaving a dead declaration in the config.
#[test]
fn schema_rejects_an_unattached_node() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.node("orphan", { select = function() return {} end })
        d.media("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end
        })
        "#,
    );
    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    let err = validate_schema_alone(&media).expect_err("unattached node must fail");
    let message = err.to_string();
    assert!(message.contains("d.node 'orphan'"), "unexpected: {message}");
    assert!(message.contains("not attached"), "unexpected: {message}");
}

/// Every declared node name reaches Rust, so Phase 0 can tell an attached
/// node from a dead declaration.
#[test]
fn media_manifest_lists_every_declared_node() {
    let dir = TempDir::new().expect("temp");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.node("track", { select = function() return {} end })
        d.node("orphan", { select = function() return {} end })
        d.media("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end,
            nodes = { "track" }
        })
        "#,
    );
    let engine = engine_for(&config);
    let media = read_media_manifest(&engine).expect("manifest");

    assert_eq!(
        media.declared_nodes,
        vec!["orphan".to_string(), "track".to_string()]
    );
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
            d.media("album", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end
            }})
            d.media("book", {{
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
    let discovery = discover_roots(&engine, &media).expect("shared dir ok");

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
            d.media("movie", {{
                init = "{lib}",
                select = function(dir) return d.fs.roots(dir, "movie.toml") end,
                id = function() return "m" end
            }})
            d.media("album", {{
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
    let discovery = discover_roots(&engine, &media).expect("nesting ok");

    assert_eq!(discovery.roots.len(), 2);
    assert_eq!(discovery.roots[0].media_type, "movie");
    assert_eq!(discovery.roots[1].media_type, "album");
}

/// The index records the entity root and every node location as absolute
/// paths, with the steps from the root to the owning node.
#[test]
fn locations_include_the_root_and_absolute_node_paths() {
    let (f, lock, media) = compiled_album();
    let vm = engine_for(&f.config);
    let schema = media.roots.get("album").expect("album schema");
    let dir = lock["album"]["location"]["path"]
        .as_str()
        .expect("entity dir");
    let node = lock["album"]["nodes"]["track"][0]["location"]["path"]
        .as_str()
        .expect("track path");

    let parsed =
        crate::ingest::parse_lock("album", Arc::from(lock.to_string()), schema, &vm)
            .expect("parse")
            .expect("entity");

    assert_eq!(parsed.entity.path, PathBuf::from(dir));
    assert_eq!(parsed.entity.locations.len(), 2);
    assert_eq!(parsed.entity.locations[0].path, PathBuf::from(dir));
    assert_eq!(parsed.entity.locations[0].steps, Vec::<Step>::new());
    assert_eq!(parsed.entity.locations[1].path, PathBuf::from(node));
    assert_eq!(
        parsed.entity.locations[1].steps,
        vec![
            Step::Key("nodes".to_string()),
            Step::Key("track".to_string()),
            Step::Index(1),
        ]
    );
}

/// A node outside the entity dir keeps its absolute path in the location list,
/// so no caller joins it with the entity root.
#[test]
fn locations_keep_an_outside_node_absolute() {
    let (f, mut lock, media) = compiled_album();
    let vm = engine_for(&f.config);
    let schema = media.roots.get("album").expect("album schema");
    let outside = "/elsewhere/02.flac";
    lock["album"]["nodes"]["track"][0]["location"]["path"] = json!(outside);

    let parsed =
        crate::ingest::parse_lock("album", Arc::from(lock.to_string()), schema, &vm)
            .expect("parse")
            .expect("entity");

    assert_eq!(parsed.entity.locations[1].path, PathBuf::from(outside));
}

/// The lock error inside an ingest error chain.
fn lock_error(error: &anyhow::Error) -> &datamile_lock::LockError {
    error
        .downcast_ref::<datamile_lock::LockError>()
        .expect("the cause is a lock error")
}

/// A root location that is not an absolute dir cannot be indexed, because
/// its paths would be guesses.
///
/// A missing location and a `file` kind fail as `Shape`. A relative path fails
/// as `RelativeLocation`. This catches an ingest that indexes a root without
/// an absolute directory or reports the wrong class.
#[test]
fn lock_without_an_absolute_dir_location_is_refused() {
    let (f, _lock, media) = compiled_album();
    let vm = engine_for(&f.config);
    let schema = media.roots.get("album").expect("album schema");

    let shape_cases = [
        r#"{"album":{"id":"x"}}"#,
        r#"{"album":{"id":"x","location":{"kind":"file","path":"/lib/a"}}}"#,
    ];
    for raw in shape_cases {
        let Err(error) = crate::ingest::parse_lock("album", Arc::from(raw), schema, &vm)
        else {
            panic!("a lock without an absolute dir must not index: {raw}");
        };
        let cause = lock_error(&error);
        assert!(
            matches!(cause, datamile_lock::LockError::Shape(_)),
            "{raw}: {cause:?}"
        );
    }

    let relative =
        r#"{"album":{"id":"x","location":{"kind":"dir","path":"relative/a"}}}"#;
    let Err(error) = crate::ingest::parse_lock("album", Arc::from(relative), schema, &vm)
    else {
        panic!("a relative root must not index");
    };
    assert!(
        matches!(
            lock_error(&error),
            datamile_lock::LockError::RelativeLocation(_)
        ),
        "{error:?}"
    );
}

/// The stored-lock ingest keeps `Parse` for bad JSON text, `Shape` for a bad
/// lock field, and skips a lock whose envelope names another media type.
///
/// This catches a stored lock that loses its error class before the app sees
/// it or a foreign Media lock that fails the ingest.
#[test]
fn stored_lock_ingest_keeps_parse_shape_and_media_mismatch() {
    let (f, _lock, media) = compiled_album();
    let vm = engine_for(&f.config);
    let schema = media.roots.get("album").expect("album schema");

    let Err(parse_error) =
        crate::ingest::parse_lock("album", Arc::from("{ not json"), schema, &vm)
    else {
        panic!("invalid JSON text must fail the ingest");
    };
    assert!(
        matches!(lock_error(&parse_error), datamile_lock::LockError::Parse(_)),
        "{parse_error:?}"
    );

    let bad_id = r#"{"album":{"id":"","location":{"kind":"dir","path":"/lib/A"}}}"#;
    let Err(shape_error) =
        crate::ingest::parse_lock("album", Arc::from(bad_id), schema, &vm)
    else {
        panic!("a bad lock field must fail the ingest");
    };
    assert!(
        matches!(lock_error(&shape_error), datamile_lock::LockError::Shape(_)),
        "{shape_error:?}"
    );

    let other_media = r#"{"vinyl":{"id":"y","location":{"kind":"dir","path":"/lib/B"}}}"#;
    let skipped = crate::ingest::parse_lock("album", Arc::from(other_media), schema, &vm)
        .expect("a lock that names another media type is skipped");
    assert!(skipped.is_none());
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
        d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})
        -- A config global a hook may overwrite or delete.
        FOO = "config"
        -- A nested config table; a hook that changes it needs a new VM.
        SHARED = {{ broken = false }}
        local album = d.media("album", {{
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

impl Recorder {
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
    let outcome = run_update(shared, &state, &discovery, scope, force, None, &|event| {
        recorder.event(event);
    })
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

/// A scoped pass counts only its scoped roots, emits one unchanged outcome for
/// a clean root, and leaves a root outside the scope out of the stream.
///
/// The failure this catches is a pass that reports an out-of-scope root or
/// omits a clean root outcome.
#[test]
fn scoped_pass_counts_and_emits_only_scoped_roots() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    let shared = shared_for(&f);
    pass(&shared, &UpdateScope::All, ForceMode::Force);

    let dir_a = f.lib.join("A").canonicalize().expect("canonical A");
    let scope = UpdateScope::Entities(BTreeSet::from([EntityKey {
        media_type: "album".to_string(),
        dir: dir_a.clone(),
    }]));
    let (result, events) = pass(&shared, &scope, ForceMode::Preserve);

    assert_eq!(result.discovered, 1);
    assert_eq!(result.unchanged, 1);
    assert_eq!(
        events.first(),
        Some(&UpdateEvent::Started {
            discovered: 1,
            dirty: 0,
        })
    );
    assert!(events.iter().any(|event| matches!(
        event,
        UpdateEvent::Unchanged { dir, .. } if dir == &dir_a
    )));
    assert!(!events.iter().any(|event| matches!(
        event,
        UpdateEvent::Unchanged { dir, .. } if dir.ends_with("B")
    )));
}

/// A removal-scope pass reports zero roots in scope and zero dirty roots,
/// removes the vanished root, and still compiles an affected root.
///
/// The failure this catches is a removal pass that claims roots to compile or
/// drops the work for an affected root and its removal event.
#[test]
fn removal_scope_pass_reports_zero_discovered_and_dirty() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    make_album(&f.lib, "B", &["01.flac"]);
    let shared = shared_for(&f);
    pass(&shared, &UpdateScope::All, ForceMode::Force);

    let dir_a = f.lib.join("A").canonicalize().expect("canonical A");
    let dir_b = f.lib.join("B").canonicalize().expect("canonical B");
    std::fs::remove_dir_all(&dir_a).expect("remove A");
    write(
        &f.lib.join("B/album.toml"),
        "album = \"B changed\"\nalbumartist = \"Artist\"\n",
    );
    let scope = UpdateScope::Removal {
        paths: HashSet::from([dir_a.clone(), dir_b.clone()]),
    };
    let (result, events) = pass(&shared, &scope, ForceMode::Preserve);

    assert_eq!(result.discovered, 0);
    assert_eq!(result.removed, 1);
    assert_eq!(result.updated, 1);
    assert_eq!(
        events.first(),
        Some(&UpdateEvent::Started {
            discovered: 0,
            dirty: 0,
        })
    );
    assert!(events.iter().any(|event| matches!(
        event,
        UpdateEvent::Updated { media_type, dir, .. }
            if media_type == "album" && dir == &dir_b
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        UpdateEvent::Removed { media_type, dir }
            if media_type == "album" && dir == &dir_a
    )));
}

/// A media-root state load failure is emitted after `Started` with no dir, and
/// the pass still counts the failure.
///
/// The failure this catches is a failure event emitted before `Started` or a
/// failure that does not reach the counts.
#[test]
fn state_load_failure_is_emitted_after_started_without_a_dir() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let shared = shared_for(&f);
    pass(&shared, &UpdateScope::All, ForceMode::Force);

    std::fs::write(state_file(&f, "album", &f.lib), "not json").expect("corrupt state");
    let (result, events) = pass(&shared, &UpdateScope::All, ForceMode::Preserve);

    assert_eq!(result.failed, 1);
    assert!(matches!(events.first(), Some(UpdateEvent::Started { .. })));
    assert!(matches!(
        events.get(1),
        Some(UpdateEvent::Failed {
            media_type,
            dir: None,
            ..
        }) if media_type == "album"
    ));
}

/// A failure before a pass starts returns an error before the callback runs.
///
/// The failure this catches is a pre-pass failure reported as a successful
/// pass result.
#[test]
fn prepass_failure_returns_an_error() {
    let shared = Arc::new(MediaShared::default());
    let result = run_local(&shared, ForceMode::Preserve, None, &|_event| {});

    assert_eq!(
        result
            .expect_err("a missing media state must fail")
            .to_string(),
        "Media state is not loaded"
    );
}

/// A failure that stops a started pass emits one whole-pass Failed event and
/// then Finished with counts that match the stream.
///
/// The failure this catches is a fatal record step that reports no failure
/// event or closes the stream with the wrong counts.
#[test]
fn fatal_record_failure_aborts_the_pass_with_failed_events() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let shared = shared_for(&f);
    let shared_for_lock = Arc::clone(&shared);
    let poison_thread = std::thread::spawn(move || {
        let _guard = shared_for_lock
            .external_index
            .write()
            .expect("external index write lock");
        panic!("poison the external index lock");
    });
    assert!(poison_thread.join().is_err());

    let recorder = Recorder::default();
    let result = run_local(&shared, ForceMode::Force, None, &|event| {
        recorder.event(event);
    })
    .expect("aborted pass still returns its counts");
    let events = recorder.events.into_inner().expect("events");

    assert_eq!(result.discovered, 1);
    assert_eq!(result.added, 1);
    assert_eq!(result.failed, 1);
    assert!(matches!(
        events.first(),
        Some(UpdateEvent::Started {
            discovered: 1,
            dirty: 1
        })
    ));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, UpdateEvent::Added { .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        UpdateEvent::Failed {
            media_type,
            dir: None,
            error,
        } if media_type == "-" && !error.is_empty()
    )));
    assert!(matches!(
        events.last(),
        Some(UpdateEvent::Finished {
            discovered: 1,
            added: 1,
            updated: 0,
            unchanged: 0,
            removed: 0,
            failed: 1,
        })
    ));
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
    run_update(
        &shared,
        &state,
        &discovery,
        &UpdateScope::All,
        ForceMode::Force,
        Some(1),
        &|event| {
            recorder.event(event);
        },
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
    let outcome = run_update(
        &shared,
        &state,
        &discovery,
        &UpdateScope::All,
        ForceMode::Force,
        Some(1),
        &|event| {
            recorder.event(event);
        },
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
                files: crate::stat::RootStateFiles {
                    files,
                    missing: BTreeSet::new(),
                },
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

/// A vanished watcher target reconciles as a removal in an Entity key scope.
#[test]
fn entities_scope_reports_a_removed_target_as_a_removal() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let shared = shared_for(&f);
    pass(&shared, &UpdateScope::All, ForceMode::Force);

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
                            files: crate::stat::RootStateFiles {
                                files,
                                missing: BTreeSet::new(),
                            },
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
            d.media("album", {{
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
    let err = discover_roots(&engine, &media).expect_err("nesting must fail");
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
            d.media("album", {{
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
    let discovery = discover_roots(&engine, &media).expect("pruned discovery");

    assert_eq!(discovery.roots.len(), 1, "only the outer entity is a root");
}

/// A media type name is used as a path segment, so the character set is
/// restricted.
#[test]
fn schema_rejects_unsafe_media_type_names() {
    let media: MediaManifest = serde_json::from_value(json!({
        "roots_order": ["Albums/../x"],
        "roots": {
            "Albums/../x": { "init": "/tmp", "has_select": true, "has_id": true }
        }
    }))
    .expect("media manifest");

    let err = validate_schema_alone(&media).expect_err("unsafe names must fail");
    assert!(err.to_string().contains("[a-z0-9_]+"), "unexpected: {err}");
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
                local item = d.node("item", {{
                    select = function(_ctx) return {{}} end,
                    sort = {value},
                }})
                d.media("album", {{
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
        local sorted = d.node("sorted", {
            select = function(_ctx) return {} end,
            sort = function() return nil end,
        })
        d.node("plain", { select = function(_ctx) return {} end })
        d.media("album", {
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
    run_update(
        &engine.shared(),
        &snapshot.state,
        &discovery,
        &UpdateScope::All,
        ForceMode::Force,
        None,
        &|_event| {},
    )
    .expect("pass");

    let indexed = engine
        .scan_locks(&vm)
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

    pass(&shared, &UpdateScope::All, ForceMode::Force);
    let file = state_file(&f, "album", &f.lib);
    let before = std::fs::read(&file).expect("state file");

    pass(&shared, &UpdateScope::All, ForceMode::Preserve);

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
/// so only the indexed key can say what vanished. The caller gets a removal
/// scope that carries the removed dir.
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
        crate::WatchOutcome::RunUpdate(UpdateScope::Removal {
            paths: HashSet::from([album]),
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

    let outcome = run_update(
        &engine.shared(),
        &snapshot.state,
        &discovery,
        &UpdateScope::All,
        ForceMode::Force,
        None,
        &|event| {
            recorder.event(event);
        },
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
        .scan_locks(&vm)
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
    run_update(
        &engine.shared(),
        &snapshot.state,
        &discovery,
        &UpdateScope::All,
        ForceMode::Force,
        None,
        &|_event| {},
    )
    .expect("pass");

    let mut scan = engine.scan_locks(&vm).expect("scan");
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
    let mut outcome = run_update(
        &engine.shared(),
        &snapshot.state,
        &discovery,
        &UpdateScope::All,
        ForceMode::Force,
        None,
        &|_event| {},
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

/// A configuration-only load skips Media schema validation and discovery,
/// while a discovered load runs both after the configuration sequence.
///
/// This catches a config-only command that walks media roots or rejects a
/// schema it never uses.
#[test]
fn config_only_load_skips_media_schema_and_discovery() {
    let dir = TempDir::new().expect("temp dir");
    let config = dir.path().join("init.lua");
    write(
        &config,
        r#"
        d.config({ mpd = { enabled = false } })
        d.media("album", {
            init = "missing-directory",
            id = function() return "x" end,
        })
        "#,
    );

    crate::load::load_config_only(&config)
        .expect("config-only load ignores media schema");

    let error = crate::load::load_discovered(&config)
        .err()
        .expect("discovered load validates the media schema");
    assert!(error.to_string().contains("select"), "{error}");
}

/// A leading tilde in `init` expands to the home directory and canonicalizes.
///
/// This catches discovery that treats `~` as a plain relative path.
#[test]
fn discovery_accepts_a_tilde_init() {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    if !home.is_dir() {
        return;
    }

    let dir = TempDir::new().expect("temp dir");
    let config = dir.path().join("config/init.lua");
    write(
        &config,
        r#"
        d.config({ mpd = { enabled = false } })
        d.media("album", {
            init = "~",
            select = function() return {} end,
            id = function() return "x" end,
        })
        "#,
    );

    let loaded = crate::load::load_discovered(&config).expect("tilde init must load");
    assert_eq!(
        loaded.state.init_dirs(),
        vec![home.canonicalize().expect("canonical home")]
    );
}

/// Selected roots canonicalize before deduplication, so symlink aliases of one
/// directory collapse to one root.
///
/// This catches a discovery set that keeps two entries for one real path.
#[test]
fn discovery_canonicalizes_selected_roots_before_dedup() {
    let dir = TempDir::new().expect("temp dir");
    let library = dir.path().join("library");
    let root = library.join("A");
    std::fs::create_dir_all(&root).expect("library root");
    std::os::unix::fs::symlink(&root, library.join("alias")).expect("symlink root");
    let config = dir.path().join("config/init.lua");
    write(
        &config,
        &format!(
            r#"
            d.config({{ mpd = {{ enabled = false }} }})
            d.media("album", {{
                init = "{}",
                select = function(dir)
                    return {{ dir .. "/alias", dir .. "/A" }}
                end,
                id = function() return "x" end,
            }})
            "#,
            library.display()
        ),
    );

    let loaded = crate::load::load_discovered(&config).expect("discovery");
    assert_eq!(loaded.state.roots.len(), 1);
    assert_eq!(
        loaded.state.roots[0].dir,
        root.canonicalize().expect("canonical root")
    );
}

/// A physical Node context path equals its canonical Location path, and a
/// virtual Node inherits the parent canonical path.
///
/// This catches a context that keeps a raw item path or copies a raw parent
/// path into a virtual Node.
#[test]
fn node_context_path_is_canonical_and_virtual_inherits_parent() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    write(
        &f.config,
        &format!(
            r#"
            d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
            local item = d.node("item", {{
                select = function(ctx) return {{ ctx.path .. "/01.flac" }} end,
            }})
            item.tag("seen_path", function(ctx) return ctx.path end)
            local virt = d.node("virt", {{
                select = function() return {{ {{}} }} end,
            }})
            virt.tag("seen_path", function(ctx) return ctx.path end)
            local album = d.media("album", {{
                init = "{}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end,
                nodes = {{ "item", "virt" }},
            }})
            "#,
            f.cache.display(),
            f.lib.display()
        ),
    );

    let engine = engine_for(&f.config);
    let compiled = compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None)
        .expect("compile");
    let lock: Value = serde_json::from_str(&compiled.lock_json).expect("json");
    let root = f
        .lib
        .join("A")
        .canonicalize()
        .expect("canonical entity root");

    let item = &lock["album"]["nodes"]["item"][0];
    let location = item["location"]["path"].clone();
    assert_eq!(location, json!(root.join("01.flac").to_string_lossy()));
    assert_eq!(item["tags"]["seen_path"], location);

    let virt = &lock["album"]["nodes"]["virt"][0];
    assert!(virt.get("location").is_none());
    assert_eq!(virt["tags"]["seen_path"], json!(root.to_string_lossy()));
}

/// Ingest canonicalizes stored Entity and image source paths before keeping
/// them in the record and the owner lookup.
///
/// This catches a stored symlink alias that leaks into the index key or the
/// image rebuild source.
#[test]
fn ingest_canonicalizes_entity_location_and_image_source() {
    let (f, _lock, media) = compiled_album();
    let vm = engine_for(&f.config);
    let schema = media.roots.get("album").expect("album schema");
    let root = f.lib.join("A");
    let real_root = root.canonicalize().expect("canonical entity root");
    let link = f.lib.join("alias");
    std::os::unix::fs::symlink(&root, &link).expect("symlink entity root");
    let cover = root.join("cover.png");
    write(&cover, "image bytes");
    let link_cover = f.lib.join("cover-link.png");
    std::os::unix::fs::symlink(&cover, &link_cover).expect("symlink cover");

    let raw = format!(
        r#"{{"album":{{"id":"x","location":{{"kind":"dir","path":"{}"}},"images":{{"main":[{{"address":"abc","width":1,"height":1,"source":{{"file":{{"path":"{}","byte_size":1,"mtime":1}}}}}}]}}}}}}"#,
        link.display(),
        link_cover.display()
    );
    let parsed = crate::ingest::parse_lock("album", Arc::from(raw), schema, &vm)
        .expect("parse")
        .expect("entity");

    assert_eq!(parsed.entity.path, real_root);
    assert_eq!(parsed.entity.locations[0].path, real_root);
    assert_eq!(
        parsed.images[0].source,
        cover.canonicalize().expect("canonical cover")
    );
}

/// Configuration evaluation and a required chunk read relative `d.fs` paths
/// from the canonical configuration directory.
///
/// This catches a config load that leaves the VM working directory at the
/// process directory.
#[test]
fn config_evaluation_resolves_relative_reads_from_the_config_dir() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let config_dir = f.config.parent().expect("config dir");
    write(&config_dir.join("config-note.txt"), "config");
    write(
        &config_dir.join("helper.lua"),
        r#"
        local note = d.fs.read("config-note.txt")
        return note .. "-helper"
        "#,
    );
    write(
        &f.config,
        &format!(
            r#"
            d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
            local loaded = d.fs.read("config-note.txt") .. "|" .. require("helper")
            local album = d.media("album", {{
                init = "{}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end,
            }})
            album.tag("loaded", function() return loaded end)
            "#,
            f.cache.display(),
            f.lib.display()
        ),
    );

    let engine = engine_for(&f.config);
    let compiled = compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None)
        .expect("compile");
    let lock: Value = serde_json::from_str(&compiled.lock_json).expect("json");
    assert_eq!(
        lock["album"]["tags"]["loaded"],
        json!("config|config-helper")
    );
}

/// Media root `select` runs with the canonical `init` directory as its working
/// directory, so a relative `d.fs.abspath` resolves from it.
///
/// This catches discovery that runs `select` from the process directory.
#[test]
fn media_root_select_runs_from_the_canonical_init_dir() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    write(
        &f.config,
        &format!(
            r#"
            d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
            local album = d.media("album", {{
                init = "{}",
                select = function() return {{ d.fs.abspath("A") }} end,
                id = function() return "a" end,
            }})
            "#,
            f.cache.display(),
            f.lib.display()
        ),
    );

    let (state, _) = media_state(&f);
    assert_eq!(state.roots.len(), 1);
    assert_eq!(
        state.roots[0].dir,
        f.lib.join("A").canonicalize().expect("canonical root")
    );
}

/// Root and Node hooks read relative `d.fs` paths from the canonical Entity
/// root, including a Node whose file lives in a subdirectory.
///
/// This catches a Node scope that sets its working directory to the Node file
/// or leaves the root scope's base behind.
#[test]
fn entity_and_node_hooks_read_from_the_entity_root() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    write(&f.lib.join("A/note.txt"), "root");
    write(&f.lib.join("A/sub/note.txt"), "sub");
    write(&f.lib.join("A/sub/track.flac"), "audio");
    write(
        &f.config,
        &format!(
            r#"
            d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
            local track = d.node("track", {{
                select = function() return {{ d.fs.abspath("sub/track.flac") }} end,
            }})
            track.tag("note", function() return d.fs.read("note.txt") end)
            local album = d.media("album", {{
                init = "{}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end,
                nodes = {{ "track" }},
            }})
            album.tag("note", function() return d.fs.read("note.txt") end)
            "#,
            f.cache.display(),
            f.lib.display()
        ),
    );

    let engine = engine_for(&f.config);
    let compiled = compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None)
        .expect("compile");
    let lock: Value = serde_json::from_str(&compiled.lock_json).expect("json");
    let root = f
        .lib
        .join("A")
        .canonicalize()
        .expect("canonical entity root");

    assert_eq!(lock["album"]["tags"]["note"], json!("root"));
    let track = &lock["album"]["nodes"]["track"][0];
    assert_eq!(track["tags"]["note"], json!("root"));
    assert_eq!(
        track["location"]["path"],
        json!(root.join("sub/track.flac").to_string_lossy())
    );
}

/// Relative missing reads record canonical-prefix absolute paths in sorted
/// order.
///
/// This catches dependency paths that keep a relative or symlink form, or an
/// unsorted dependency list.
#[test]
fn relative_missing_reads_record_sorted_canonical_prefix_paths() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let external = f.lib.parent().expect("temp root").join("external");
    let canonical_external = external.canonicalize().expect("canonical external");
    std::os::unix::fs::symlink(&external, f.lib.join("ext-link")).expect("symlink");
    write(
        &f.config,
        &format!(
            r#"
            d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
            local album = d.media("album", {{
                init = "{}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end,
            }})
            album.tag("optional", function()
                d.fs.read_toml("../ext-link/zzz.toml")
                d.fs.read_toml("../ext-link/aaa.toml")
                return "checked"
            end)
            "#,
            f.cache.display(),
            f.lib.display()
        ),
    );

    let engine = engine_for(&f.config);
    let compiled = compile_root(&engine, "album", &f.lib.join("A"), &f.cache, None)
        .expect("compile");

    assert_eq!(
        compiled.dependencies,
        vec![
            canonical_external.join("aaa.toml"),
            canonical_external.join("zzz.toml"),
        ]
    );
}

/// A missing external read records its resolved absolute path, and the root
/// recompiles when that file first appears.
///
/// This catches a missing dependency that is forgotten after the pass, so a
/// later file creation never dirties the root.
#[test]
fn missing_external_dependency_recompiles_when_it_appears() {
    let f = fixture();
    make_album(&f.lib, "A", &["01.flac"]);
    let missing = f
        .lib
        .parent()
        .expect("temp root")
        .join("external/optional.toml");
    assert!(!missing.exists());
    write(
        &f.config,
        &format!(
            r#"
            d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
            local album = d.media("album", {{
                init = "{}",
                select = function(dir) return d.fs.roots(dir, "album.toml") end,
                id = function() return "a" end,
            }})
            album.tag("optional", function()
                local value = d.fs.read_toml("{}")
                return value and value.optional or "absent"
            end)
            "#,
            f.cache.display(),
            f.lib.display(),
            missing.display()
        ),
    );

    let shared = shared_for(&f);
    let (first, _) = pass(&shared, &UpdateScope::All, ForceMode::Force);
    assert_eq!(first.added, 1, "{first:?}");
    let lock = read_lock(&lock_path(&f.lib, "A"));
    assert_eq!(lock["album"]["tags"]["optional"], json!("absent"));

    let states = load_state(&state_file(&f, "album", &f.lib)).expect("state");
    let entry = states.values().next().expect("state entry");
    assert!(
        entry.missing.contains(&missing),
        "missing dependency recorded: {:?}",
        entry.missing
    );

    let (clean, _) = pass(&shared, &UpdateScope::All, ForceMode::Preserve);
    assert_eq!(clean.unchanged, 1, "{clean:?}");

    write(&missing, "optional = \"present\"\n");
    let (changed, _) = pass(&shared, &UpdateScope::All, ForceMode::Preserve);
    assert_eq!(
        changed.updated, 1,
        "a missing dependency appearing must recompile: {changed:?}"
    );
    let lock = read_lock(&lock_path(&f.lib, "A"));
    assert_eq!(lock["album"]["tags"]["optional"], json!("present"));
}
