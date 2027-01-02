//! In-crate unit tests: pieces that need no live server and no fixture.
//!
//! Everything that drives HTTP, actions, images or hot reload against a real
//! daemon lives in `crates/datamile-tests/`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use datamile_domain::worker_pool::PoolCost;
use datamile_domain::{
    ActionInput, ActionLock, ActionTarget, ConfigSnapshot, EvaluationRequest,
    MediaEngine, MpdHost, PlayerSession, SessionCurrent, SessionItem, SessionObject,
};
use datamile_logic::{
    BytecodeChunk, EntityChunks, EntityRecord, EvaluatedEntity, LocationOwner,
    LogicEngine, LogicManifest, SortKey, ViewBucket, ViewResponse, ViewTarget, ViewTrees,
};
use datamile_mpd::{MpdConfig, PlayerState, SingleMode};
use notify::{RecursiveMode, Watcher};
use serde_json::{Value, json};

use crate::state::{ImageClaim, ImageTaskRegistry, ServerState};

const ALBUM: &str = "album";
const BOOK: &str = "book";

fn lock_json(media_type: &str, id: &str, tracks: &[(&str, Value)]) -> Value {
    let track_nodes: Vec<Value> = tracks
        .iter()
        .map(|(path, extra)| {
            let mut track = json!({
                "location": { "kind": "file", "path": path, "mtime": 1, "byte_size": 2 },
                "tags": {}
            });
            if let Some(extra) = extra.as_object() {
                for (k, v) in extra {
                    track[k] = v.clone();
                }
            }
            track
        })
        .collect();

    json!({
        (media_type): {
            "id": id,
            "location": { "kind": "dir", "path": "/lib/a" },
            "tags": {},
            "objects": {},
            "images": {},
            "nodes": { "track": track_nodes }
        }
    })
}

fn record_chunks() -> EntityChunks {
    EntityChunks::new(
        BytecodeChunk::from_bytes(b"full-lock".to_vec()),
        BTreeMap::new(),
    )
}

fn record(media_type: &str, id: &str, lock: &Value) -> EntityRecord {
    EntityRecord {
        media_type: media_type.to_string(),
        id: id.to_string(),
        path: PathBuf::from("/library").join(media_type).join(id),
        raw_json: Arc::from(lock.to_string()),
        locations: vec![LocationOwner {
            path: PathBuf::from("/library").join(media_type).join(id),
            steps: Vec::new(),
        }],
        image_namespaces: Vec::new(),
        chunks: record_chunks(),
    }
}

fn manifest() -> LogicManifest {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "reads": ["album.tags.genre"] } },
        "facets": { "genre": { "reads": ["album.tags.genre"], "values": ["Jazz", "Rock"] } },
        "orders": { "alpha": { "reads": ["album.tags.genre"] } }
    }))
    .expect("manifest fixture");
    manifest.normalize();
    manifest
}

/// An engine with no manifest and no entities, like an empty `init.lua`.
fn empty_engine() -> LogicEngine {
    let mut engine =
        LogicEngine::new(PathBuf::from("/config/init.lua"), LogicManifest::default());
    engine.build_cache();
    engine
}

fn album_eval() -> EvaluatedEntity {
    EvaluatedEntity {
        filters: BTreeSet::from(["owned".to_string()]),
        facets: HashMap::from([("genre".to_string(), vec!["Rock".to_string()])]),
        orders: HashMap::from([("alpha".to_string(), SortKey::String("a".to_string()))]),
    }
}

/// The one-media book result the fixtures use.
fn books_eval() -> EvaluatedEntity {
    EvaluatedEntity::default()
}

fn engine_with(entries: &[(&str, &str, EvaluatedEntity)]) -> LogicEngine {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    for (media_type, id, eval) in entries {
        engine
            .upsert_entity(
                record(
                    media_type,
                    id,
                    &lock_json(media_type, id, &[("/lib/a/01.flac", json!({}))]),
                ),
                Vec::new(),
                eval.clone(),
            )
            .expect("entity ingests");
    }
    engine.build_cache();
    engine
}

/// A minimal `init.lua`. The snapshot it loads carries the storage paths and
/// one generic action; each test builds the manifest it needs separately.
const TEST_CONFIG: &str = "
 d.config({
     storage = { cache = \"../cache\" },
     server = { host = \"127.0.0.1\", port = 0 },
     mpd = { enabled = false },
 })
 d.media(\"album\", {
     init = d.fs.joinpath(REGISTRY.config_dir, \"../library\"),
     select = function() return {} end,
     id = function() return \"x\" end,
 })
 d.action(\"open_folder\", {
     run = function(_ctx) end,
 })
";

/// A real config snapshot and the temp dir its paths point into.
///
/// `ConfigSnapshot` is built only by the media engine, so the tests load a
/// small `init.lua` instead of hand-building the type.
fn test_snapshot_with(config: &str) -> (tempfile::TempDir, ConfigSnapshot) {
    let root = tempfile::TempDir::new().expect("temp dir");
    let config_dir = root.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::create_dir_all(root.path().join("cache")).expect("cache dir");
    std::fs::create_dir_all(root.path().join("library")).expect("library dir");

    let config_path = config_dir.join("init.lua");
    std::fs::write(&config_path, config).expect("write test config");

    let (snapshot, _vm) = MediaEngine::new(config_path)
        .load()
        .expect("the test config loads");

    (root, snapshot)
}

fn test_snapshot() -> (tempfile::TempDir, ConfigSnapshot) {
    test_snapshot_with(TEST_CONFIG)
}

/// A test `ServerState` plus the temp dir its config paths point into.
///
/// `Deref` lets the tests pass it where a `&ServerState` is expected. The media
/// engine is a dummy: these tests only read the logic index and the config.
pub(crate) struct TestState {
    state: Arc<ServerState>,
    #[allow(dead_code, reason = "the temp dir keeps the config paths alive")]
    root: tempfile::TempDir,
}

impl std::ops::Deref for TestState {
    type Target = ServerState;

    fn deref(&self) -> &ServerState {
        &self.state
    }
}

fn test_state_with_config(logic: LogicEngine, config: &str) -> TestState {
    let media = Arc::new(MediaEngine::new(PathBuf::from("/config/init.lua")));
    let actor = crate::lua_actor::LuaActor::start(Arc::clone(&media)).expect("actor");
    let (root, snapshot) = test_snapshot_with(config);
    let startup = crate::Startup { logic, snapshot };

    let state = Arc::new(ServerState::new(
        startup,
        actor,
        media,
        crate::ShutdownSignal::default(),
        Arc::new(PoolCost::new()),
    ));

    TestState { state, root }
}

fn test_state(logic: LogicEngine) -> TestState {
    test_state_with_config(logic, TEST_CONFIG)
}

/// A minimal loaded server state for the control-session unit tests.
pub(crate) fn empty_test_state() -> TestState {
    test_state(empty_engine())
}

impl TestState {
    pub(crate) fn server(&self) -> &Arc<ServerState> {
        &self.state
    }
}

/// Whether a future is pending on its first poll.
fn first_poll_is_pending<F: std::future::Future>(future: std::pin::Pin<&mut F>) -> bool {
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    future.poll(&mut context).is_pending()
}

/// A pass the pool cannot pay for runs on the actor, and a pass it can pay for
/// runs on the worker pool. Both return one evaluation per request, in order.
///
/// The gate is driven by measured cost, so the test sets the two numbers
/// instead of guessing a count: an hour per VM open keeps the actor, and a free
/// VM open pays for the pool.
#[test]
fn evaluate_requests_returns_one_result_per_request_on_both_paths() {
    let (_root, snapshot) = test_snapshot();
    let media = Arc::new(MediaEngine::new(snapshot.state.config_path.clone()));
    let actor = crate::lua_actor::LuaActor::start(Arc::clone(&media)).expect("actor");
    actor.reload().expect("reload");

    let request = |_index: usize| EvaluationRequest {
        media_type: Arc::from("album"),
        read_chunks: Arc::new(BTreeMap::new()),
    };
    let cost = PoolCost::new();
    cost.record_per_item(Duration::from_millis(1));

    cost.record_boot(Duration::from_secs(3600));
    let small = crate::evaluate::evaluate_requests(
        &actor,
        &snapshot.state.config_path,
        Some(4),
        vec![request(0)],
        &cost,
    )
    .expect("actor pass");
    assert_eq!(small.len(), 1);

    cost.record_boot(Duration::ZERO);
    let large = crate::evaluate::evaluate_requests(
        &actor,
        &snapshot.state.config_path,
        Some(4),
        (0..32).map(request).collect(),
        &cost,
    )
    .expect("pool pass");
    assert_eq!(large.len(), 32);
}

/// Target resolution reads the indexed `raw_json`, not the lock on disk. The
/// index holds an entity that no lock file backs, so a resolver that reads disk
/// fails this call.
#[test]
fn action_targets_resolve_from_the_index_only() {
    let state = test_state(engine_with(&[(ALBUM, "A", album_eval())]));
    let target = ActionTarget {
        media: ALBUM.to_string(),
        id: "A".to_string(),
        steps: None,
    };

    let resolved = state
        .resolve_named_locks("open_folder", std::slice::from_ref(&target))
        .expect("resolve from the index");

    assert_eq!(resolved.locks.len(), 1);
    assert_eq!(resolved.locks[0].entity.id, "A");
    assert_eq!(resolved.targets[0].lock_index, 1);
    assert!(resolved.targets[0].steps.is_none());

    let chunks = state
        .resolve_named_execution("open_folder", &[target])
        .expect("resolve chunks from the index");
    assert_eq!(chunks.locks.len(), 1);
    let ActionLock::Bytecode(chunk) = &chunks.locks[0] else {
        panic!("an executing action must use the full-lock chunk");
    };
    assert_eq!(chunk.bytes(), b"full-lock");
}

/// A stored lock that is no longer valid JSON fails the resolution naming the
/// Media type and Entity id.
///
/// This catches a resolver that drops a corrupt Lock or reports a generic
/// error.
#[test]
fn corrupt_stored_lock_names_the_entity() {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    let mut broken = record(
        ALBUM,
        "A",
        &lock_json(ALBUM, "A", &[("/lib/a/01.flac", json!({}))]),
    );
    broken.raw_json = Arc::from("not json");
    engine
        .upsert_entity(broken, Vec::new(), album_eval())
        .expect("entity ingests");
    engine.build_cache();
    let state = test_state(engine);
    let target = ActionTarget {
        media: ALBUM.to_string(),
        id: "A".to_string(),
        steps: None,
    };

    let error = state
        .resolve_named_locks("open_folder", &[target])
        .expect_err("corrupt lock must fail");
    let message = error.message();
    assert!(message.contains("unreadable"), "{message}");
    assert!(message.contains(ALBUM), "{message}");
    assert!(message.contains('A'), "{message}");
}

/// One broadcast subscriber receives a publish sent after it subscribes.
///
/// This catches a socket writer that misses state changes sent before its
/// receive loop starts.
#[tokio::test]
async fn a_subscriber_receives_a_publish_sent_after_it_subscribes() {
    let state = test_state(engine_with(&[]));
    let publish = crate::state::StatePublish {
        revision: 1,
        session: Some(SessionObject::Unavailable),
        ..crate::state::StatePublish::default()
    };

    let mut events = state.events.subscribe();
    let _ = state.events.send(publish);

    let received = events
        .try_recv()
        .expect("the publish must reach the subscriber");
    assert_eq!(received.revision, 1);
    assert_eq!(received.session, Some(SessionObject::Unavailable));
}

/// One owner renders a path; the next waiter is told when the owner finishes.
#[test]
fn image_registry_singleflights_and_notifies() {
    let registry = Arc::new(ImageTaskRegistry::default());
    let path = PathBuf::from("/cache/master.qoi");

    let ImageClaim::Claimed(mut guard) = registry.claim(path.clone()) else {
        panic!("first claim must own the path");
    };

    let ImageClaim::InFlight(mut rx) = registry.claim(path.clone()) else {
        panic!("second claim must wait");
    };

    guard.succeed();
    drop(guard);

    assert!(*rx.borrow_and_update());
    assert!(matches!(registry.claim(path), ImageClaim::Claimed(_)));
}

/// A failed in-flight wait answers `500`, never a quiet `404`.
///
/// The failure this catches is an ignored wait error that falls through to the
/// not-found answer.
#[tokio::test]
async fn image_route_returns_500_when_in_flight_wait_fails() {
    use axum::extract::{Path as AxumPath, Query, State};
    use axum::http::{HeaderMap, Method};

    let state = test_state(empty_engine());
    let cache_root = state.config_snapshot().await.state.cache_root.clone();
    let address = "0123456789abcdef";
    let master = datamile_images::master_path(&cache_root, address);
    let ImageClaim::Claimed(guard) = state.images.claim(master) else {
        panic!("the owner claim must start");
    };

    let state_for_request = Arc::clone(&state.state);
    let mut request = Box::pin(async move {
        crate::api::images::image(
            Method::GET,
            AxumPath(format!("{address}.png")),
            Query(crate::api::images::ImageQuery {
                size: None,
                filter: None,
                quality: None,
                cache: None,
            }),
            State(state_for_request),
            HeaderMap::new(),
        )
        .await
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(500), &mut request)
            .await
            .is_err(),
        "the route must wait for the in-flight owner"
    );
    drop(guard);

    let response = request.await;
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("response body");
    let json: Value = serde_json::from_slice(&body).expect("error json");
    assert_eq!(json["error"], json!("Image render task failed"));
}

/// Server load runs the MPD translation base lookup on the blocking pool and
/// returns its path error.
///
/// This catches a filesystem lookup that blocks the async runtime thread.
#[tokio::test]
async fn load_returns_mpd_base_error_off_the_async_thread() {
    let (root, _snapshot) = test_snapshot();
    let home = root.path().join("home");
    std::fs::create_dir_all(&home).expect("home dir");
    let config_path = root.path().join("config/init.lua");
    let observed = Arc::new(std::sync::Mutex::new(None));
    let lookup_observed = Arc::clone(&observed);
    let test_thread = std::thread::current().id();

    let Err(error) = crate::Server::load_under_home_with(config_path, &home, move |_mpd| {
        *lookup_observed.lock().expect("record thread") =
            Some(std::thread::current().id());
        Err(anyhow::anyhow!(
            "mpd.music_directory '/missing' cannot be resolved: No such file or directory"
        ))
    })
    .await
    else {
        panic!("load must return the path error");
    };

    assert!(error.to_string().contains("cannot be resolved"));
    let recorded = observed
        .lock()
        .expect("recorded thread")
        .expect("lookup ran");
    assert_ne!(recorded, test_thread);
}

/// A client dials one normalised authority, so a wildcard bind still reaches
/// the daemon and an IPv6 literal carries its brackets.
#[test]
fn client_authority_dials_a_reachable_address() {
    for (host, port, expected) in [
        ("127.0.0.1", 8000, "127.0.0.1:8000"),
        ("192.168.1.50", 8000, "192.168.1.50:8000"),
        ("0.0.0.0", 9000, "127.0.0.1:9000"),
        ("::", 8000, "[::1]:8000"),
        ("fd00::1", 8001, "[fd00::1]:8001"),
        ("", 8000, "127.0.0.1:8000"),
        ("127.0.0.1", 0, "127.0.0.1:8000"),
    ] {
        assert_eq!(
            crate::client_authority(host, port),
            expected,
            "host '{host}' port {port}"
        );
    }
}

/// The path lookup keeps one owner per media type in sorted order, so the
/// server never ranks them.
#[test]
fn path_owners_keeps_both_media_types_without_a_preference() {
    let mut engine = engine_with(&[]);
    let path = PathBuf::from("/library/shared.flac");

    let mut album = record(
        ALBUM,
        "a",
        &lock_json(ALBUM, "a", &[("/lib/a/01.flac", json!({}))]),
    );
    album.locations = vec![LocationOwner {
        path: path.clone(),
        steps: Vec::new(),
    }];
    engine
        .upsert_entity(album, Vec::new(), album_eval())
        .expect("album ingests");

    let mut vinyl = record(
        "vinyl",
        "a",
        &lock_json("vinyl", "a", &[("/lib/a/01.flac", json!({}))]),
    );
    vinyl.locations = vec![LocationOwner {
        path: path.clone(),
        steps: Vec::new(),
    }];
    engine
        .upsert_entity(vinyl, Vec::new(), EvaluatedEntity::default())
        .expect("vinyl ingests");

    let owners: Vec<&str> = engine.path_owners[&path]
        .iter()
        .map(|owner| owner.media.as_str())
        .collect();

    assert_eq!(owners, vec![ALBUM, "vinyl"]);
}

/// The serve loop must stop when the shutdown signal fires and return `Ok(())`.
///
/// Returning `Ok(())` is what releases the instance lock and lets the next
/// start bind a new address. This catches a serve loop that only stops when
/// the process is killed.
#[tokio::test]
async fn serving_stops_when_shutdown_is_requested() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a free loopback port");
    let shutdown = crate::ShutdownSignal::default();
    let serving = tokio::spawn(crate::serve(
        listener,
        axum::Router::new(),
        shutdown.clone(),
    ));

    // The request may land before the loop waits. `notify_one` stores the
    // permit, so the wait still returns at once.
    shutdown.request();

    let result = tokio::time::timeout(std::time::Duration::from_secs(5), serving)
        .await
        .expect("the serve loop must stop")
        .expect("the serve task must not panic");

    assert!(result.is_ok(), "a clean stop returns Ok: {result:?}");
}

/// A reload that changes `server.host` or `server.port` is reported so the
/// server can stop and let the next start bind the new address.
#[test]
fn a_reload_that_moves_the_bound_address_is_reported() {
    for (old_host, old_port, new_host, new_port) in [
        ("127.0.0.1", 8000, "127.0.0.1", 8000),
        ("", 8000, "127.0.0.1", 8000),
        ("127.0.0.1", 0, "127.0.0.1", 8000),
    ] {
        assert_eq!(
            crate::reload::bind_change(old_host, old_port, new_host, new_port),
            None,
            "{old_host}:{old_port} -> {new_host}:{new_port} is the same bind"
        );
    }

    for (old_host, old_port, new_host, new_port) in [
        ("127.0.0.1", 8000, "0.0.0.0", 8000),
        ("127.0.0.1", 8000, "192.168.1.50", 8000),
        ("127.0.0.1", 8000, "127.0.0.1", 9000),
        ("::", 8000, "::1", 8000),
    ] {
        let message = crate::reload::bind_change(old_host, old_port, new_host, new_port)
            .unwrap_or_else(|| panic!("{old_host}:{old_port} -> {new_host}:{new_port}"));
        assert!(message.contains("stopping"), "message: {message}");
    }
}

/// Builds a `ServerState` from a real temp configuration that can reload.
async fn reload_test_state(
    config: &str,
) -> (tempfile::TempDir, PathBuf, Arc<ServerState>) {
    let root = tempfile::TempDir::new().expect("temp dir");
    let config_dir = root.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    for dir in ["cache", "state", "library"] {
        std::fs::create_dir_all(root.path().join(dir)).expect("storage dir");
    }
    let config_path = config_dir.join("init.lua");
    std::fs::write(&config_path, config).expect("write test config");

    let media = Arc::new(MediaEngine::new(config_path.clone()));
    let actor = crate::lua_actor::LuaActor::start(Arc::clone(&media)).expect("actor");
    let load_actor = actor.clone();
    let snapshot = tokio::task::spawn_blocking(move || load_actor.reload())
        .await
        .expect("join load task")
        .expect("load test config");
    let mut logic = LogicEngine::new(
        snapshot.state.config_path.clone(),
        snapshot.manifest.clone(),
    );
    logic.set_declared_media(snapshot.state.media_types());
    logic.build_cache();
    let state = Arc::new(ServerState::new(
        crate::Startup { logic, snapshot },
        actor,
        media,
        crate::ShutdownSignal::default(),
        Arc::new(PoolCost::new()),
    ));

    (root, config_path, state)
}

/// A reload commit waits for a commit gate read side held by an Action or an
/// open control session.
/// This catches a reload that swaps the VM or MPD service under a running
/// Action or open control session.
#[tokio::test]
async fn commit_gate_orders_action_and_reload() {
    let (_root, _config_path, state) = reload_test_state(OLD_RELOAD_CONFIG).await;
    let guard = state.commit_read().await;
    let mut reload = Box::pin(state.reload_config());

    assert!(
        first_poll_is_pending(reload.as_mut()),
        "a reload must wait for the commit gate reader"
    );

    drop(guard);
    drop(reload.await.expect("the reload must succeed"));
}

/// A session resolver keeps the old configuration generation while a reload
/// waits for the commit gate, and sees the new generation after the reload.
/// This catches a resolver that reacquires the commit gate, blocks behind the
/// waiting reload, or reads the new configuration before the committed swap.
#[tokio::test]
async fn pinned_generation_resolves_while_reload_waits() {
    let (_root, config_path, state) = reload_test_state(OLD_RELOAD_CONFIG).await;
    let new_config = format!(
        "{OLD_RELOAD_CONFIG}\nd.action(\"new_action\", {{ run = function(_ctx) end }})\n"
    );
    std::fs::write(&config_path, new_config).expect("write new config");

    let guard = state.commit_read().await;
    let mut reload = Box::pin(state.reload_config());

    assert!(
        first_poll_is_pending(reload.as_mut()),
        "a reload must wait for the commit gate reader"
    );

    let old_ok = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || state.resolve_named_locks("open_folder", &[]).is_ok()
    })
    .await
    .expect("old action task joins");
    assert!(
        old_ok,
        "the pinned generation must still resolve an old Action"
    );

    let missing = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || {
            state
                .resolve_named_locks("new_action", &[])
                .map_err(|error| error.message())
        }
    })
    .await
    .expect("new action task joins")
    .expect_err("the new Action must wait for the committed reload");
    assert!(missing.contains("new_action"));

    drop(guard);
    let snapshot = reload.await.expect("the reload must succeed");
    assert!(snapshot.actions.contains("new_action"));

    let new_ok = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || state.resolve_named_locks("new_action", &[]).is_ok()
    })
    .await
    .expect("new generation task joins");
    assert!(new_ok, "the new generation must resolve the new Action");
}

/// A failed reload that Facet value ordering catches keeps all old state active.
/// This catches a reload that swaps the VM or media state before every
/// fallible step finishes.
#[tokio::test]
async fn a_failed_reload_keeps_the_old_vm_media_state_logic_and_config() {
    let (_root, config_path, state) = reload_test_state(OLD_RELOAD_CONFIG).await;

    std::fs::write(&config_path, NEW_RELOAD_CONFIG).expect("write new config");
    assert!(state.reload_config().await.is_err(), "the reload must fail");
    assert!(state.reload_error().await.is_some());

    let config = state.config_snapshot().await;
    assert!(config.actions.contains("open_folder"));
    assert!(!config.actions.contains("new_action"));
    assert_eq!(config.state.media_types(), ["album"]);

    let init = state.snapshot_payload(Some("INIT"), state.revision()).await;
    assert_eq!(init["filters"], json!(["old_filter"]));
    assert_eq!(init["actions"], json!(["open_folder"]));
    assert!(init["facets"].get("old_facet").is_some());
    assert!(init["facets"].get("boom").is_none());
    assert_eq!(init["media"], json!(["album"]));

    let media_state = state.media.state().expect("media state");
    assert_eq!(media_state.media_types(), ["album"]);

    let input = ActionInput {
        locks: Vec::new(),
        targets: Vec::new(),
        options: Vec::new(),
        isatty: false,
    };
    let action_actor = state.actor.clone();
    tokio::task::spawn_blocking(move || {
        action_actor
            .execute_action("open_folder", input.clone())
            .expect("the old action VM must stay active");
        assert!(
            action_actor.execute_action("new_action", input).is_err(),
            "the new action VM must not be active"
        );
    })
    .await
    .expect("join action task");
}

/// The old config before a failing reload.
const OLD_RELOAD_CONFIG: &str = r#"
d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})
d.media("album", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function() return {} end,
    id = function() return "x" end,
})
d.filter("old_filter", {
    reads = "album.tags",
    match = function(_) return true end,
})
d.facet("old_facet", {
    reads = "album.tags",
    select = function(value) return value end,
})
d.action("open_folder", {
    run = function(_ctx) end,
})
"#;

/// The new config fails while the Facet values hook runs.
const NEW_RELOAD_CONFIG: &str = r#"
d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})
d.media("album", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function() return {} end,
    id = function() return "x" end,
})
d.media("book", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function() return {} end,
    id = function() return "x" end,
})
d.filter("old_filter", {
    reads = "album.tags",
    match = function(_) return true end,
})
d.filter("new_filter", {
    reads = "album.tags",
    match = function(_) return true end,
})
d.facet("old_facet", {
    reads = "album.tags",
    select = function(value) return value end,
})
d.facet("boom", {
    reads = "album.tags",
    select = function(value) return value end,
    values = function(_values) error("boom") end,
})
d.action("open_folder", {
    run = function(_ctx) error("new vm is active") end,
})
d.action("new_action", {
    run = function(_ctx) end,
})
"#;

/// INIT carries the target snapshot: declared media names, primitive name
/// arrays, facet value lists, Preset map, and sorted Action names.
/// This catches missing fields or Entity data in the media section.
#[tokio::test]
async fn init_payload_carries_the_snapshot_fields() {
    let state = test_state(engine_with(&[
        (ALBUM, "Dune", album_eval()),
        (BOOK, "Dune", books_eval()),
    ]));

    let payload = state.snapshot_payload(Some("INIT"), state.revision()).await;

    assert_eq!(payload["type"], json!("INIT"));
    assert_eq!(payload["revision"], json!(state.revision()));
    assert_eq!(payload["media"], json!(["album"]));
    assert_eq!(payload["filters"], json!(["owned"]));
    assert_eq!(payload["orders"], json!(["alpha"]));
    assert_eq!(payload["facets"], json!({ "genre": ["Jazz", "Rock"] }));
    assert_eq!(payload["presets"], json!({}));
    assert_eq!(payload["actions"], json!(["open_folder"]));
}

/// Snapshot names use natural order and each Facet carries its ordered values.
/// This catches a snapshot that leaks declaration order or misnames the Facet map.
#[tokio::test]
async fn init_payload_sorts_names_naturally_and_reports_facets() {
    let mut custom: LogicManifest = serde_json::from_value(json!({
        "filters": {
            "filter10": { "reads": ["album.tags.genre"] },
            "filter2": { "reads": ["album.tags.genre"] }
        },
        "facets": {
            "g10": { "reads": ["album.tags.genre"], "values": ["Rock", "Jazz"] },
            "g2": { "reads": ["album.tags.genre"], "values": [] }
        },
        "orders": {
            "order10": { "reads": ["album.tags.genre"] },
            "order2": { "reads": ["album.tags.genre"] }
        }
    }))
    .expect("manifest fixture");
    custom.normalize();
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), custom);
    engine.build_cache();
    let state = test_state(engine);

    let payload = state.snapshot_payload(Some("INIT"), state.revision()).await;
    let keys = |value: &Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };

    assert_eq!(payload["filters"], json!(["filter2", "filter10"]));
    assert_eq!(payload["orders"], json!(["order2", "order10"]));
    assert_eq!(keys(&payload["facets"]), ["g2", "g10"]);
    assert_eq!(payload["facets"]["g10"], json!(["Rock", "Jazz"]));
    assert_eq!(payload["facets"]["g2"], json!([]));
    assert_eq!(payload["media"], json!(["album"]));
    assert!(payload.get("logic").is_none());
    assert!(payload.get("manifest").is_none());
}

/// A config with no logic declarations still produces empty snapshot sections.
/// This catches missing or invented sections in an empty snapshot.
#[tokio::test]
async fn init_payload_on_an_empty_manifest_is_an_empty_skeleton() {
    let state = test_state(empty_engine());

    let payload = state.snapshot_payload(Some("INIT"), state.revision()).await;

    assert_eq!(payload["type"], json!("INIT"));
    assert_eq!(payload["filters"], json!([]));
    assert_eq!(payload["orders"], json!([]));
    assert_eq!(payload["facets"], json!({}));
    assert_eq!(payload["presets"], json!({}));
    assert_eq!(payload["actions"], json!(["open_folder"]));
}

/// The socket INIT and the HTTP snapshot share one builder, so both transports
/// expose the same fields.
/// This catches two transports that drift or drop the revision.
#[tokio::test]
async fn snapshot_payload_is_shared_with_config_updates() {
    let state = test_state(engine_with(&[]));

    let init = state.snapshot_payload(Some("INIT"), state.revision()).await;
    let http = state.snapshot_payload(None, 7).await;

    assert!(http.get("type").is_none());
    assert_eq!(http["revision"], json!(7));
    for field in ["media", "filters", "orders", "facets", "presets", "actions"] {
        assert_eq!(http[field], init[field], "field {field}");
    }
}

/// With MPD disabled, the server action host returns the disabled session.
/// This catches a host that invents a player state for a disabled service.
#[test]
fn mpd_action_host_returns_the_disabled_session() {
    let logic = Arc::new(std::sync::RwLock::new(LogicEngine::new(
        PathBuf::from("/config/init.lua"),
        LogicManifest::default(),
    )));
    let host = crate::mpd_bridge::ServerMpdHost::new(
        logic,
        crate::mpd_bridge::MpdService::new(crate::ShutdownSignal::default()),
    );

    let session = host.session().expect("disabled session");

    assert_eq!(session, SessionObject::Disabled);
}

/// Shutdown retires the active MPD run and requests its stop signal.
/// This catches a server exit that leaves the MPD tasks alive.
#[tokio::test]
async fn shutdown_retires_the_active_mpd_run() {
    let state = test_state(engine_with(&[]));
    let music = tempfile::TempDir::new().expect("music dir");
    let mpd = MpdConfig {
        enabled: true,
        host: "127.0.0.1".to_string(),
        port: 6600,
        music_directory: Some(music.path().display().to_string()),
    };
    let base = crate::state::mpd_translation_base(&mpd).expect("MPD base");
    let launch = state.state.reconcile_mpd(&mpd, base).expect("MPD launch");
    let stop = launch.stop.clone();
    drop(launch);

    state.retire_mpd();

    assert!(!state.mpd.view().enabled, "the run must be inactive");
    tokio::time::timeout(Duration::from_secs(1), stop.wait())
        .await
        .expect("the run stop signal must fire");
}

/// The index publish path sends no session frame when item owners stay equal,
/// and still advances the revision. Disabled MPD also sends none. This
/// catches a publish that sends a session frame for unchanged owners.
#[tokio::test]
async fn index_publish_sends_no_session_frame_without_owner_change() {
    let music = tempfile::TempDir::new().expect("music dir");
    let config = TEST_CONFIG.replace(
        "mpd = { enabled = false }",
        &format!(
            "mpd = {{ enabled = true, music_directory = \"{}\" }}",
            music.path().display()
        ),
    );
    let state = test_state_with_config(engine_with(&[]), &config);
    let mut events = state.events.subscribe();

    let before = state.revision();
    state.broadcast_config_update().await;
    let equal = events.try_recv().expect("equal publish");
    assert!(equal.session.is_none());
    assert!(equal.revision > before);

    let disabled = test_state(engine_with(&[]));
    let mut events = disabled.events.subscribe();
    disabled.broadcast_config_update().await;
    let publish = events.try_recv().expect("disabled publish");
    assert!(publish.session.is_none());
}

fn empty_player() -> PlayerSession {
    PlayerSession {
        state: PlayerState::Stopped,
        volume: 0,
        repeat: false,
        random: false,
        single: SingleMode::Disabled,
        consume: false,
        crossfade: 0.0,
        elapsed: 0.0,
        duration: None,
        current: None,
        items: Vec::new(),
    }
}

/// One session item with one owner for the delta tests.
fn delta_item() -> SessionItem {
    SessionItem {
        id: 7,
        position: 0,
        path: "/music/A/01.flac".to_string(),
        duration: Some(100.0),
        tags: BTreeMap::from([("Title".to_string(), vec!["One".to_string()])]),
        owners: vec![],
    }
}

/// A player-only session change sends a small delta with its base and revision
/// and omits items that did not change. A revision gap from a publish with no
/// session frame still uses the last session frame revision as the base. This
/// catches a base that follows the global revision instead of the last session
/// frame.
#[test]
fn session_delta_omits_unchanged_items_and_uses_last_session_base() {
    let old = SessionObject::Player(empty_player());
    let new = SessionObject::Player(PlayerSession {
        state: PlayerState::Playing,
        volume: 70,
        elapsed: 12.5,
        duration: Some(100.0),
        ..empty_player()
    });
    let cursor = crate::api::websocket::SessionCursor {
        revision: 10,
        session: Some(old),
    };

    let text = crate::api::websocket::session_frame_choice(&cursor, 15, &new);
    let frame: Value = serde_json::from_str(&text).expect("delta json");

    assert_eq!(frame["type"], json!("SESSIONS_DELTA"));
    assert_eq!(frame["base"], json!(10));
    assert_eq!(frame["revision"], json!(15));
    assert_eq!(frame["mpd"]["state"], json!("playing"));
    assert_eq!(frame["mpd"]["volume"], json!(70));
    assert_eq!(frame["mpd"]["elapsed"], json!(12.5));
    assert_eq!(frame["mpd"]["duration"], json!(100.0));
    assert!(frame["mpd"].get("items").is_none(), "{frame}");
    assert!(frame["mpd"].get("repeat").is_none(), "{frame}");
}

/// A cleared duration and current item serialize as explicit nulls in a delta.
/// This catches a missing field that the client would keep instead of clearing.
#[test]
fn session_delta_writes_explicit_null_fields() {
    let old = SessionObject::Player(PlayerSession {
        duration: Some(100.0),
        current: Some(SessionCurrent { position: 0, id: 7 }),
        ..empty_player()
    });
    let new = SessionObject::Player(empty_player());
    let cursor = crate::api::websocket::SessionCursor {
        revision: 20,
        session: Some(old),
    };

    let text = crate::api::websocket::session_frame_choice(&cursor, 21, &new);
    let frame: Value = serde_json::from_str(&text).expect("delta json");

    assert_eq!(frame["type"], json!("SESSIONS_DELTA"));
    assert_eq!(frame["mpd"]["duration"], Value::Null);
    assert_eq!(frame["mpd"]["current"], Value::Null);
}

/// A queue change sends the complete item array in the delta, not a partial
/// item merge. This catches a delta that would keep stale tags or owners.
#[test]
fn session_delta_replaces_the_whole_item_array() {
    let old = SessionObject::Player(empty_player());
    let new = SessionObject::Player(PlayerSession {
        items: vec![delta_item()],
        ..empty_player()
    });
    let cursor = crate::api::websocket::SessionCursor {
        revision: 30,
        session: Some(old),
    };

    let text = crate::api::websocket::session_frame_choice(&cursor, 31, &new);
    let frame: Value = serde_json::from_str(&text).expect("delta json");

    assert_eq!(frame["type"], json!("SESSIONS_DELTA"));
    assert_eq!(
        frame["mpd"]["items"],
        json!([{
            "id": 7,
            "position": 0,
            "path": "/music/A/01.flac",
            "duration": 100.0,
            "tags": { "Title": ["One"] },
            "owners": [],
        }])
    );
    assert!(frame["mpd"].get("state").is_none(), "{frame}");
}

/// A socket with no session base gets a full frame. A delta that is not
/// smaller than the full frame also falls back to a full frame. This catches a
/// delta that would enlarge a frame or fail on a new socket.
#[test]
fn session_frame_falls_back_to_full_without_a_smaller_delta() {
    let new = SessionObject::Player(PlayerSession {
        state: PlayerState::Playing,
        volume: 10,
        repeat: true,
        random: true,
        single: SingleMode::Enabled,
        consume: true,
        crossfade: 2.0,
        elapsed: 3.0,
        duration: Some(4.0),
        current: Some(SessionCurrent { position: 0, id: 7 }),
        items: vec![delta_item()],
    });
    let no_base = crate::api::websocket::SessionCursor {
        revision: 1,
        session: None,
    };
    let text = crate::api::websocket::session_frame_choice(&no_base, 2, &new);
    let frame: Value = serde_json::from_str(&text).expect("full json");
    assert_eq!(frame["type"], json!("SESSIONS"));
    assert_eq!(frame["mpd"]["state"], json!("playing"));

    let empty_old = crate::api::websocket::SessionCursor {
        revision: 2,
        session: Some(SessionObject::Player(empty_player())),
    };
    let text = crate::api::websocket::session_frame_choice(&empty_old, 3, &new);
    let frame: Value = serde_json::from_str(&text).expect("full json");
    assert_eq!(frame["type"], json!("SESSIONS"));
    assert_eq!(frame["mpd"]["volume"], json!(10));
}

/// A lifecycle session object without a player base serializes its state tag
/// in a full frame. This catches a non-player session sent as a delta or null.
#[test]
fn session_frame_for_disabled_is_full_with_state_object() {
    let cursor = crate::api::websocket::SessionCursor {
        revision: 1,
        session: None,
    };
    let session = SessionObject::Disabled;
    let text = crate::api::websocket::session_frame_choice(&cursor, 2, &session);
    let frame: Value = serde_json::from_str(&text).expect("full json");
    assert_eq!(frame["type"], json!("SESSIONS"));
    assert_eq!(frame["mpd"], json!({ "state": "disabled" }));

    let player_cursor = crate::api::websocket::SessionCursor {
        revision: 2,
        session: Some(SessionObject::Player(empty_player())),
    };
    let text = crate::api::websocket::session_frame_choice(
        &player_cursor,
        3,
        &SessionObject::Unavailable,
    );
    let frame: Value = serde_json::from_str(&text).expect("lifecycle full json");
    assert_eq!(frame["type"], json!("SESSIONS"));
    assert_eq!(frame["mpd"], json!({ "state": "unavailable" }));
}

/// The cache root owns paths at or below it, and prefix-sharing siblings
/// stay outside. This catches a string-prefix check that ignores `/tmp/cache2`
/// for the root `/tmp/cache` or drops an outside media path.
#[test]
fn watched_paths_drop_the_cache_root_and_keep_outside_paths() {
    let cache = Path::new("/tmp/cache");
    let paths = [
        PathBuf::from("/tmp/cache"),
        PathBuf::from("/tmp/cache/objects/item.json"),
        PathBuf::from("/tmp/cache2/objects/item.json"),
        PathBuf::from("/tmp/library/A/album.toml"),
    ];

    let kept = crate::watcher::paths_outside_cache_root(&paths, cache);

    assert_eq!(
        kept,
        vec![
            PathBuf::from("/tmp/cache2/objects/item.json"),
            PathBuf::from("/tmp/library/A/album.toml"),
        ]
    );
}

/// A directory that leaves the needed set is unwatched, and a directory that
/// needs both modes is registered recursively. This catches a watcher that
/// only ever adds watches and leaks one `inotify` watch per removed root.
#[test]
fn watch_plan_unwatches_removed_dirs_and_prefers_recursive() {
    let active = HashMap::from([
        (PathBuf::from("/config"), RecursiveMode::Recursive),
        (PathBuf::from("/library"), RecursiveMode::Recursive),
        (PathBuf::from("/external"), RecursiveMode::NonRecursive),
    ]);
    let needed = HashMap::from([
        (PathBuf::from("/config"), RecursiveMode::Recursive),
        (PathBuf::from("/external"), RecursiveMode::Recursive),
    ]);

    let plan = crate::watcher::plan_watches(&active, &needed);

    assert_eq!(plan.unregister, vec![PathBuf::from("/library")]);
    assert_eq!(
        plan.register,
        vec![(PathBuf::from("/external"), RecursiveMode::Recursive)]
    );
}

/// A sync that drops a directory really removes its `inotify` watch, not just
/// the bookkeeping entry. A second `unwatch` of that path then reports the
/// watch is already gone, which only holds when the first call removed it.
#[test]
fn watch_sync_unwatches_a_removed_directory() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let mut watcher = notify::recommended_watcher(|_event| {}).expect("watcher");
    let mut watched_dirs = crate::watcher::WatchedDirs::new();

    let needed = HashMap::from([(dir.path().to_path_buf(), RecursiveMode::Recursive)]);
    crate::watcher::apply_watch_set(&mut watcher, &mut watched_dirs, &needed);
    assert!(watched_dirs.contains_key(dir.path()));

    let nothing = HashMap::new();
    crate::watcher::apply_watch_set(&mut watcher, &mut watched_dirs, &nothing);
    assert!(watched_dirs.is_empty());

    let already_gone = watcher.unwatch(dir.path());
    assert!(
        matches!(
            already_gone,
            Err(notify::Error {
                kind: notify::ErrorKind::WatchNotFound,
                ..
            })
        ),
        "{already_gone:?}"
    );
}

/// A directory that drops from recursive to non-recursive loses the watches it
/// made for its subdirectories. notify replaces the watch it holds, so this
/// catches a reload that leaks one watch per subdirectory of every demoted
/// root.
#[test]
fn watch_sync_drops_child_watches_when_a_dir_becomes_non_recursive() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let child = dir.path().join("child");
    std::fs::create_dir(&child).expect("child dir");
    let mut watcher = notify::recommended_watcher(|_event| {}).expect("watcher");
    let mut watched_dirs = crate::watcher::WatchedDirs::new();

    let recursive = HashMap::from([(dir.path().to_path_buf(), RecursiveMode::Recursive)]);
    crate::watcher::apply_watch_set(&mut watcher, &mut watched_dirs, &recursive);

    let non_recursive =
        HashMap::from([(dir.path().to_path_buf(), RecursiveMode::NonRecursive)]);
    crate::watcher::apply_watch_set(&mut watcher, &mut watched_dirs, &non_recursive);

    assert_eq!(
        watched_dirs.get(dir.path()),
        Some(&RecursiveMode::NonRecursive)
    );
    assert!(
        matches!(
            watcher.unwatch(&child),
            Err(notify::Error {
                kind: notify::ErrorKind::WatchNotFound,
                ..
            })
        ),
        "the child watch must go when the parent becomes non-recursive"
    );
    assert!(
        watcher.unwatch(dir.path()).is_ok(),
        "the parent itself stays watched"
    );
}

/// A watch set that already matches needs no `inotify` call, so an idle sync
/// costs nothing.
#[test]
fn watch_plan_is_empty_when_nothing_changed() {
    let active = HashMap::from([(PathBuf::from("/config"), RecursiveMode::Recursive)]);
    let plan = crate::watcher::plan_watches(&active, &active);

    assert_eq!(
        plan.register,
        Vec::<(PathBuf, RecursiveMode)>::new(),
        "a matching set must not register anything"
    );
    assert_eq!(
        plan.unregister,
        Vec::<PathBuf>::new(),
        "a matching set must not unwatch anything"
    );
}

fn view_target(media: &str, id: &str) -> ViewTarget {
    ViewTarget {
        media: media.to_string(),
        id: id.to_string(),
    }
}

fn view_trees(entries: &[(&str, Value)]) -> ViewTrees {
    let mut media = BTreeMap::new();
    for (id, tree) in entries {
        media.insert((*id).to_string(), tree.clone());
    }
    BTreeMap::from([("album".to_string(), media)])
}

fn view_bucket(value: &str, targets: Vec<ViewTarget>) -> ViewBucket {
    ViewBucket {
        facet: "genre".to_string(),
        value: value.to_string(),
        targets,
        buckets: None,
    }
}

fn parse_frame(frame: &str) -> Value {
    serde_json::from_str(frame).expect("frame json")
}

/// A delta replaces the ordered target list and removes the tree of every
/// target that left it.
/// This catches a delta that leaves stale trees or omits the new order.
#[test]
fn delta_replaces_targets_and_removes_dropped_trees() {
    let tree = json!({ "tags": { "album": "A" } });
    let old = ViewResponse {
        targets: vec![view_target(ALBUM, "A"), view_target(ALBUM, "B")],
        trees: Some(view_trees(&[("A", tree.clone()), ("B", tree.clone())])),
        buckets: None,
    };
    let new = ViewResponse {
        targets: vec![view_target(ALBUM, "A")],
        trees: Some(view_trees(&[("A", tree)])),
        buckets: None,
    };

    let frame =
        crate::api::websocket::change_frame("grid", &old, &new).expect("changed view");
    let value = parse_frame(&frame);
    assert_eq!(value["type"], json!("VIEW_DELTA"));
    assert_eq!(value["view"], json!("grid"));
    assert_eq!(value["targets"], json!([view_target(ALBUM, "A")]));
    let trees = value["trees"][ALBUM].as_object().expect("album trees");
    assert_eq!(trees.get("B"), Some(&Value::Null));
    assert!(trees.get("A").is_none());
    assert!(value.get("buckets").is_none());
}

/// A tree delta carries only the changed target entry, not the unchanged
/// sibling trees.
/// This catches a delta that resends every tree on one change.
#[test]
fn delta_replaces_only_the_changed_tree_entry() {
    let same = json!({ "tags": { "album": "B" } });
    let old_a = json!({ "tags": { "album": "A", "note": "old" } });
    let new_a = json!({ "tags": { "album": "A", "note": "new" } });
    let old = ViewResponse {
        targets: vec![view_target(ALBUM, "A"), view_target(ALBUM, "B")],
        trees: Some(view_trees(&[("A", old_a), ("B", same.clone())])),
        buckets: None,
    };
    let new = ViewResponse {
        targets: vec![view_target(ALBUM, "A"), view_target(ALBUM, "B")],
        trees: Some(view_trees(&[("A", new_a), ("B", same)])),
        buckets: None,
    };

    let frame =
        crate::api::websocket::change_frame("grid", &old, &new).expect("changed tree");
    let value = parse_frame(&frame);
    assert!(value.get("targets").is_none());
    assert!(value.get("buckets").is_none());
    let trees = value["trees"][ALBUM].as_object().expect("album trees");
    assert_eq!(trees.len(), 1);
    assert_eq!(trees["A"]["tags"]["note"], json!("new"));
    assert!(trees.get("B").is_none());
}

/// A buckets delta replaces the whole bucket section, and an empty array
/// clears it.
/// This catches a delta that leaves old buckets in place or omits the clear.
#[test]
fn delta_replaces_and_clears_buckets() {
    let target = view_target(ALBUM, "A");
    let old = ViewResponse {
        targets: vec![target.clone()],
        trees: None,
        buckets: Some(vec![view_bucket("Rock", vec![target.clone()])]),
    };
    let new = ViewResponse {
        targets: vec![target],
        trees: None,
        buckets: Some(Vec::new()),
    };

    let frame =
        crate::api::websocket::change_frame("split", &old, &new).expect("changed");
    let value = parse_frame(&frame);
    assert_eq!(value["buckets"], json!([]));
    assert!(value.get("targets").is_none());
}

/// An empty trees section clears every tree, so the client drops them all.
/// This catches an empty delta section that is read as unchanged.
#[test]
fn delta_clears_all_trees_with_an_empty_section() {
    let old = ViewResponse {
        targets: vec![view_target(ALBUM, "A")],
        trees: Some(view_trees(&[("A", json!({ "tags": { "album": "A" } }))])),
        buckets: None,
    };
    let new = ViewResponse {
        targets: vec![view_target(ALBUM, "A")],
        trees: Some(BTreeMap::new()),
        buckets: None,
    };

    let frame = crate::api::websocket::change_frame("grid", &old, &new).expect("changed");
    let value = parse_frame(&frame);
    assert_eq!(value["trees"], json!({}));
    assert!(value.get("targets").is_none());
}

/// When every section changed, the delta is no smaller than a full `VIEW`, so
/// the server sends the full document.
/// This catches a server that sends a larger delta instead of the full frame.
#[test]
fn full_view_wins_when_the_delta_is_not_smaller() {
    let target_a = view_target(ALBUM, "A");
    let target_b = view_target(ALBUM, "B");
    let old_tree = json!({ "tags": { "album": "Old" } });
    let new_tree = json!({ "tags": { "album": "New" } });
    let old = ViewResponse {
        targets: vec![target_a],
        trees: Some(view_trees(&[("A", old_tree)])),
        buckets: Some(vec![view_bucket("Rock", vec![view_target(ALBUM, "A")])]),
    };
    let new = ViewResponse {
        targets: vec![target_b.clone()],
        trees: Some(view_trees(&[("B", new_tree)])),
        buckets: Some(vec![view_bucket("Jazz", vec![target_b])]),
    };

    let frame =
        crate::api::websocket::change_frame("grid", &old, &new).expect("changed view");
    let value = parse_frame(&frame);
    assert_eq!(value["type"], json!("VIEW"));
    assert_eq!(value["targets"], json!([view_target(ALBUM, "B")]));
    assert_eq!(value["trees"][ALBUM]["B"]["tags"]["album"], json!("New"));
    assert_eq!(value["buckets"][0]["value"], json!("Jazz"));
}
