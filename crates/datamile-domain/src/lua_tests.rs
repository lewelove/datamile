//! Contract of the media-agnostic Datamile Lua API: what `init.lua` may
//! declare, how it round-trips into Rust, and how logic is evaluated.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use datamile_lock::{LockFile, Step};
use datamile_logic::{BytecodeChunk, SortKey};
use datamile_mpd::{MpdCommand, ReplayGainMode, SeekDirection, SingleMode};
use serde_json::json;
use tempfile::TempDir;

use crate::action::{ActionInput, ActionLock, ResolvedActionTarget};
use crate::config::AllowedOrigin;
use crate::evaluate::{EvaluationRequest, evaluate_in_parallel};
use crate::lua_vm::MediaVm;
use crate::mpd_action::MpdHost;
use crate::worker_pool::PoolCost;

/// Reads a global from the isolated config environment.
///
/// A global `init.lua` or a callback wrote lives there, never in the real `_G`.
/// The chunk cannot return a value, so it hands the global to a host function
/// that stores it in the real globals for the test.
fn env_value<T: serde::de::DeserializeOwned>(engine: &MediaVm, name: &str) -> T {
    let capture = engine
        .lua
        .create_function(|lua, value: mlua::Value| {
            lua.globals().set("__TEST_ENV_VALUE", value)
        })
        .expect("capture function");
    engine
        .lua
        .globals()
        .set("__TEST_ENV_CAPTURE", capture)
        .expect("register capture");

    let code = format!("__TEST_ENV_CAPTURE({name})");
    datamile_stdlib::exec_in_env(&engine.lua, &code, "test")
        .expect("read the environment");

    let value: mlua::Value = engine
        .lua
        .globals()
        .get("__TEST_ENV_VALUE")
        .expect("captured value");
    let result = engine.decode(value).expect("convert the value");

    engine
        .lua
        .globals()
        .set("__TEST_ENV_CAPTURE", mlua::Value::Nil)
        .expect("remove the capture");
    engine
        .lua
        .globals()
        .set("__TEST_ENV_VALUE", mlua::Value::Nil)
        .expect("remove the captured value");

    result
}

impl MediaVm {
    /// Test helper: builds the Entity chunks and evaluates them.
    fn evaluate_json(
        &self,
        media_type: &str,
        raw_json: &str,
    ) -> anyhow::Result<datamile_logic::EvaluatedEntity> {
        let chunks = self.build_entity_chunks(media_type, raw_json)?;

        self.evaluate_logic_chunks(media_type, &chunks.reads)
    }
}

/// One batch request built from a Lock text and the test config.
fn request(engine: &MediaVm, media_type: &str, raw_json: &str) -> EvaluationRequest {
    let chunks = engine
        .build_entity_chunks(media_type, raw_json)
        .expect("build chunks");

    EvaluationRequest {
        media_type: Arc::from(media_type),
        read_chunks: chunks.reads,
    }
}

/// Writes `init.lua` into a fresh temp dir and returns a ready engine.
fn setup(init: &str) -> (TempDir, MediaVm, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("init.lua");
    fs::write(&path, init).expect("write init.lua");

    let engine = MediaVm::new().expect("engine");
    (dir, engine, path)
}

/// The canonical configuration directory that owns one test `init.lua`.
fn config_dir_of(path: &Path) -> PathBuf {
    path.parent()
        .expect("config directory")
        .canonicalize()
        .expect("canonical config directory")
}

/// One VM whose config refers to an existing canonical music directory.
struct MusicSetup {
    _dir: TempDir,
    engine: MediaVm,
    path: PathBuf,
    music: String,
}

/// Writes `init.lua` with `$MUSIC` replaced by a fresh music directory.
///
/// Tests that enable MPD need an existing absolute directory so the load can
/// canonicalize it. Without the directory the load fails before the action
/// runs, which would hide the behavior under test.
fn setup_music(init: &str) -> MusicSetup {
    let dir = TempDir::new().expect("temp dir");
    let music = dir.path().join("music");
    fs::create_dir_all(&music).expect("music dir");
    let music = music
        .canonicalize()
        .expect("canonical music dir")
        .to_string_lossy()
        .into_owned();
    let path = dir.path().join("init.lua");
    fs::write(&path, init.replace("$MUSIC", &music)).expect("write init.lua");

    let engine = MediaVm::new().expect("engine");
    MusicSetup {
        _dir: dir,
        engine,
        path,
        music,
    }
}

/// `d.fs.read_json` and `d.fs.read_toml` use the reader's format, not the
/// file extension. The host cache must not override the format the stdlib
/// chose, so a `.txt` file still parses as the caller asked.
#[test]
fn object_readers_follow_the_reader_format() {
    let dir = TempDir::new().expect("temp dir");
    let engine = MediaVm::with_cache_root(dir.path().join("cache")).expect("engine");
    let json_path = dir.path().join("payload.txt");
    fs::write(&json_path, r#"{"kind": "json"}"#).expect("write json");
    let toml_path = dir.path().join("more.txt");
    fs::write(&toml_path, "kind = \"toml\"\n").expect("write toml");

    let json = read_object(&engine, "read_json", &json_path);
    assert_eq!(json["kind"], json!("json"));

    let toml = read_object(&engine, "read_toml", &toml_path);
    assert_eq!(toml["kind"], json!("toml"));
}

/// The domain object readers return nil for a missing path and propagate a
/// canonicalization failure for an existing broken link.
///
/// This catches a broken image or object link that reads as a missing file.
#[test]
fn object_readers_fail_on_broken_symlink_and_return_nil_for_missing() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().expect("temp dir");
    let engine = MediaVm::with_cache_root(dir.path().join("cache")).expect("engine");
    let link = dir.path().join("broken.json");
    symlink(dir.path().join("missing.json"), &link).expect("broken link");

    for reader in ["read_json", "read_toml", "read_image"] {
        let error = engine
            .lua
            .load(format!("return d.fs.{reader}('{}')", link.display()))
            .eval::<mlua::Value>()
            .expect_err("a broken symlink must fail");
        assert!(
            error.to_string().contains(&link.display().to_string()),
            "{reader} error must name the path: {error}"
        );

        let missing: mlua::Value = engine
            .lua
            .load(format!(
                "return d.fs.{reader}('{}')",
                dir.path().join("absent.json").display()
            ))
            .eval()
            .expect("a missing path returns nil");
        assert!(matches!(missing, mlua::Value::Nil));
    }
}

/// Calls one object reader on `path` and returns its value as JSON.
fn read_object(engine: &MediaVm, reader: &str, path: &Path) -> serde_json::Value {
    let code = format!("return d.fs.{reader}('{}')", path.display());
    let value: mlua::Value = engine.lua.load(code).eval().expect("read the object");

    engine.decode(value).expect("convert the object")
}

/// Every declared section and key survives the Lua round-trip.
#[test]
fn config_reads_every_declared_section() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.config({
            storage = { cache = "/tmp/cache" },
            server = { host = "0.0.0.0", port = 9000 },
            mpd = { enabled = false },
            compiler = { jobs = 1 }
        })
        "#,
    );

    let eval = engine.evaluate_config(&path).expect("evaluate config");

    assert_eq!(eval.config.storage.cache, "/tmp/cache");
    assert_eq!(eval.config.server.host, "0.0.0.0");
    assert_eq!(eval.config.server.port, 9000);
    assert_eq!(eval.config.compiler.jobs, Some(1));
}

/// A worker count this machine cannot run fails the config load.
///
/// The alternative is a quiet reduction: the pass runs at the machine's limit
/// while the config says otherwise, and nothing reports the difference. The
/// message must name the count and the limit, so the user can fix the config
/// without guessing which machine limit was hit.
#[test]
fn a_worker_count_above_this_machine_fails_config_load() {
    let too_many = crate::config::available_threads() + 1;
    let (_dir, mut engine, path) = setup(&format!(
        "datamile.config({{ mpd = {{ enabled = false }}, compiler = {{ jobs = {too_many} }} }})"
    ));

    let err = engine
        .evaluate_config(&path)
        .err()
        .unwrap_or_else(|| panic!("jobs = {too_many} must fail"));
    let message = format!("{err:#}");

    assert!(message.contains(&too_many.to_string()), "{message}");
    assert!(
        message.contains(&crate::config::available_threads().to_string()),
        "{message}"
    );
}

/// Zero workers is a count no pool can run, so the config is refused instead of
/// leaving a pass that can never start. The message names the count and the
/// machine's limit, the same way a count above the limit does.
#[test]
fn a_worker_count_of_zero_fails_config_load() {
    let (_dir, mut engine, path) =
        setup("datamile.config({ mpd = { enabled = false }, compiler = { jobs = 0 } })");

    let err = engine
        .evaluate_config(&path)
        .err()
        .unwrap_or_else(|| panic!("jobs = 0 must fail"));
    let message = format!("{err:#}");

    assert!(message.contains("jobs is 0"), "{message}");
    assert!(
        message.contains(&crate::config::available_threads().to_string()),
        "{message}"
    );
}

/// A negative worker count fails with the same jobs rule as zero.
///
/// This catches a boundary that parses the value as unsigned and reports a
/// parser error instead of the shared jobs message.
#[test]
fn a_negative_worker_count_fails_config_load() {
    let (_dir, mut engine, path) =
        setup("datamile.config({ mpd = { enabled = false }, compiler = { jobs = -2 } })");

    let err = engine
        .evaluate_config(&path)
        .err()
        .unwrap_or_else(|| panic!("jobs = -2 must fail"));
    let message = format!("{err:#}");

    assert!(message.contains("jobs is -2"), "{message}");
    assert!(
        message.contains(&crate::config::available_threads().to_string()),
        "{message}"
    );
}

/// A bad MPD host fails the config load even when MPD is disabled.
///
/// This catches a host check that only runs when the connection is enabled.
#[test]
fn malformed_mpd_host_fails_config_load_even_when_disabled() {
    for (host, name) in [
        ("", "''"),
        ("bad host", "bad host"),
        ("mpd_host", "mpd_host"),
        ("[fd00::1]", "[fd00::1]"),
        ("127.0.0.1:6600", "127.0.0.1:6600"),
    ] {
        let (_dir, mut engine, path) = setup(&format!(
            "d.config({{ mpd = {{ enabled = false, host = \"{host}\" }} }})"
        ));

        let err = engine
            .evaluate_config(&path)
            .err()
            .unwrap_or_else(|| panic!("mpd.host '{host}' must be rejected"));

        let message = format!("{err:#}");
        assert!(message.contains("mpd.host"), "{message}");
        assert!(message.contains(name), "{message}");
    }

    for host in ["mpd.local", "127.0.0.1", "fd00::1"] {
        let (_dir, mut engine, path) = setup(&format!(
            "d.config({{ mpd = {{ enabled = false, host = \"{host}\" }} }})"
        ));
        engine
            .evaluate_config(&path)
            .unwrap_or_else(|err| panic!("mpd.host '{host}' must load: {err}"));
    }
}

/// `d.config` is closed: an option it does not declare is a typo, and the whole
/// config is refused instead of quietly carrying a key nothing reads.
#[test]
fn config_rejects_unknown_options() {
    for (declaration, name) in [
        ("custom = true", "custom"),
        (
            "storage = { cache = \"/tmp/cache\", retention = 3 }",
            "retention",
        ),
        ("server = { host = \"0.0.0.0\", tls = true }", "tls"),
        ("mpd = { port = 6600, password = \"x\" }", "password"),
        ("compiler = { jobs = 1, threads = 3 }", "threads"),
        ("manifest = { audio_extensions = { \"flac\" } }", "manifest"),
    ] {
        let (_dir, mut engine, path) = setup(&format!(
            "datamile.config({{ mpd = {{ enabled = false }}, {declaration} }})"
        ));

        let err = engine
            .evaluate_config(&path)
            .err()
            .unwrap_or_else(|| panic!("{declaration} must be rejected"));

        let message = format!("{err}");
        assert!(
            message.contains(name),
            "error for '{declaration}' must name '{name}': {message}"
        );
    }
}

/// An empty config still loads with every section at its default.
#[test]
fn config_defaults_apply_when_nothing_is_declared() {
    let (_dir, mut engine, path) = setup("");

    let eval = engine.evaluate_config(&path).expect("evaluate config");

    assert_eq!(eval.config.server.host, "127.0.0.1");
    assert_eq!(eval.config.server.port, 8000);
    assert_eq!(eval.config.storage.cache, "~/.cache/datamile");
    assert!(!eval.config.mpd.enabled);
}

/// An interface run function receives the context the caller passed.
#[test]
fn interface_runs_with_the_given_context() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.interface("probe", {
            label = "Probe",
            run = function(ctx) _G.PROBE_CTX = ctx.endpoint end
        })
        "#,
    );

    let eval = engine.evaluate_config(&path).expect("evaluate config");
    assert_eq!(eval.interfaces["probe"].label, "Probe");

    engine
        .execute_interface("probe", &json!({ "endpoint": "ws://local" }))
        .expect("interface must run");

    let seen: String = env_value(&engine, "PROBE_CTX");
    assert_eq!(seen, "ws://local");
}

/// Interface text fields must be strings, while absent text keeps its default.
///
/// This catches a loader that accepts `false` as the default label or a number
/// as a description instead of failing with the interface name.
#[test]
fn interface_text_fields_require_strings() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.interface("named", {
            run = function(_ctx) end
        })
        datamile.interface("described", {
            label = "Described",
            description = "Probe interface",
            run = function(_ctx) end
        })
        "#,
    );

    let eval = engine.evaluate_config(&path).expect("evaluate config");
    assert_eq!(eval.interfaces["named"].label, "named");
    assert!(eval.interfaces["named"].description.is_none());
    assert_eq!(eval.interfaces["described"].label, "Described");
    assert_eq!(
        eval.interfaces["described"].description.as_deref(),
        Some("Probe interface")
    );

    for (name, declaration) in [
        (
            "bad_label",
            r#"datamile.interface("bad_label", { label = false, run = function(_ctx) end })"#,
        ),
        (
            "bad_description",
            r#"datamile.interface("bad_description", { description = 7, run = function(_ctx) end })"#,
        ),
    ] {
        let (_dir, mut engine, path) = setup(declaration);
        let err = engine
            .evaluate_config(&path)
            .expect_err("non-string interface text must fail");
        let message = format!("{err:#}");
        assert!(message.contains(name), "error must name {name}: {message}");
    }
}

/// Running an interface the config never declared fails with its name.
#[test]
fn undeclared_interface_is_an_error() {
    let (_dir, mut engine, path) = setup("");

    engine.evaluate_config(&path).expect("evaluate config");

    let err = engine
        .execute_interface("missing", &json!({}))
        .expect_err("unknown interface must fail");

    assert!(
        err.to_string().contains("not declared"),
        "unexpected: {err}"
    );
}

/// One parsed lock with a title tag, for the action context tests.
fn album_lock() -> LockFile {
    LockFile::from_json_str(
        "album",
        r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"},"tags":{"title":"Abbey Road"}}}"#,
    )
    .expect("lock")
}

/// `run` receives every target in request order with its media type, id,
/// optional steps, shared lock, and `value = d.get(lock[media], steps)`.
#[test]
fn action_runs_with_the_target_context() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.action("probe", {
            run = function(ctx)
                local first = ctx.targets[1]
                local second = ctx.targets[2]
                local third = ctx.targets[3]
                _G.PROBE_MEDIA = first.media
                _G.PROBE_ID = first.id
                _G.PROBE_STEPS = table.concat(first.steps, ".")
                _G.PROBE_LOCK_TITLE = first.lock.album.tags.title
                _G.PROBE_VALUE_TITLE = first.value
                _G.PROBE_SHARED_LOCK = first.lock == second.lock
                _G.PROBE_EMPTY_STEPS = type(second.steps) == "table" and #second.steps == 0
                _G.PROBE_NIL_STEPS = third.steps == nil
                _G.PROBE_ROOT_VALUE = second.value == second.lock.album
                _G.PROBE_NIL_VALUE = third.value == third.lock.album
                _G.PROBE_MISSING_VALUE = ctx.targets[4].value == nil
                _G.PROBE_DGET_MATCH = d.get(first.lock.album, first.steps) == first.value
                _G.PROBE_TARGETS = #ctx.targets
                _G.PROBE_ORDER = first.id .. "," .. second.id .. ","
                    .. third.id .. "," .. ctx.targets[4].id
                _G.PROBE_OPTIONS = table.concat(ctx.options, ",")
                _G.PROBE_ISATTY = ctx.isatty
            end
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let input = ActionInput {
        locks: vec![ActionLock::Lock(album_lock())],
        targets: vec![
            ResolvedActionTarget {
                media: "album".to_string(),
                id: "x".to_string(),
                steps: Some(vec![
                    Step::Key("tags".to_string()),
                    Step::Key("title".to_string()),
                ]),
                lock_index: 1,
            },
            ResolvedActionTarget {
                media: "album".to_string(),
                id: "x".to_string(),
                steps: Some(Vec::new()),
                lock_index: 1,
            },
            ResolvedActionTarget {
                media: "album".to_string(),
                id: "x".to_string(),
                steps: None,
                lock_index: 1,
            },
            ResolvedActionTarget {
                media: "album".to_string(),
                id: "x".to_string(),
                steps: Some(vec![Step::Key("missing".to_string())]),
                lock_index: 1,
            },
        ],
        options: vec!["--force".to_string(), "x".to_string()],
        isatty: true,
    };

    engine
        .execute_action_with_host("probe", &input, None, &config_dir_of(&path))
        .expect("action must run");

    assert_action_target_values(&engine);
    assert_action_values(&engine);
    assert_action_request_shape(&engine);
}

fn assert_action_target_values(engine: &MediaVm) {
    let media: String = env_value(engine, "PROBE_MEDIA");
    let id: String = env_value(engine, "PROBE_ID");
    let steps: String = env_value(engine, "PROBE_STEPS");
    let lock_title: String = env_value(engine, "PROBE_LOCK_TITLE");
    let value_title: String = env_value(engine, "PROBE_VALUE_TITLE");
    let shared_lock: bool = env_value(engine, "PROBE_SHARED_LOCK");
    let empty_steps: bool = env_value(engine, "PROBE_EMPTY_STEPS");
    let nil_steps: bool = env_value(engine, "PROBE_NIL_STEPS");

    assert_eq!(media, "album");
    assert_eq!(id, "x");
    assert_eq!(steps, "tags.title");
    assert_eq!(lock_title, "Abbey Road");
    assert_eq!(value_title, "Abbey Road");
    assert!(shared_lock, "one entity shares one lock table");
    assert!(empty_steps, "steps: [] is an empty list");
    assert!(nil_steps, "omitted steps is nil");
}

fn assert_action_values(engine: &MediaVm) {
    let root_value: bool = env_value(engine, "PROBE_ROOT_VALUE");
    let nil_value: bool = env_value(engine, "PROBE_NIL_VALUE");
    let missing_value: bool = env_value(engine, "PROBE_MISSING_VALUE");
    let dget_match: bool = env_value(engine, "PROBE_DGET_MATCH");

    assert!(root_value, "steps: [] unwraps to the entity object");
    assert!(nil_value, "omitted steps unwraps to the entity object");
    assert!(missing_value, "a path that does not land gives nil");
    assert!(dget_match, "value matches d.get(lock[media], steps)");
}

fn assert_action_request_shape(engine: &MediaVm) {
    let targets: usize = env_value(engine, "PROBE_TARGETS");
    let order: String = env_value(engine, "PROBE_ORDER");
    let options: String = env_value(engine, "PROBE_OPTIONS");
    let isatty: bool = env_value(engine, "PROBE_ISATTY");

    assert_eq!(targets, 4);
    assert_eq!(order, "x,x,x,x", "duplicates keep their order");
    assert_eq!(options, "--force,x");
    assert!(isatty);
}

/// An action run with a bytecode lock gets a fresh table each time.
///
/// This catches a cached lock table that carries one run's mutation into the
/// next request.
#[test]
fn action_bytecode_lock_is_fresh_for_each_run() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.action("mutate", {
            run = function(ctx)
                local lock = ctx.targets[1].lock
                _G.PROBE_TITLE = lock.album.tags.title
                lock.album.tags.title = "Changed"
            end
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let raw = r#"{"album":{"id":"x","location":{"kind":"dir","path":"/lib/A"},"tags":{"title":"Abbey Road"}}}"#;
    let chunks = engine.build_entity_chunks("album", raw).expect("chunks");
    let input = ActionInput {
        locks: vec![ActionLock::Bytecode(chunks.full_lock)],
        targets: vec![ResolvedActionTarget {
            media: "album".to_string(),
            id: "x".to_string(),
            steps: Some(Vec::new()),
            lock_index: 1,
        }],
        options: Vec::new(),
        isatty: false,
    };

    for _ in 0..2 {
        engine
            .execute_action_with_host("mutate", &input, None, &config_dir_of(&path))
            .expect("action must run");
        let title: String = env_value(&engine, "PROBE_TITLE");
        assert_eq!(title, "Abbey Road", "each run gets a fresh lock table");
    }
}

/// A global written by one Action run is not visible to the next run.
/// This catches an Action hook that starts with the previous run's globals.
#[test]
fn action_globals_do_not_leak_between_runs() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.action("clean", {
            run = function(_ctx)
                if SEEN then error("the previous action global leaked") end
                SEEN = true
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let input = ActionInput {
        locks: Vec::new(),
        targets: Vec::new(),
        options: Vec::new(),
        isatty: false,
    };

    for _ in 0..2 {
        engine
            .execute_action_with_host("clean", &input, None, &config_dir_of(&path))
            .expect("each action run starts from the config baseline");
    }
}

/// An action with no target still runs once, with an empty target list.
#[test]
fn action_runs_targetless_with_an_empty_list() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.action("probe", {
            run = function(ctx)
                _G.PROBE_TARGETS = #ctx.targets
            end
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let input = ActionInput {
        locks: Vec::new(),
        targets: Vec::new(),
        options: Vec::new(),
        isatty: false,
    };
    engine
        .execute_action_with_host("probe", &input, None, &config_dir_of(&path))
        .expect("action must run");

    let targets: usize = env_value(&engine, "PROBE_TARGETS");
    assert_eq!(targets, 0);
}

/// `d.action` accepts only `run`. Any other field fails the load, because no
/// other field is read.
#[test]
fn action_rejects_unknown_fields() {
    for field in [
        "label = \"Probe\"",
        "description = \"Probe action\"",
        "media = \"album\"",
        "config = {}",
        "match = function() return true end",
    ] {
        let (_dir, mut engine, path) = setup(&format!(
            "datamile.action(\"probe\", {{ {field}, run = function(_ctx) end }})"
        ));

        let err = engine.evaluate_config(&path).unwrap_err();
        let message = format!("{err:#}");
        assert!(
            message.contains("unknown field"),
            "error for {field}: {message}"
        );
    }
}

/// Declared action names reach the config snapshot as one set of names.
/// This catches an action that keeps interface text or is dropped.
#[test]
fn action_names_are_declared_without_interface_text() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.action("second", { run = function(_ctx) end })
        datamile.action("first", { run = function(_ctx) end })
        "#,
    );

    let actions = engine
        .evaluate_config(&path)
        .expect("evaluate config")
        .actions;

    assert_eq!(
        actions.into_iter().collect::<Vec<_>>(),
        ["first".to_string(), "second".to_string()]
    );
}

/// Every declaration needs a callable body.
#[test]
fn action_without_a_run_function_is_refused() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.action("probe", {})
        "#,
    );

    let err = engine
        .evaluate_config(&path)
        .expect_err("a missing run function must fail");

    assert!(format!("{err:#}").contains("run"), "unexpected: {err:#}");
}

/// `server.host` is what the daemon binds, so anything but an address fails the
/// config instead of waiting for the next start to fail at bind time.
#[test]
fn malformed_server_host_fails_config_load() {
    for (host, name) in [
        ("", "''"),
        ("localhost", "localhost"),
        ("box.lan", "box.lan"),
        ("127.0.0.1:8000", "127.0.0.1:8000"),
        ("[fd00::1]", "[fd00::1]"),
    ] {
        let (_dir, mut engine, path) = setup(&format!(
            "datamile.config({{ mpd = {{ enabled = false }}, server = {{ host = \"{host}\" }} }})"
        ));

        let err = engine
            .evaluate_config(&path)
            .err()
            .unwrap_or_else(|| panic!("'{host}' must be rejected"));

        let message = format!("{err}");
        assert!(
            message.contains("server.host"),
            "error for '{host}': {message}"
        );
        assert!(message.contains(name), "error for '{host}': {message}");
    }
}

/// Either address family is bound as written.
#[test]
fn server_host_accepts_every_address_form() {
    for host in ["127.0.0.1", "0.0.0.0", "fd00::1", "::"] {
        let (_dir, mut engine, path) = setup(&format!(
            "datamile.config({{ mpd = {{ enabled = false }}, server = {{ host = \"{host}\" }} }})"
        ));

        let eval = engine
            .evaluate_config(&path)
            .unwrap_or_else(|err| panic!("host '{host}' must load: {err}"));
        assert_eq!(eval.config.server.host, host);
    }
}

/// `server.allowed_origins` extends the LAN allowlist, so a malformed entry
/// fails the config instead of being carried along unused.
#[test]
fn malformed_allowed_origins_fail_config_load() {
    for (entry, name) in [
        ("10.0.0.0/33", "10.0.0.0/33"),
        ("10.0.0.0/nope", "10.0.0.0/nope"),
        ("bad host!", "bad host!"),
        ("[box.lan]", "[box.lan]"),
        ("box.lan:8080", "box.lan:8080"),
        ("10.0.0.5:8000", "10.0.0.5:8000"),
        ("[::1]:8000", "[::1]:8000"),
    ] {
        let (_dir, mut engine, path) = setup(&format!(
            "datamile.config({{ mpd = {{ enabled = false }}, server = {{ allowed_origins = {{ \"{entry}\" }} }} }})"
        ));

        let err = engine
            .evaluate_config(&path)
            .err()
            .unwrap_or_else(|| panic!("'{entry}' must be rejected"));

        let message = format!("{err}");
        assert!(
            message.contains("allowed_origins"),
            "error for '{entry}': {message}"
        );
        assert!(message.contains(name), "error for '{entry}': {message}");
    }
}

/// Hostnames, addresses and CIDR blocks are all valid allowlist entries.
#[test]
fn allowed_origins_accept_hosts_and_cidrs() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.config({
            mpd = { enabled = false },
            server = { allowed_origins = {
                "datamile.lan", "192.168.0.0/16", "[::1]", "10.0.0.5", "fd00::1"
            } }
        })
        "#,
    );

    let eval = engine.evaluate_config(&path).expect("evaluate config");

    assert_eq!(
        eval.config.server.allowed_origins,
        vec![
            AllowedOrigin::Host("datamile.lan".to_string()),
            AllowedOrigin::Cidr("192.168.0.0".parse().expect("ip"), 16),
            AllowedOrigin::Cidr("::1".parse().expect("ip"), 128),
            AllowedOrigin::Cidr("10.0.0.5".parse().expect("ip"), 32),
            AllowedOrigin::Cidr("fd00::1".parse().expect("ip"), 128),
        ]
    );
}

/// A CIDR entry matches only addresses inside it, a bare address matches one
/// host, and a hostname matches no address.
///
/// This catches a mask that ignores a partial byte, which would let
/// `10.0.0.0/12` match `10.16.0.1`.
#[test]
fn allowed_origin_matches_only_its_range() {
    let range: AllowedOrigin = "10.0.0.0/8".parse().expect("cidr");
    assert!(range.allows("10.1.2.3".parse().expect("ip")));
    assert!(!range.allows("11.0.0.1".parse().expect("ip")));

    let partial: AllowedOrigin = "10.0.0.0/12".parse().expect("cidr");
    assert!(partial.allows("10.15.255.255".parse().expect("ip")));
    assert!(!partial.allows("10.16.0.1".parse().expect("ip")));

    let one: AllowedOrigin = "10.0.0.5".parse().expect("address");
    assert!(one.allows("10.0.0.5".parse().expect("ip")));
    assert!(!one.allows("10.0.0.6".parse().expect("ip")));

    let v6: AllowedOrigin = "fd00::/8".parse().expect("cidr");
    assert!(v6.allows("fd12::1".parse().expect("ip")));
    assert!(!v6.allows("fe80::1".parse().expect("ip")));

    let host: AllowedOrigin = "box.lan".parse().expect("host");
    assert!(!host.allows("10.0.0.5".parse().expect("ip")));
}

/// Logic hooks receive the value their read selects, not the whole Lock.
#[test]
fn evaluate_logic_accepts_any_entity_table() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("odd", { reads = "album", match = function(e) return e.n % 2 == 1 end })
        datamile.facet("parity", {
            reads = "album",
            select = function(e) return e.n % 2 == 0 and "even" or "odd" end
        })
        datamile.order("n", { reads = "album", sort = function(e) return e.n end })
        "#,
    );

    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json("album", r#"{"album": {"n": 3}}"#)
        .expect("evaluate logic");

    assert!(res.filters.contains("odd"));
    assert_eq!(res.facets["parity"], vec!["odd".to_string()]);
    assert_eq!(res.orders["n"], SortKey::Tuple(vec![SortKey::Number(3)]));
}

/// The stored JSON decodes into the Lua kinds a hook expects: text, whole
/// number, float, boolean, list, nested object, and an absent `null`.
///
/// This catches a decoder that turns a list into a map, drops a nested object,
/// or keeps a `null` as a value.
#[test]
fn logic_evaluation_preserves_json_shapes() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("shapes", { reads = "album", match = function(e)
            return e.text == "Abbey Road"
                and e.count == 3
                and e.ratio == 1.5
                and e.flag == true
                and e.list[1] == "a"
                and e.list[2] == "b"
                and e.list_with_null[1] == "a"
                and e.list_with_null[2] == "c"
                and #e.list_with_null == 2
                and e.nested.inner == "x"
                and e.nested.missing == nil
                and e.missing == nil
        end })
        "#,
    );

    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json(
            "album",
            r#"{
                "album": {
                    "text": "Abbey Road",
                    "count": 3,
                    "ratio": 1.5,
                    "flag": true,
                    "list": ["a", "b"],
                    "list_with_null": ["a", null, "c"],
                    "nested": { "inner": "x", "missing": null },
                    "missing": null
                }
            }"#,
        )
        .expect("evaluate logic");

    assert!(res.filters.contains("shapes"));
}

/// A stored envelope must name the requested media type once, and its value
/// must be an object.
///
/// This catches a decoder that accepts the whole wrapper as the entity, a
/// wrong media type, or a second key.
#[test]
fn logic_evaluation_rejects_a_bad_envelope() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("probe", { reads = "album", match = function(e) return e.id == "a" end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    for (raw, reason) in [
        (r#"{"book": {"id": "a"}}"#, "wrong key"),
        (r#"{"album": {"id": "a"}, "book": {}}"#, "second key"),
        (r"{}", "empty envelope"),
        (r#"{"album": "a"}"#, "value is not an object"),
        (r#"{"album": {"id": "a""#, "broken json"),
    ] {
        let err = engine.evaluate_json("album", raw).expect_err(reason);
        assert!(format!("{err:#}").contains("lock"), "{reason}: {err:#}");
    }

    let ok = engine
        .evaluate_json("album", r#"{"album": {"id": "a"}}"#)
        .expect("the matching envelope evaluates");
    assert!(ok.filters.contains("probe"));
}

/// Chunks carry every JSON shape: scalars, compacted lists, nested objects,
/// nulls, and node lists. The full-lock chunk returns the whole envelope and
/// a read path that does not land returns nil.
///
/// This catches a chunk builder that loses a shape or drops a read.
#[test]
fn built_chunks_return_the_expected_values() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("probe", {
            reads = {
                "album",
                "album.text",
                "album.count",
                "album.ratio",
                "album.flag",
                "album.list",
                "album.list_with_null",
                "album.nested.inner",
                "album.nested.missing",
                "album.missing",
                "album.nodes.track",
                "album.nodes.track.1.tags.title",
            },
            match = function(_value) return true end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let raw = r#"{
        "album": {
            "text": "Abbey Road",
            "count": 3,
            "ratio": 1.5,
            "flag": true,
            "list": ["a", "b"],
            "list_with_null": ["a", null, "c"],
            "nested": { "inner": "x", "missing": null },
            "missing": null,
            "nodes": { "track": [ { "tags": { "title": "One" } } ] }
        }
    }"#;
    let chunks = engine.build_entity_chunks("album", raw).expect("chunks");

    assert_full_lock_chunk(&engine, &chunks.full_lock);
    assert_read_chunks(&engine, &chunks.reads);
}

fn load_test_chunk(engine: &MediaVm, chunk: &BytecodeChunk) -> mlua::Value {
    engine
        .lua
        .load(chunk.bytes())
        .set_name("test_chunk")
        .eval()
        .expect("load chunk")
}

fn assert_full_lock_chunk(engine: &MediaVm, chunk: &BytecodeChunk) {
    let full = load_test_chunk(engine, chunk);
    let mlua::Value::Table(full) = full else {
        panic!("the full-lock chunk must return a table");
    };
    let album: mlua::Table = full.get("album").expect("album envelope");
    assert_eq!(album.get::<String>("text").expect("text"), "Abbey Road");
    assert_eq!(album.get::<i64>("count").expect("count"), 3);
    assert_eq!(album.get::<f64>("ratio").expect("ratio"), 1.5);
    assert!(album.get::<bool>("flag").expect("flag"));
    let list: mlua::Table = album.get("list_with_null").expect("list");
    assert_eq!(list.raw_len(), 2);
    assert_eq!(list.get::<String>(1).expect("first"), "a");
    assert_eq!(list.get::<String>(2).expect("second"), "c");
    assert!(
        album
            .get::<mlua::Value>("missing")
            .expect("missing")
            .is_nil()
    );
}

fn assert_read_chunks(
    engine: &MediaVm,
    reads: &std::collections::BTreeMap<String, BytecodeChunk>,
) {
    let read = |name: &str| load_test_chunk(engine, &reads[name]);
    assert_eq!(
        read("album.text"),
        mlua::Value::String(engine.lua.create_string("Abbey Road").expect("string"))
    );
    assert_eq!(read("album.count"), mlua::Value::Integer(3));
    assert_eq!(read("album.ratio"), mlua::Value::Number(1.5));
    assert_eq!(read("album.flag"), mlua::Value::Boolean(true));
    assert!(read("album.missing").is_nil());
    let list_read = read("album.list_with_null");
    let mlua::Value::Table(list_read) = list_read else {
        panic!("the list read must return a table");
    };
    assert_eq!(list_read.raw_len(), 2);
    assert_eq!(
        read("album.nested.inner"),
        mlua::Value::String(engine.lua.create_string("x").expect("string"))
    );
    assert!(read("album.nested.missing").is_nil());
    let track: mlua::Table = read("album.nodes.track")
        .as_table()
        .cloned()
        .expect("track list");
    let first: mlua::Table = track.get(1).expect("first track");
    let tags: mlua::Table = first.get("tags").expect("tags");
    assert_eq!(tags.get::<String>("title").expect("title"), "One");
    assert_eq!(
        read("album.nodes.track.1.tags.title"),
        mlua::Value::String(engine.lua.create_string("One").expect("string"))
    );
}

/// Malformed bytecode fails the Entity loudly instead of looking like an
/// empty result.
///
/// This catches a VM that ignores a bad chunk load.
#[test]
fn malformed_read_chunk_fails_the_entity() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("probe", {
            reads = "album.tags.genre",
            match = function(value) return value == "Noise" end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let chunks = engine
        .build_entity_chunks("album", r#"{"album":{"tags":{"genre":"Noise"}}}"#)
        .expect("chunks");
    let mut reads = (*chunks.reads).clone();
    reads.insert(
        "album.tags.genre".to_string(),
        BytecodeChunk::from_bytes(b"not lua bytecode".to_vec()),
    );

    let err = engine
        .evaluate_logic_chunks("album", &reads)
        .expect_err("malformed bytecode must fail");
    assert!(format!("{err:#}").contains("bytecode"), "{err:#}");
}

/// A read chunk whose path is absent returns nil to the hook.
///
/// This catches a missing path that fails the Entity instead of passing nil.
#[test]
fn an_absent_read_path_gives_nil() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("absent", {
            reads = "album.tags.genre",
            match = function(value) return value == nil end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json("album", r#"{"album":{"tags":{}}}"#)
        .expect("evaluate logic");
    assert!(res.filters.contains("absent"));
}

/// A batch on one worker returns the same results, in the same order, as the
/// same batch split across several workers.
///
/// This catches a shared cursor that drops, duplicates or reorders entities.
#[test]
fn evaluate_in_parallel_matches_single_and_multi_worker_runs() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("odd", { reads = "album", match = function(e) return e.n % 2 == 1 end })
        datamile.order("n", { reads = "album", sort = function(e) return e.n end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let requests: Vec<EvaluationRequest> = (0..32)
        .map(|n| request(&engine, "album", &format!(r#"{{"album": {{"n": {n}}}}}"#)))
        .collect();

    let cost = PoolCost::new();
    let single = evaluate_in_parallel(
        || crate::evaluate::open_logic_vm(&path),
        &requests,
        1,
        &cost,
    )
    .expect("single worker");
    let multi = evaluate_in_parallel(
        || crate::evaluate::open_logic_vm(&path),
        &requests,
        4,
        &cost,
    )
    .expect("multi worker");

    assert_eq!(single.len(), requests.len());
    assert_eq!(multi.len(), requests.len());

    for (index, (one, many)) in single.iter().zip(&multi).enumerate() {
        let one = one.as_ref().expect("single worker");
        let many = many.as_ref().expect("multi worker");

        assert_eq!(one.filters, many.filters, "request {index} filters");
        assert_eq!(one.facets, many.facets, "request {index} facets");
        assert_eq!(one.orders, many.orders, "request {index} orders");
    }
}

/// A broken lock fails alone; its valid siblings still evaluate.
#[test]
fn evaluate_in_parallel_isolates_a_failing_entity() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("odd", { reads = "album", match = function(e) return e.n % 2 == 1 end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let mut broken = request(&engine, "album", r#"{"album": {"n": 2}}"#);
    let mut reads = (*broken.read_chunks).clone();
    reads.insert(
        "album".to_string(),
        BytecodeChunk::from_bytes(b"not lua bytecode".to_vec()),
    );
    broken.read_chunks = Arc::new(reads);
    let requests = vec![
        request(&engine, "album", r#"{"album": {"n": 1}}"#),
        broken,
        request(&engine, "album", r#"{"album": {"n": 3}}"#),
        request(&engine, "album", r#"{"album": {"n": 5}}"#),
    ];

    let results = evaluate_in_parallel(
        || crate::evaluate::open_logic_vm(&path),
        &requests,
        2,
        &PoolCost::new(),
    )
    .expect("batch");

    assert!(results[0].as_ref().expect("first").filters.contains("odd"));
    assert!(results[1].is_err(), "the broken chunk fails alone");
    assert!(results[2].as_ref().expect("third").filters.contains("odd"));
    assert!(results[3].as_ref().expect("fourth").filters.contains("odd"));
}

/// A pass opens at most one VM per worker thread, and a thread that claims no
/// item opens none. Opening a VM runs the whole config, so a pool wider than the
/// work must not pay that cost.
///
/// The count comes from the opener the test hands in, so it needs no child
/// process and no sleeping hook. "At most one per thread" is the invariant a
/// pool must hold; which thread gets which item is the scheduler's business.
#[test]
fn a_pass_opens_at_most_one_vm_per_worker_and_none_for_an_idle_thread() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("all", { reads = "album", match = function(_e) return true end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let requests: Vec<EvaluationRequest> = (0..8)
        .map(|n| request(&engine, "album", &format!(r#"{{"album": {{"n": {n}}}}}"#)))
        .collect();
    let cost = PoolCost::new();
    let opened = AtomicUsize::new(0);

    let results =
        evaluate_in_parallel(counting_open(&path, &opened), &requests, 2, &cost)
            .expect("two workers");
    assert_eq!(results.len(), requests.len());
    assert!(
        opened.load(Ordering::Relaxed) <= 2,
        "one VM per worker at most, got {}",
        opened.load(Ordering::Relaxed)
    );

    opened.store(0, Ordering::Relaxed);
    let one =
        evaluate_in_parallel(counting_open(&path, &opened), &requests[..1], 4, &cost)
            .expect("one item");
    assert_eq!(one.len(), 1);
    assert_eq!(
        opened.load(Ordering::Relaxed),
        1,
        "a thread with no item opens nothing"
    );
}

/// Opens a VM and counts the open.
fn counting_open<'a>(
    path: &'a Path,
    opened: &'a AtomicUsize,
) -> impl Fn() -> anyhow::Result<MediaVm> + Sync + 'a {
    move || {
        opened.fetch_add(1, Ordering::Relaxed);
        crate::evaluate::open_logic_vm(path)
    }
}

/// A worker that cannot open its VM fails the whole pass. A pass that evaluated
/// part of the index on a missing configuration must not look like a success, so
/// a caller cannot mistake a half-evaluated index for a complete one.
#[test]
fn a_failing_vm_open_fails_the_whole_pass() {
    let (_dir, _engine, _path) = setup("d.config({ mpd = { enabled = false } })");
    let requests: Vec<EvaluationRequest> = (0..4)
        .map(|_| EvaluationRequest {
            media_type: Arc::from("album"),
            read_chunks: Arc::new(BTreeMap::new()),
        })
        .collect();

    let result = evaluate_in_parallel(
        || anyhow::bail!("the config is gone"),
        &requests,
        2,
        &PoolCost::new(),
    );

    assert!(result.is_err(), "a failed VM open must fail the pass");
}

/// An extension loaded before `init.lua` can declare units the config sees.
#[test]
fn load_extension_runs_before_init_lua() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("from_init", { reads = "album", match = function() return true end })
        "#,
    );

    engine
        .load_extension(
            "extension.lua",
            r#"d.filter("from_extension", { reads = "album", match = function() return true end })"#,
        )
        .expect("load extension");

    let eval = engine.evaluate_config(&path).expect("evaluate config");

    assert!(eval.manifest.filters.contains_key("from_extension"));
    assert!(eval.manifest.filters.contains_key("from_init"));
}

/// `d` and `datamile` are two names for one table.
#[test]
fn d_and_datamile_are_the_same_table() {
    let (_dir, engine, _path) = setup("");

    let same: bool = engine
        .lua
        .load("return d == datamile")
        .eval()
        .expect("evaluate comparison");

    assert!(same, "d and datamile must alias one table");
}

/// Logic units only evaluate for the media type of their reads.
#[test]
fn logic_is_scoped_by_media_type() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        d.media("book", {})
        datamile.filter("legacy", { reads = "album", match = function() return true end })
        datamile.filter("printed", { reads = "book", match = function() return true end })
        "#,
    );

    engine.evaluate_config(&path).expect("evaluate config");

    let album = engine
        .evaluate_json("album", r#"{"album": {}}"#)
        .expect("album logic");
    assert!(album.filters.contains("legacy"));
    assert!(!album.filters.contains("printed"));

    let book = engine
        .evaluate_json("book", r#"{"book": {}}"#)
        .expect("book logic");
    assert!(book.filters.contains("printed"));
    assert!(!book.filters.contains("legacy"));
}

/// The `mpd` block is part of the domain config, not an opaque extra.
#[test]
fn config_reads_the_mpd_block() {
    let (_dir, mut engine, path) = setup(
        r#"
        datamile.config({
            mpd = { enabled = false, host = "mpd.local", port = 7000, music_directory = "/music" }
        })
        "#,
    );

    let eval = engine.evaluate_config(&path).expect("evaluate config");

    assert!(!eval.config.mpd.enabled);
    assert_eq!(eval.config.mpd.host, "mpd.local");
    assert_eq!(eval.config.mpd.port, 7000);
    assert_eq!(eval.config.mpd.music_directory.as_deref(), Some("/music"));
}

/// Enabled MPD requires an existing canonical music directory; disabled MPD
/// accepts any value and leaves it unused.
///
/// This catches a load that stores a relative path or accepts a missing dir.
#[test]
fn mpd_music_directory_is_required_and_absolute_when_enabled() {
    for declaration in [
        "mpd = { enabled = true }",
        "mpd = { enabled = true, music_directory = \"../library\" }",
        "mpd = { enabled = true, music_directory = \"/does-not-exist/datamile\" }",
    ] {
        let (_dir, mut engine, path) = setup(&format!("d.config({{ {declaration} }})"));
        let error = engine
            .evaluate_config(&path)
            .expect_err("invalid mpd config must fail");
        let message = format!("{error:#}");
        assert!(message.contains("mpd.music_directory"), "{message}");
    }

    let MusicSetup {
        _dir,
        mut engine,
        path,
        music,
    } = setup_music(
        r#"
        d.config({ mpd = { enabled = true, music_directory = "$MUSIC" } })
        "#,
    );
    let eval = engine
        .evaluate_config(&path)
        .expect("absolute directory loads");
    assert_eq!(
        eval.config.mpd.music_directory.as_deref(),
        Some(music.as_str())
    );

    for declaration in [
        "mpd = { enabled = false }",
        "mpd = { enabled = false, music_directory = \"../library\" }",
    ] {
        let (_dir, mut engine, path) = setup(&format!("d.config({{ {declaration} }})"));
        engine
            .evaluate_config(&path)
            .expect("disabled MPD accepts any directory value");
    }
}

/// A sparse Lua tuple keeps its `nil` holes as `Null` slots instead of letting
/// JSON conversion shift later fields forward.
#[test]
fn evaluate_logic_preserves_sparse_sort_tuples() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.order("sparse", { reads = "album", sort = function(e) return nil, e.id end })
        datamile.order("middle", { reads = "album", sort = function() return 1, nil, 3 end })
        "#,
    );

    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json("album", r#"{"album": {"id": "a"}}"#)
        .expect("evaluate logic");

    assert_eq!(
        res.orders["sparse"],
        SortKey::Tuple(vec![SortKey::Null, SortKey::String("a".to_string())])
    );
    assert_eq!(
        res.orders["middle"],
        SortKey::Tuple(vec![SortKey::Number(1), SortKey::Null, SortKey::Number(3)])
    );
}

/// Keys produced by Lua keep their kind, and a shorter tuple sorts before a
/// longer one with the same prefix.
#[test]
fn evaluate_logic_serializes_ordered_lua_keys() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.order("number", { reads = "album", sort = function() return 1 end })
        datamile.order("float", { reads = "album", sort = function() return 1.5 end })
        datamile.order("natural", { reads = "album", sort = function() return "track 10" end })
        datamile.order("prefix", { reads = "album", sort = function() return 1, 1 end })
        datamile.order("longer", { reads = "album", sort = function() return 1, 1, 1 end })
        datamile.order("empty", { reads = "album", sort = function() return end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json("album", r#"{"album": {}}"#)
        .expect("evaluate logic");
    let orders = &res.orders;

    assert_eq!(orders["float"], SortKey::Tuple(vec![SortKey::Float(1.5)]));
    assert_eq!(
        orders["natural"],
        SortKey::Tuple(vec![SortKey::String("track 10".to_string())])
    );
    assert_eq!(orders["empty"], SortKey::Null);

    let ordered = ["number", "prefix", "longer", "float", "natural", "empty"];
    for pair in ordered.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        assert!(
            orders[left] < orders[right],
            "{left} must sort before {right}"
        );
    }
}

/// Shapes JSON cannot represent unambiguously -- nested tables, dict keys,
/// out-of-range keys, non-finite numbers, functions -- fail loudly and name the
/// unit that returned them.
const INVALID_SORT_KEYS: [(&str, &str); 7] = [
    ("{ { 1 }, 2 }", "nested table"),
    ("{ a = 1 }", "dict table"),
    ("{ [0] = 1 }", "zero key"),
    ("0/0", "NaN"),
    ("1/0", "infinity"),
    ("function() end", "function"),
    ("coroutine.create(function() end)", "thread"),
];

fn assert_invalid_keys_rejected(declaration: &str, unit: &str, scope: &str) {
    for (expression, reason) in INVALID_SORT_KEYS {
        let init = format!(
            r#"
            d.media("album", {{}})
            {declaration}("bad", {{ {scope}, sort = function() return {expression} end }})
            "#
        );
        let (_dir, mut engine, path) = setup(&init);
        engine.evaluate_config(&path).expect("evaluate config");

        let err = engine
            .evaluate_json("album", r#"{"album": {}}"#)
            .expect_err(reason);

        assert!(
            err.to_string().contains(&format!("{unit} 'bad'")),
            "{reason} error must name the {unit}, got: {err}"
        );
    }
}

/// An order sort key that JSON cannot represent fails and names the order.
#[test]
fn evaluate_logic_rejects_invalid_order_keys() {
    assert_invalid_keys_rejected("datamile.order", "order", "reads = \"album\"");
}

/// Zero returns, one nil, and all-nil returns are keyless and map to Null.
/// This catches a keyless entity that sorts before keyed entities.
#[test]
fn evaluate_logic_maps_empty_tables_and_missing_keys_to_null() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.order("zero", { reads = "album", sort = function() return end })
        datamile.order("one_nil", { reads = "album", sort = function() return nil end })
        datamile.order("all_nil", { reads = "album", sort = function() return nil, nil end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json("album", r#"{"album": {}}"#)
        .expect("evaluate logic");

    assert_eq!(res.orders["zero"], SortKey::Null);
    assert_eq!(res.orders["one_nil"], SortKey::Null);
    assert_eq!(res.orders["all_nil"], SortKey::Null);
}

/// Every Filter, Facet, and Order must declare reads.
#[test]
fn logic_units_require_reads() {
    for decl in [
        r#"datamile.filter("x", { match = function() return true end })"#,
        r#"datamile.facet("x", { select = function() return "A" end })"#,
        r#"datamile.order("x", { sort = function() return 1 end })"#,
    ] {
        let (_dir, mut engine, path) = setup(decl);
        let err = engine
            .evaluate_config(&path)
            .expect_err("a unit without reads must fail");

        assert!(
            format!("{err:#}").contains("'reads'"),
            "{decl}: unexpected error: {err:#}"
        );
    }
}

/// A call to a declaration function the DSL does not define fails the load.
#[test]
fn undeclared_unit_kinds_fail_the_load() {
    for (kind, declaration) in [
        ("library", r#"datamile.library("x", { media = "album" })"#),
        ("shelf", r#"datamile.shelf("x", { media = "album" })"#),
        ("cabinet", r#"datamile.cabinet("x", { media = "album" })"#),
    ] {
        let message = preset_error(&format!("d.media(\"album\", {{}})\n{declaration}\n"));
        assert!(message.contains(kind), "{kind}: {message}");
    }
}

/// A blank string, an empty list or a non-string entry is as wrong as a
/// missing reads field.
#[test]
fn logic_units_reject_blank_reads() {
    for decl in [
        r#"datamile.filter("x", { reads = "", match = function() return true end })"#,
        r#"datamile.filter("x", { reads = {}, match = function() return true end })"#,
        r#"datamile.filter("x", { reads = { "" }, match = function() return true end })"#,
        r#"datamile.filter("x", { reads = 1, match = function() return true end })"#,
        r#"datamile.facet("x", { reads = {}, select = function() return "A" end })"#,
        r#"datamile.order("x", { reads = "", sort = function() return 1 end })"#,
    ] {
        let (_dir, mut engine, path) = setup(decl);
        let err = engine
            .evaluate_config(&path)
            .expect_err("a blank read list must fail");

        assert!(
            format!("{err:#}").contains("'reads'"),
            "{decl}: unexpected error: {err:#}"
        );
    }
}

/// Reads derive the media coverage and the reads list is kept as written.
#[test]
fn logic_units_accept_a_read_list() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        d.media("book", {})
        datamile.filter("x", {
            reads = { "album.tags", "album.objects", "book.tags" },
            match = function() return true end,
        })
        "#,
    );
    let evaluated = engine.evaluate_config(&path).expect("evaluate config");

    assert_eq!(
        evaluated.manifest.filters["x"].reads,
        vec!["album.tags", "album.objects", "book.tags"]
    );
}

/// A bad read declaration fails the config load before any entity runs.
#[test]
fn logic_reads_fail_the_config_load() {
    for (declaration, expected) in [
        (
            r#"
            d.media("album", {})
            datamile.filter("bad", { reads = "album..genre", match = function() end })
            "#,
            "album..genre",
        ),
        (
            r#"
            d.media("album", {})
            datamile.filter("bad", { reads = "mystery.tags", match = function() end })
            "#,
            "mystery",
        ),
        (
            r#"
            d.media("album", {})
            d.media("book", {})
            datamile.filter("bad", {
                reads = { "album.tags", nil, "book.tags" },
                match = function() end,
            })
            "#,
            "'reads'",
        ),
        (
            r#"
            d.media("album", {})
            datamile.facet("bad", {
                reads = { "album.tags", "album.tags" },
                select = function() return "A" end,
            })
            "#,
            "duplicate read",
        ),
        (
            r#"
            d.media("album", {})
            datamile.order("bad", {
                reads = { "album.tags", "album.objects" },
                sort = function() end,
            })
            "#,
            "one key per entity",
        ),
    ] {
        let (_dir, mut engine, path) = setup(declaration);
        let err = engine
            .evaluate_config(&path)
            .expect_err("a bad read must fail the load");
        let message = format!("{err:#}");

        assert!(
            message.contains(expected),
            "{declaration}: expected '{expected}' in {message}"
        );
    }
}

/// A Filter match receives the value at its read, not the whole entity.
/// This catches a hook that sees the entity table and compares it with a
/// scalar, which would silently reject every matching entity.
#[test]
fn filter_match_receives_the_read_value() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("noise", {
            reads = "album.tags.genre",
            match = function(genre) return genre == "Noise" end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let noise = engine
        .evaluate_json("album", r#"{"album":{"tags":{"genre":"Noise"}}}"#)
        .expect("noise entity");
    assert!(noise.filters.contains("noise"));

    let ambient = engine
        .evaluate_json("album", r#"{"album":{"tags":{"genre":"Ambient"}}}"#)
        .expect("ambient entity");
    assert!(!ambient.filters.contains("noise"));

    let missing = engine
        .evaluate_json("album", r#"{"album":{"tags":{}}}"#)
        .expect("missing genre");
    assert!(!missing.filters.contains("noise"));
}

/// A wrong hook return names the unit, the read locator, and the received type.
#[test]
fn logic_return_shapes_name_unit_locator_and_type() {
    for (declaration, expected) in [
        (
            r#"
            d.media("album", {})
            datamile.filter("noise", {
                reads = "album.tags.genre",
                match = function() return {} end,
            })
            "#,
            "filter 'noise' locator 'album.tags.genre': match returned a table, expected true, false or nil",
        ),
        (
            r#"
            d.media("album", {})
            datamile.facet("genre", {
                reads = "album.tags.styles",
                select = function() return 1 end,
            })
            "#,
            "facet 'genre' locator 'album.tags.styles': select returned a number, expected a string, a list of strings or nil",
        ),
        (
            r#"
            d.media("album", {})
            datamile.order("albumartist", {
                reads = "album.tags",
                sort = function() return {} end,
            })
            "#,
            "order 'albumartist' locator 'album.tags': sort returned a table, expected strings, finite numbers, or nil",
        ),
    ] {
        let (_dir, mut engine, path) = setup(declaration);
        engine.evaluate_config(&path).expect("evaluate config");

        let err = engine
            .evaluate_json("album", r#"{"album":{"tags":{}}}"#)
            .expect_err("a wrong return shape must fail the entity");
        let message = format!("{err:#}");

        assert!(
            message.contains(expected),
            "expected '{expected}' in {message}"
        );
    }
}

/// A Facet rejects an empty string and treats an empty list as no value.
#[test]
fn facet_empty_string_errors_and_empty_list_contributes_nothing() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.facet("bad", {
            reads = "album.tags.genre",
            select = function() return "" end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let err = engine
        .evaluate_json("album", r#"{"album":{"tags":{"genre":"Noise"}}}"#)
        .expect_err("an empty facet value must fail");
    let message = format!("{err:#}");
    assert!(
        message.contains(
            "facet 'bad' locator 'album.tags.genre': select returned an empty string, expected a string, a list of strings or nil"
        ),
        "{message}"
    );

    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.facet("none", {
            reads = "album.tags.genre",
            select = function() return {} end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json("album", r#"{"album":{"tags":{"genre":"Noise"}}}"#)
        .expect("an empty list is no facet value");
    assert!(!res.facets.contains_key("none"));
}

/// An Order hook returns multiple values with a fixed tuple length.
/// This checks that strings, finite numbers, and nil slots keep their
/// positions, and that tables, booleans, and non-finite numbers fail with the
/// unit and locator.
#[test]
fn order_sort_accepts_scalars_and_nil_and_rejects_bad_values() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.order("mixed", {
            reads = "album",
            sort = function() return "a", 2, nil, 1.5 end,
        })
        datamile.order("empty_string", {
            reads = "album",
            sort = function() return "" end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let res = engine
        .evaluate_json("album", r#"{"album":{}}"#)
        .expect("valid order values");
    assert_eq!(
        res.orders["mixed"],
        SortKey::Tuple(vec![
            SortKey::String("a".to_string()),
            SortKey::Number(2),
            SortKey::Null,
            SortKey::Float(1.5),
        ])
    );
    assert_eq!(
        res.orders["empty_string"],
        SortKey::Tuple(vec![SortKey::String(String::new())])
    );

    for (expression, expected) in [
        (
            "{}",
            "sort returned a table, expected strings, finite numbers, or nil",
        ),
        (
            "true",
            "sort returned a boolean, expected strings, finite numbers, or nil",
        ),
        (
            "0/0",
            "sort returned a non-finite number, expected strings, finite numbers, or nil",
        ),
        (
            "1/0",
            "sort returned a non-finite number, expected strings, finite numbers, or nil",
        ),
        (
            "-1/0",
            "sort returned a non-finite number, expected strings, finite numbers, or nil",
        ),
    ] {
        let declaration = format!(
            r#"
            d.media("album", {{}})
            datamile.order("bad", {{
                reads = "album.tags",
                sort = function() return {expression} end,
            }})
            "#
        );
        let (_dir, mut engine, path) = setup(&declaration);
        engine.evaluate_config(&path).expect("evaluate config");

        let err = engine
            .evaluate_json("album", r#"{"album":{"tags":{}}}"#)
            .expect_err("a bad order value must fail the entity");
        let message = format!("{err:#}");
        let expected = format!("order 'bad' locator 'album.tags': {expected}");

        assert!(
            message.contains(&expected),
            "expected '{expected}' in {message}"
        );
    }
}

/// A hook writes into the table it receives.
/// This checks that the next covering read still sees the original Lock data,
/// so one hook cannot corrupt another run for the same entity.
#[test]
fn a_hook_cannot_change_the_value_seen_by_the_next_run() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("fresh", {
            reads = { "album.tags", "album.tags.genre" },
            match = function(value)
                if type(value) == "table" then
                    value.genre = "Changed"
                    return false
                end
                return value == "Noise"
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let chunks = engine
        .build_entity_chunks("album", r#"{"album":{"tags":{"genre":"Noise"}}}"#)
        .expect("chunks");
    for _ in 0..2 {
        let res = engine
            .evaluate_logic_chunks("album", &chunks.reads)
            .expect("evaluate logic");
        assert!(res.filters.contains("fresh"));
    }
}

/// A global written by one Logic hook is not visible to the next Entity.
/// This catches a Logic hook that starts with the previous Entity's globals.
#[test]
fn logic_hook_globals_do_not_leak_between_entities() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("first", {
            reads = "album.tags.genre",
            match = function(_)
                SEEN = (SEEN or 0) + 1
                return SEEN == 1
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let chunks = engine
        .build_entity_chunks("album", r#"{"album":{"tags":{"genre":"Noise"}}}"#)
        .expect("chunks");

    for _ in 0..2 {
        let res = engine
            .evaluate_logic_chunks("album", &chunks.reads)
            .expect("evaluate logic");
        assert!(
            res.filters.contains("first"),
            "each Entity starts from the config baseline"
        );
    }
}

/// A Facet `values` hook does not see a global written by Entity evaluation.
/// This catches a Facet pass that starts with the last Entity's globals.
#[test]
fn facet_values_hook_does_not_see_entity_globals() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("mark", {
            reads = "album.tags.genre",
            match = function(_)
                SEEN = true
                return true
            end,
        })
        datamile.facet("g", {
            reads = "album.tags.genre",
            select = function(value) return value end,
            values = function(values)
                if SEEN then error("an Entity global leaked into the values hook") end
                return values
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let chunks = engine
        .build_entity_chunks("album", r#"{"album":{"tags":{"genre":"Noise"}}}"#)
        .expect("chunks");
    engine
        .evaluate_logic_chunks("album", &chunks.reads)
        .expect("evaluate logic");

    let ordered = engine
        .evaluate_facet_values(&HashMap::from([(
            "g".to_string(),
            vec!["Noise".to_string()],
        )]))
        .expect("the values hook starts from the config baseline");
    assert_eq!(ordered["g"], vec!["Noise"]);
}

/// One hook raises an error for one Entity.
/// This checks that the failed Entity returns an error while the other
/// Entities in the batch still evaluate.
#[test]
fn a_throwing_hook_fails_one_entity_and_keeps_the_rest() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("ok", {
            reads = "album.tags.genre",
            match = function(genre)
                if genre == "boom" then error("hook exploded") end
                return true
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let requests = vec![
        request(&engine, "album", r#"{"album":{"tags":{"genre":"good"}}}"#),
        request(&engine, "album", r#"{"album":{"tags":{"genre":"boom"}}}"#),
        request(&engine, "album", r#"{"album":{"tags":{"genre":"good"}}}"#),
    ];

    let results = evaluate_in_parallel(
        || crate::evaluate::open_logic_vm(&path),
        &requests,
        2,
        &PoolCost::new(),
    )
    .expect("batch");

    assert!(results[0].as_ref().expect("first").filters.contains("ok"));
    let err = results[1].as_ref().expect_err("second entity fails");
    assert!(format!("{err:#}").contains("hook exploded"));
    assert!(results[2].as_ref().expect("third").filters.contains("ok"));
}

/// A Facet declares two reads that can return the same value name.
/// This checks that both reads contribute and that a repeated name lands once.
#[test]
fn a_multi_read_facet_contributes_from_each_read() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.facet("genre_or_style", {
            reads = { "album.tags.genre", "album.tags.styles" },
            select = function(value) return value end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let both = engine
        .evaluate_json(
            "album",
            r#"{"album":{"tags":{"genre":"Electronic","styles":["Post Rock","Downtempo"]}}}"#,
        )
        .expect("two reads");
    assert_eq!(
        both.facets["genre_or_style"],
        vec![
            "Electronic".to_string(),
            "Post Rock".to_string(),
            "Downtempo".to_string(),
        ]
    );

    let same = engine
        .evaluate_json(
            "album",
            r#"{"album":{"tags":{"genre":"Noise","styles":"Noise"}}}"#,
        )
        .expect("same value twice");
    assert_eq!(same.facets["genre_or_style"], vec!["Noise".to_string()]);
}

/// The loader accepts a Facet `values` table or function.
/// This catches a loader that rejects either ordering form.
#[test]
fn facet_values_accepts_a_table_or_function() {
    for values in [
        r#"{ "A", "B" }"#,
        r#"{ "" }"#,
        r"function(values) return values end",
    ] {
        let declaration = format!(
            r#"
            d.media("album", {{}})
            datamile.facet("g", {{ reads = "album", select = function(value) return value end, values = {values} }})
            "#
        );
        let (_dir, mut engine, path) = setup(&declaration);
        engine
            .evaluate_config(&path)
            .unwrap_or_else(|err| panic!("values = {values}: {err:#}"));
    }
}

/// A Facet `values` field of any other type fails the config load.
/// This catches a wrong type that only fails when the pass runs instead of at
/// the configuration boundary.
#[test]
fn facet_values_rejects_other_types() {
    for values in ["\"A\"", "1", "true", "{ \"A\", 1 }", "{ a = \"A\" }"] {
        let declaration = format!(
            r#"
            d.media("album", {{}})
            datamile.facet("g", {{ reads = "album", select = function(value) return value end, values = {values} }})
            "#
        );
        let (_dir, mut engine, path) = setup(&declaration);
        let err = engine
            .evaluate_config(&path)
            .expect_err("a bad values field must fail the load");

        assert!(
            format!("{err:#}").contains("'values'"),
            "values = {values}: {err:#}"
        );
    }
}

/// A table or function orders the observed facet values, and an omitted field
/// keeps the observed order.
/// This catches a hook that ignores its input or an omitted field that reorders
/// the values.
#[test]
fn facet_values_order_observed_names() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.facet("table", {
            reads = "album",
            select = function(value) return value end,
            values = { "B", "A" },
        })
        datamile.facet("function", {
            reads = "album",
            select = function(value) return value end,
            values = function(values) return { values[2], values[1] } end,
        })
        datamile.facet("omitted", {
            reads = "album",
            select = function(value) return value end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let ordered = engine
        .evaluate_facet_values(&HashMap::from([
            ("table".to_string(), vec!["A".to_string(), "B".to_string()]),
            (
                "function".to_string(),
                vec!["A".to_string(), "B".to_string()],
            ),
            (
                "omitted".to_string(),
                vec!["A".to_string(), "B".to_string()],
            ),
        ]))
        .expect("order values");

    assert_eq!(ordered["table"], vec!["B", "A"]);
    assert_eq!(ordered["function"], vec!["B", "A"]);
    assert_eq!(ordered["omitted"], vec!["A", "B"]);
}

/// A wrong values result fails with the Facet name and the reason.
/// This catches a missing, extra, duplicate, non-string, or non-list result that
/// would otherwise reach the wire.
#[test]
fn facet_values_reject_bad_results() {
    for (body, expected) in [
        (r#"return { "A" }"#, "missing value 'B'"),
        (r#"return { "A", "B", "C" }"#, "unknown value 'C'"),
        (r#"return { "A", "A", "B" }"#, "duplicate value 'A'"),
        (r#"return { "A", "B", 3 }"#, "contains a number"),
        (r#"return "A""#, "must be a list of strings"),
        (r#"return { a = "A" }"#, "must be a list of strings"),
        (r#"error("boom")"#, "boom"),
    ] {
        let declaration = format!(
            r#"
            d.media("album", {{}})
            datamile.facet("g", {{
                reads = "album",
                select = function(value) return value end,
                values = function() {body} end,
            }})
            "#
        );
        let (_dir, mut engine, path) = setup(&declaration);
        engine.evaluate_config(&path).expect("evaluate config");

        let err = engine
            .evaluate_facet_values(&HashMap::from([(
                "g".to_string(),
                vec!["A".to_string(), "B".to_string()],
            )]))
            .expect_err("a bad values result must fail");
        let message = format!("{err:#}");

        assert!(message.contains("facet 'g' values"), "{message}");
        assert!(
            message.contains(expected),
            "expected '{expected}' in {message}"
        );
    }

    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.facet("g", {
            reads = "album",
            select = function(value) return value end,
            values = { "A" },
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let err = engine
        .evaluate_facet_values(&HashMap::from([(
            "g".to_string(),
            vec!["A".to_string(), "B".to_string()],
        )]))
        .expect_err("a table missing a value must fail");
    assert!(format!("{err:#}").contains("missing value 'B'"));
}

/// A Facet `values` hook runs once per pass, not once per observed value.
/// This catches a per-Entity hook call that would multiply side effects.
#[test]
fn facet_values_hook_runs_once_per_pass() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        VALUES_CALLS = 0
        datamile.facet("g", {
            reads = "album",
            select = function(value) return value end,
            values = function(values)
                VALUES_CALLS = VALUES_CALLS + 1
                return values
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    engine
        .evaluate_facet_values(&HashMap::from([(
            "g".to_string(),
            vec!["A".to_string(), "B".to_string()],
        )]))
        .expect("order values");

    let calls: usize = env_value(&engine, "VALUES_CALLS");
    assert_eq!(calls, 1);
}

/// A values hook cannot shrink or grow the expected observed list.
/// This catches validation against the mutated table the hook received.
#[test]
fn facet_values_hook_cannot_rewrite_the_observed_list() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.facet("g", {
            reads = "album",
            select = function(value) return value end,
            values = function(values)
                table.remove(values, 1)
                return values
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let err = engine
        .evaluate_facet_values(&HashMap::from([(
            "g".to_string(),
            vec!["A".to_string(), "B".to_string()],
        )]))
        .expect_err("a hook that drops a value must fail");

    assert!(format!("{err:#}").contains("missing value 'A'"));
}

/// A compile guard hides lock files from every reader and drops its hold when
/// it goes away, so a failed compile leaves the VM usable.
#[test]
fn compile_guard_hides_locks_until_it_drops() {
    let dir = TempDir::new().expect("temp dir");
    let lock = dir.path().join("album.lock.json");
    fs::write(&lock, "{}").expect("write lock");
    let (_config, engine, _path) = setup("");
    let read = format!("return d.fs.read('{}')", lock.display());

    let text: String = engine.lua.load(&read).eval().expect("read outside a guard");
    assert_eq!(text, "{}");

    let guard = engine.compile_guard().expect("guard");
    let err = engine
        .lua
        .load(&read)
        .eval::<String>()
        .expect_err("a lock read must fail while compiling");
    assert!(
        err.to_string().contains("a lock is never an input"),
        "unexpected: {err}"
    );
    drop(guard);

    let text: String = engine.lua.load(&read).eval().expect("read after the guard");
    assert_eq!(text, "{}");
}

/// The declaration forms every `d.<unit>` registrar shares: one template per
/// unit, with `{name}` standing in for the declared name.
const NAME_UNITS: [(&str, &str); 7] = [
    ("d.media", r"d.media({name}, {})"),
    ("d.node", r"d.node({name}, {})"),
    (
        "d.action",
        r"d.action({name}, { run = function(_ctx) end })",
    ),
    (
        "d.interface",
        r"d.interface({name}, { run = function(_ctx) end })",
    ),
    (
        "d.filter",
        r#"d.filter({name}, { reads = "album", match = function() return true end })"#,
    ),
    (
        "d.facet",
        r#"d.facet({name}, { reads = "album", select = function() return "A" end })"#,
    ),
    (
        "d.order",
        r#"d.order({name}, { reads = "album", sort = function() return 1 end })"#,
    ),
];

/// A declaration name is a lowercase identifier, because a dot path splits on
/// `.` and a numeric segment reads as an array index. An all-digit name would
/// therefore never resolve.
#[test]
fn declaration_names_reject_non_identifiers_and_all_digits() {
    for (kind, template) in NAME_UNITS {
        for name in ["Upper", "with-hyphen", "with.dot", "123", "a b", ""] {
            let declaration = template.replace("{name}", &format!("{name:?}"));
            let (_dir, mut engine, path) =
                setup(&format!("d.media(\"album\", {{}})\n{declaration}"));

            let err = engine.evaluate_config(&path).unwrap_err();
            let message = format!("{err:#}");
            assert!(message.contains(kind), "error for {name:?}: {message}");
            assert!(
                name.is_empty() || message.contains(name),
                "error for {name:?}: {message}"
            );
        }
    }
}

/// A lowercase identifier with a letter or underscore passes the name rule,
/// even when it also carries digits.
#[test]
fn declaration_names_accept_lowercase_identifiers() {
    for (kind, template) in NAME_UNITS {
        for name in ["ambient50", "a_1", "track"] {
            let declaration = template.replace("{name}", &format!("{name:?}"));
            let (_dir, mut engine, path) =
                setup(&format!("d.media(\"album\", {{}})\n{declaration}"));

            engine
                .evaluate_config(&path)
                .unwrap_or_else(|err| panic!("{kind} {name}: {err:#}"));
        }
    }
}

/// The field methods reject bad names and non-function hooks, and every error
/// names the owner, the method, and the name.
#[test]
fn field_methods_reject_bad_names_and_non_function_hooks() {
    for (owner, declaration) in [
        (
            "d.media 'album'",
            r#"local target = d.media("album", { init = "/tmp", select = function() return {} end, id = function() return "x" end })"#,
        ),
        (
            "d.node 'track'",
            r#"local target = d.node("track", { select = function() return {} end })"#,
        ),
    ] {
        let cases: Vec<(&str, String, Vec<&str>)> = vec![
            (
                "tag",
                r#"target.tag("", function() end)"#.to_string(),
                vec![owner, "tag", "''", "non-empty string"],
            ),
            (
                "tag",
                r"target.tag(7, function() end)".to_string(),
                vec![owner, "tag", "7", "non-empty string"],
            ),
            (
                "tag",
                r#"target.tag("name", 7)"#.to_string(),
                vec![owner, "tag", "name", "function"],
            ),
            (
                "object",
                r#"target.object("", function() end)"#.to_string(),
                vec![owner, "object", "''", "non-empty string"],
            ),
            (
                "object",
                r#"target.object("name", 7)"#.to_string(),
                vec![owner, "object", "name", "function"],
            ),
            (
                "image",
                r#"target.image("", function() end)"#.to_string(),
                vec![owner, "image", "''", "non-empty string"],
            ),
            (
                "image",
                r#"target.image("name", 7)"#.to_string(),
                vec![owner, "image", "name", "function"],
            ),
            (
                "info",
                r#"target.info("", function() end)"#.to_string(),
                vec![owner, "info", "''", "non-empty string"],
            ),
            (
                "info",
                r"target.info(7, function() end)".to_string(),
                vec![owner, "info", "7", "non-empty string"],
            ),
            (
                "info",
                r#"target.info("Upper", function() end)"#.to_string(),
                vec![owner, "info", "Upper", "[a-z0-9_]+"],
            ),
            (
                "info",
                r#"target.info("with-hyphen", function() end)"#.to_string(),
                vec![owner, "info", "with-hyphen", "[a-z0-9_]+"],
            ),
            (
                "info",
                r#"target.info("123", function() end)"#.to_string(),
                vec![owner, "info", "123", "all digits"],
            ),
            (
                "info",
                r#"target.info("year", 7)"#.to_string(),
                vec![owner, "info", "year", "function"],
            ),
        ];

        for (method, call, expected) in cases {
            let (_dir, mut engine, path) = setup(&format!("{declaration}\n{call}"));
            let error = engine.evaluate_config(&path).expect_err("bad method fails");
            let message = format!("{error:#}");
            for part in expected {
                assert!(
                    message.contains(part),
                    "{method}: '{part}' missing from '{message}'"
                );
            }
        }
    }
}

/// Valid info names and independent maps for tag, info, object, and image
/// declarations are accepted.
#[test]
fn field_methods_accept_info_names_and_the_same_name_across_methods() {
    let (_dir, mut engine, path) = setup(
        r#"
        local album = d.media("album", {
            init = "/tmp",
            select = function() return {} end,
            id = function() return "x" end,
        })
        album.info("a", function() return 1 end)
        album.info("tracknumber", function() return 2 end)
        album.info("a_1", function() return 3 end)
        album.tag("same", function() return "tag" end)
        album.info("same", function() return 4 end)
        album.object("same", function() return { a = 1 } end)
        album.image("same", function() return nil end)
        "#,
    );

    engine
        .evaluate_config(&path)
        .expect("valid method declarations load");
}

/// One name is one declaration, so a second declaration with the same name is
/// a config error instead of a silent overwrite.
#[test]
fn duplicate_declaration_names_are_refused() {
    for (kind, template) in NAME_UNITS {
        let declaration = template.replace("{name}", "\"probe\"");
        let (_dir, mut engine, path) = setup(&format!(
            "d.media(\"album\", {{}})\n{declaration}\n{declaration}"
        ));

        let err = engine
            .evaluate_config(&path)
            .err()
            .unwrap_or_else(|| panic!("{kind} duplicate must fail"));
        let message = format!("{err:#}");
        assert!(message.contains("declared twice"), "{kind}: {message}");
        assert!(message.contains("probe"), "{kind}: {message}");
    }
}

/// A config error from one `init.lua` text, for Preset validation tests.
fn preset_error(init: &str) -> String {
    let (_dir, mut engine, path) = setup(init);
    let err = engine
        .evaluate_config(&path)
        .expect_err("the config must fail");
    format!("{err:#}")
}

/// A valid Preset loads verbatim with label, description, action, predicate,
/// sequence, split, and child references. A container Preset keeps its child
/// references in declared order, and an empty Preset emits no fields.
/// This catches a loader that adds defaults or reorders references.
#[test]
fn presets_load_verbatim_and_keep_declared_children() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.filter("owned", { reads = "album", match = function() return true end })
        datamile.order("alpha", { reads = "album", sort = function() return 1 end })
        datamile.facet("genre", {
            reads = "album.tags.genre",
            select = function(value) return value end,
            values = { "Rock" },
        })
        datamile.action("play", { run = function(_ctx) end })
        datamile.preset({ "action", "play" }, {
            label = "Play",
            description = "Replace the queue",
            action = "play",
        })
        datamile.preset({ "shelf", "ambient" }, {
            label = "Ambient",
            description = "Quiet albums",
            predicate = { facet = "genre", value = "Rock" },
            sequence = { order = "alpha" },
            split = { { facet = "genre" } },
            presets = { { "action", "play" } },
        })
        datamile.preset({ "shelf", "aaa" }, {})
        datamile.preset({ "cabinet", "music" }, {
            label = "Music",
            presets = { { "shelf", "ambient" }, { "shelf", "aaa" } },
        })
        "#,
    );
    let eval = engine.evaluate_config(&path).expect("evaluate config");
    let wire = serde_json::to_value(&eval.manifest.presets).expect("serialize");
    assert_eq!(
        wire,
        json!({
            "action": {
                "play": {
                    "label": "Play",
                    "description": "Replace the queue",
                    "action": "play",
                },
            },
            "shelf": {
                "ambient": {
                    "label": "Ambient",
                    "description": "Quiet albums",
                    "predicate": { "facet": "genre", "value": "Rock" },
                    "sequence": { "order": "alpha" },
                    "split": [{ "facet": "genre" }],
                    "presets": [["action", "play"]],
                },
                "aaa": {},
            },
            "cabinet": {
                "music": {
                    "label": "Music",
                    "presets": [["shelf", "ambient"], ["shelf", "aaa"]],
                },
            },
        })
    );
}

/// Omitted Preset fields stay absent from the wire, and each declared field
/// appears exactly as written, with no resolved predicate or sequence default.
/// This catches a loader that adds defaults the config never wrote.
#[test]
fn presets_omit_undeclared_fields_and_resolved_defaults() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.media("album", {})
        datamile.order("alpha", { reads = "album", sort = function() return 1 end })
        datamile.preset({ "shelf", "all" }, {})
        datamile.preset({ "shelf", "ordered" }, { sequence = { order = "alpha" } })
        datamile.preset({ "shelf", "reversed" }, { sequence = { reverse = true } })
        datamile.preset({ "shelf", "filtered" }, { label = "Filtered" })
        "#,
    );
    let eval = engine.evaluate_config(&path).expect("evaluate config");
    let wire = serde_json::to_value(&eval.manifest.presets).expect("serialize");
    assert_eq!(
        wire,
        json!({
            "shelf": {
                "all": {},
                "ordered": { "sequence": { "order": "alpha" } },
                "reversed": { "sequence": { "reverse": true } },
                "filtered": { "label": "Filtered" },
            },
        })
    );
}

const PRESET_BASE: &str = "d.media(\"album\", {})\n\
    datamile.filter(\"owned\", { reads = \"album\", match = function() return true end })\n\
    datamile.order(\"alpha\", { reads = \"album\", sort = function() return 1 end })\n\
    datamile.facet(\"genre\", { reads = \"album\", select = function(value) return value end })\n\
    datamile.action(\"play\", { run = function(_ctx) end })\n";

/// Bad Preset identities, fields, and reference lists fail the load.
/// This catches a malformed declaration that reaches the client.
#[test]
fn preset_declaration_errors_fail_the_load() {
    for (declaration, expected) in [
        (
            "datamile.preset({ \"shelf\", \"a\" }, {})\n\
             datamile.preset({ \"shelf\", \"a\" }, {})",
            "declared twice",
        ),
        (
            "datamile.preset({ \"Shelf\", \"a\" }, {})",
            "name must match [a-z0-9_]+",
        ),
        (
            "datamile.preset({ \"shelf\", \"a-b\" }, {})",
            "name must match [a-z0-9_]+",
        ),
        (
            "datamile.preset({ \"shelf\", \"123\" }, {})",
            "name must not be all digits",
        ),
        (
            "datamile.preset({ \"shelf\", \"\" }, {})",
            "name must be a non-empty string",
        ),
        (
            "datamile.preset({ \"shelf\" }, {})",
            "two-element list [role, name]",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { unknown = true })",
            "unknown field",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { label = 7 })",
            "'label' must be a non-empty string",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { label = \"\" })",
            "'label' must be a non-empty string",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { description = 7 })",
            "'description' must be a non-empty string",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { action = \"missing\" })",
            "unknown action 'missing'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { presets = \"shelf\" })",
            "'presets' must be a list of [role, name] pairs",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { presets = { \"shelf\" } })",
            "two-element list [role, name]",
        ),
    ] {
        let message = preset_error(&format!("{PRESET_BASE}{declaration}\n"));
        assert!(
            message.contains(expected),
            "expected '{expected}' in {message}"
        );
    }
}

/// Unknown references, split leaves, and query values fail the load.
/// This catches a typo in a Preset reference or query that reaches the client.
#[test]
fn preset_reference_and_query_errors_fail_the_load() {
    for (declaration, expected) in [
        (
            "datamile.preset({ \"shelf\", \"a\" }, { presets = { { \"shelf\", \"missing\" } } })",
            "unknown preset ['shelf', 'missing'] in 'presets'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { presets = { { \"shelf\", \"a\" } } })",
            "preset cycle",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { predicate = { filter = \"missing\" } })",
            "unknown filter 'missing'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { predicate = { facet = \"missing\" } })",
            "unknown facet 'missing'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { predicate = { order = \"missing\" } })",
            "unknown order 'missing'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { predicate = {} })",
            "must carry one form",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { sequence = {} })",
            "must carry 'order' or 'reverse'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { sequence = { order = \"missing\" } })",
            "unknown order 'missing'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { split = {} })",
            "split: expected an array",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { split = { { facet = \"missing\" } } })",
            "unknown facet 'missing'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { split = { { facet = \"genre\" }, { facet = \"genre\" } } })",
            "duplicate facet 'genre'",
        ),
        (
            "datamile.preset({ \"shelf\", \"a\" }, { split = { { facet = \"genre\", extra = 1 } } })",
            "unknown field 'extra'",
        ),
    ] {
        let message = preset_error(&format!("{PRESET_BASE}{declaration}\n"));
        assert!(
            message.contains(expected),
            "expected '{expected}' in {message}"
        );
    }
}

/// A direct or indirect Preset cycle fails the load.
/// This catches a cycle that would make the client walk forever.
#[test]
fn preset_cycles_fail_the_load() {
    let direct = preset_error(
        "d.media(\"album\", {})\n\
         datamile.preset({ \"shelf\", \"a\" }, { presets = { { \"shelf\", \"b\" } } })\n\
         datamile.preset({ \"shelf\", \"b\" }, { presets = { { \"shelf\", \"a\" } } })\n",
    );
    assert!(direct.contains("preset cycle"), "{direct}");

    let indirect = preset_error(
        "d.media(\"album\", {})\n\
         datamile.preset({ \"shelf\", \"a\" }, { presets = { { \"shelf\", \"b\" } } })\n\
         datamile.preset({ \"shelf\", \"b\" }, { presets = { { \"shelf\", \"c\" } } })\n\
         datamile.preset({ \"shelf\", \"c\" }, { presets = { { \"shelf\", \"a\" } } })\n",
    );
    assert!(indirect.contains("preset cycle"), "{indirect}");
}

struct RecordingHost {
    calls: Mutex<Vec<MpdCommand>>,
    fail: Option<String>,
    session: Option<crate::SessionObject>,
}

impl RecordingHost {
    fn new() -> Arc<Self> {
        Self::with(None, None)
    }

    fn failing(message: &str) -> Arc<Self> {
        Self::with(Some(message.to_string()), None)
    }

    fn with_session(session: crate::SessionObject) -> Arc<Self> {
        Self::with(None, Some(session))
    }

    fn with(fail: Option<String>, session: Option<crate::SessionObject>) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            fail,
            session,
        })
    }
}

impl MpdHost for RecordingHost {
    fn session(&self) -> Result<crate::SessionObject, String> {
        if let Some(session) = &self.session {
            return Ok(session.clone());
        }
        Err(self
            .fail
            .clone()
            .unwrap_or_else(|| "MPD connection is down".to_string()))
    }

    fn call(&self, command: MpdCommand) -> Result<(), String> {
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        self.calls.lock().expect("calls lock").push(command);
        Ok(())
    }
}

fn empty_action_input() -> ActionInput {
    ActionInput {
        locks: Vec::new(),
        targets: Vec::new(),
        options: Vec::new(),
        isatty: false,
    }
}

fn as_host(host: &Arc<RecordingHost>) -> Arc<dyn MpdHost> {
    host.clone()
}

/// `d.mpd` exists only during an Action and sends one named call per function.
/// This catches a missing field, a wrong function name, or a table leak.
#[test]
fn action_mpd_queue_commands_send_named_calls() {
    let MusicSetup {
        _dir,
        mut engine,
        path,
        music,
    } = setup_music(
        r#"
        d.config({ mpd = { enabled = true, music_directory = "$MUSIC" } })
        d.action("probe", {
            run = function(_ctx)
                d.mpd.replace({ "$MUSIC/A/01.flac", "https://remote/x.flac" }, { start = 2 })
                d.mpd.add({ "$MUSIC/A/02.flac", "$MUSIC/A/01.flac", "$MUSIC/A/02.flac" }, { at = 3 })
                d.mpd.remove(7)
                d.mpd.move(7, 4)
                d.mpd.clear()
                d.mpd.shuffle()
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    assert!(!env_value::<bool>(&engine, "(d.mpd ~= nil)"));

    let host = RecordingHost::new();
    engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            Some(&as_host(&host)),
            &config_dir_of(&path),
        )
        .expect("action runs");
    assert!(!env_value::<bool>(&engine, "(d.mpd ~= nil)"));

    let calls = host.calls.lock().expect("calls lock");
    assert_queue_calls(&calls, &music);
}

fn assert_queue_calls(calls: &[MpdCommand], music: &str) {
    assert_eq!(
        calls,
        [
            MpdCommand::Replace {
                paths: vec![
                    format!("{music}/A/01.flac"),
                    "https://remote/x.flac".to_string(),
                ],
                start: 2,
            },
            MpdCommand::Add {
                paths: vec![
                    format!("{music}/A/02.flac"),
                    format!("{music}/A/01.flac"),
                    format!("{music}/A/02.flac"),
                ],
                at: Some(3),
            },
            MpdCommand::Remove { id: 7 },
            MpdCommand::Move { id: 7, position: 4 },
            MpdCommand::Clear,
            MpdCommand::Shuffle,
        ]
    );
}

/// Bad arguments fail before the host receives any call.
/// This catches an argument check that happens after the seam call.
#[test]
fn action_mpd_rejects_bad_arguments_before_call() {
    for (call, expected) in [
        ("d.mpd.remove(\"x\")", "id"),
        ("d.mpd.move(7, -1)", "position"),
    ] {
        let (_dir, mut engine, path) = setup(&format!(
            "d.config({{ mpd = {{ enabled = false }} }})
             d.action(\"probe\", {{ run = function(_ctx) {call} end }})"
        ));
        engine.evaluate_config(&path).expect("evaluate config");
        let host = RecordingHost::new();
        let error = engine
            .execute_action_with_host(
                "probe",
                &empty_action_input(),
                Some(&as_host(&host)),
                &config_dir_of(&path),
            )
            .expect_err("the action must fail");
        let message = format!("{error:#}");
        assert!(message.contains("d.mpd."), "{message}");
        assert!(message.contains(expected), "{message}");
        assert!(
            host.calls.lock().expect("calls lock").is_empty(),
            "a failed call must send nothing"
        );
    }
}

/// Disabled MPD and a down host both fail with errors naming the operation.
#[test]
fn action_mpd_reports_disabled_and_connection_down() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.config({ mpd = { enabled = false } })
        d.action("probe", { run = function(_ctx) d.mpd.clear() end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let error = engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            None,
            &config_dir_of(&path),
        )
        .expect_err("disabled MPD must fail");
    let message = format!("{error:#}");
    assert!(message.contains("MPD is disabled"), "{message}");
    assert!(message.contains("d.mpd.clear"), "{message}");

    let MusicSetup {
        _dir,
        mut engine,
        path,
        music: _,
    } = setup_music(
        r#"
        d.config({ mpd = { enabled = true, music_directory = "$MUSIC" } })
        d.action("probe", { run = function(_ctx) d.mpd.clear() end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let host = RecordingHost::failing("MPD connection is down for clear");
    let error = engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            Some(&as_host(&host)),
            &config_dir_of(&path),
        )
        .expect_err("a down host must fail");
    let message = format!("{error:#}");
    assert!(message.contains("MPD connection is down"), "{message}");
    assert!(message.contains("d.mpd.clear"), "{message}");
}

/// `d.mpd.session()` returns the disabled lifecycle object without a host.
/// This catches a session reader that fails as disabled or invents a player.
#[test]
fn action_mpd_session_reports_disabled() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.config({ mpd = { enabled = false } })
        d.action("probe", { run = function(_ctx) PROBE = d.mpd.session().state end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            None,
            &config_dir_of(&path),
        )
        .expect("session reads the disabled lifecycle state");
    let seen: String = env_value(&engine, "PROBE");
    assert_eq!(seen, "disabled");
}

/// `d.mpd.session()` reports the unavailable lifecycle state from the host.
/// This catches a session reader that hides the no-sample state.
#[test]
fn action_mpd_session_reports_unavailable() {
    let MusicSetup {
        _dir,
        mut engine,
        path,
        music: _,
    } = setup_music(
        r#"
        d.config({ mpd = { enabled = true, music_directory = "$MUSIC" } })
        d.action("probe", { run = function(_ctx) PROBE = d.mpd.session().state end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let host = RecordingHost::with_session(crate::SessionObject::Unavailable);

    engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            Some(&as_host(&host)),
            &config_dir_of(&path),
        )
        .expect("session reads the unavailable lifecycle state");
    let seen: String = env_value(&engine, "PROBE");
    assert_eq!(seen, "unavailable");
}

/// Argument errors fire before the service state error on a disabled service.
/// This catches a pre-check that hides a malformed call behind disabled.
#[test]
fn action_mpd_argument_error_precedes_disabled_error() {
    let (_dir, mut engine, path) = setup(
        r#"
        d.config({ mpd = { enabled = false } })
        d.action("probe", { run = function(_ctx) d.mpd.set_volume(101) end })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");

    let error = engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            None,
            &config_dir_of(&path),
        )
        .expect_err("the bad argument must fail");
    let message = format!("{error:#}");
    assert!(message.contains("percent"), "{message}");
    assert!(!message.contains("MPD is disabled"), "{message}");
}

/// Full player and settings primitives map to the documented commands and
/// argument types, in call order.
/// This catches a missing function, a wrong unit, or a swapped mode string.
#[test]
fn action_mpd_player_and_settings_commands() {
    let MusicSetup {
        _dir,
        mut engine,
        path,
        music: _,
    } = setup_music(
        r#"
        d.config({ mpd = { enabled = true, music_directory = "$MUSIC" } })
        d.action("probe", {
            run = function(_ctx)
                d.mpd.play()
                d.mpd.jump(7)
                d.mpd.pause()
                d.mpd.resume()
                d.mpd.stop()
                d.mpd.next()
                d.mpd.previous()
                d.mpd.seek(5.5)
                d.mpd.seek_by(2)
                d.mpd.seek_by(-3)
                d.mpd.seek_id(7, 4)
                d.mpd.set_volume(80)
                d.mpd.set_repeat(true)
                d.mpd.set_random(false)
                d.mpd.set_single("oneshot")
                d.mpd.set_consume(true)
                d.mpd.set_crossfade(2.5)
                d.mpd.set_replay_gain("album")
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let host = RecordingHost::new();
    engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            Some(&as_host(&host)),
            &config_dir_of(&path),
        )
        .expect("action runs");

    let calls = host.calls.lock().expect("calls lock");
    assert_eq!(
        *calls,
        [
            MpdCommand::Play,
            MpdCommand::Jump { id: 7 },
            MpdCommand::Pause,
            MpdCommand::Resume,
            MpdCommand::Stop,
            MpdCommand::Next,
            MpdCommand::Previous,
            MpdCommand::Seek {
                absolute: Duration::from_secs_f64(5.5),
            },
            MpdCommand::SeekBy {
                direction: SeekDirection::Forward,
                amount: Duration::from_secs(2),
            },
            MpdCommand::SeekBy {
                direction: SeekDirection::Backward,
                amount: Duration::from_secs(3),
            },
            MpdCommand::SeekId {
                id: 7,
                absolute: Duration::from_secs(4),
            },
            MpdCommand::SetVolume { percent: 80 },
            MpdCommand::SetRepeat { on: true },
            MpdCommand::SetRandom { on: false },
            MpdCommand::SetSingle {
                mode: SingleMode::Oneshot,
            },
            MpdCommand::SetConsume { on: true },
            MpdCommand::SetCrossfade {
                duration: Duration::from_secs_f64(2.5),
            },
            MpdCommand::SetReplayGain {
                mode: ReplayGainMode::Album,
            },
        ]
    );
}

/// `d.mpd.session()` returns the session object from the host at call time.
/// This catches a session call that queries MPD or returns a different shape.
#[test]
fn action_mpd_session_returns_the_host_session() {
    let MusicSetup {
        _dir,
        mut engine,
        path,
        music: _,
    } = setup_music(
        r#"
        d.config({ mpd = { enabled = true, music_directory = "$MUSIC" } })
        d.action("probe", {
            run = function(_ctx)
                local s = d.mpd.session()
                PROBE = s.state .. "|" .. tostring(s.elapsed) .. "|"
                    .. tostring(s.current.id) .. "|" .. s.items[1].path .. "|"
                    .. s.items[1].tags.Title[1]
            end,
        })
        "#,
    );
    engine.evaluate_config(&path).expect("evaluate config");
    let session = crate::SessionObject::Player(crate::PlayerSession {
        state: datamile_mpd::PlayerState::Playing,
        volume: 80,
        repeat: false,
        random: false,
        single: datamile_mpd::SingleMode::Disabled,
        consume: false,
        crossfade: 0.0,
        elapsed: 12.5,
        duration: Some(100.0),
        current: Some(crate::SessionCurrent { position: 0, id: 7 }),
        items: vec![crate::SessionItem {
            id: 7,
            position: 0,
            path: "/music/A/01.flac".to_string(),
            duration: Some(100.0),
            tags: std::collections::BTreeMap::from([(
                "Title".to_string(),
                vec!["T".to_string()],
            )]),
            owners: Vec::new(),
        }],
    });
    let host = RecordingHost::with_session(session);
    engine
        .execute_action_with_host(
            "probe",
            &empty_action_input(),
            Some(&as_host(&host)),
            &config_dir_of(&path),
        )
        .expect("action runs");
    let seen: String = env_value(&engine, "PROBE");
    assert_eq!(seen, "playing|12.5|7|/music/A/01.flac|T");
}

/// Invalid ids, positions, seconds, percents, modes, and types fail with
/// errors naming the function and argument.
/// This catches a bad Lua value that reaches MPD as a guessed default.
#[test]
fn action_mpd_rejects_bad_player_arguments() {
    for (call, argument) in [
        ("d.mpd.jump(\"x\")", "id"),
        ("d.mpd.seek(-1)", "seconds"),
        ("d.mpd.seek_by(\"x\")", "seconds"),
        ("d.mpd.seek_id(7, -1)", "seconds"),
        ("d.mpd.set_volume(101)", "percent"),
        ("d.mpd.set_volume(1.5)", "percent"),
        ("d.mpd.set_repeat(\"yes\")", "on"),
        ("d.mpd.set_single(\"bad\")", "mode"),
        ("d.mpd.set_replay_gain(\"bad\")", "mode"),
    ] {
        let MusicSetup {
            _dir,
            mut engine,
            path,
            music: _,
        } = setup_music(&format!(
            "d.config({{ mpd = {{ enabled = true, music_directory = \"$MUSIC\" }} }})
             d.action(\"probe\", {{ run = function(_ctx) {call} end }})"
        ));
        engine.evaluate_config(&path).expect("evaluate config");
        let host = RecordingHost::new();
        let error = engine
            .execute_action_with_host(
                "probe",
                &empty_action_input(),
                Some(&as_host(&host)),
                &config_dir_of(&path),
            )
            .expect_err("the action must fail");
        let message = format!("{error:#}");
        assert!(message.contains("d.mpd."), "{message}");
        assert!(message.contains(argument), "{message}");
        assert!(
            host.calls.lock().expect("calls lock").is_empty(),
            "a failed call must send nothing"
        );
    }
}
