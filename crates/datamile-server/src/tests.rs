//! In-crate unit tests: pieces that need no live server and no fixture.
//!
//! Everything that drives HTTP, actions, images or hot reload against a real
//! daemon lives in `crates/datamile-tests/`.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use datamile_domain::worker_pool::PoolCost;
use datamile_domain::{ConfigSnapshot, EvaluationRequest, MediaEngine};
use datamile_lock::{Step, TargetKey};
use datamile_logic::{
    EntityRecord, EvaluatedEntity, LocationOwner, LogicEngine, LogicManifest,
    OwnerTarget, SortKey, SortOrder,
};
use datamile_mpd::{MpdCommand, MpdEngine, RawQueueSong};
use notify::{RecursiveMode, Watcher};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::api::websocket::{WsRequest, request_response};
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

fn record(media_type: &str, id: &str, lock: &Value) -> EntityRecord {
    EntityRecord {
        media_type: media_type.to_string(),
        id: id.to_string(),
        path: PathBuf::from("/library").join(media_type).join(id),
        raw_json: Arc::from(lock.to_string()),
        dict_raw: RawValue::from_string(
            json!({ "id": id, "tags": {}, "objects": {}, "images": {} }).to_string(),
        )
        .expect("raw dict"),
        search_texts: vec![id.to_lowercase()],
        locations: vec![LocationOwner {
            path: PathBuf::from("/library").join(media_type).join(id),
            steps: Vec::new(),
            is_file: false,
        }],
        image_namespaces: Vec::new(),
    }
}

fn manifest() -> LogicManifest {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": "album", "label": "Owned" } },
        "groupers": { "genre": { "media": "album", "label": "Genre" } },
        "orders": { "alpha": { "media": "album", "label": "A-Z" } },
        "libraries": {
            "all": { "media": "album", "label": "All" },
            "books": { "media": "book", "label": "Books" },
            "shared": { "media": ["album", "book"], "label": "Shared" }
        },
        "shelves": {
            "recent": { "media": "album", "label": "Recent" },
            "both": { "media": ["album", "book"], "label": "Both" }
        },
        "cabinets": {}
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
        libraries: BTreeSet::from(["all".to_string()]),
        filters: BTreeSet::from(["owned".to_string()]),
        shelves: BTreeSet::from(["recent".to_string()]),
        groupers: HashMap::from([("genre".to_string(), vec!["Rock".to_string()])]),
        orders: HashMap::from([("alpha".to_string(), SortKey::String("a".to_string()))]),
        shelf_sorts: HashMap::from([(
            "recent".to_string(),
            SortKey::String("a".to_string()),
        )]),
    }
}

/// The one-media book result the fixtures use.
fn books_eval() -> EvaluatedEntity {
    EvaluatedEntity {
        libraries: BTreeSet::from(["books".to_string()]),
        ..EvaluatedEntity::default()
    }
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
     storage = { cache = \"../cache\", state = \"../state\" },
     server = { host = \"127.0.0.1\", port = 0 },
     mpd = { enabled = false },
 })
 d.media(\"album\", {
     init = \"../library\",
     select = function() return {} end,
     id = function() return \"x\" end,
 })
 d.action(\"open_folder\", {
     label = \"Open folder\",
     run = function(_ctx) end,
 })
";

/// A real config snapshot and the temp dir its paths point into.
///
/// `ConfigSnapshot` is built only by the media engine, so the tests load a
/// small `init.lua` instead of hand-building the type.
fn test_snapshot() -> (tempfile::TempDir, ConfigSnapshot) {
    let root = tempfile::TempDir::new().expect("temp dir");
    let config_dir = root.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::create_dir_all(root.path().join("cache")).expect("cache dir");
    std::fs::create_dir_all(root.path().join("state")).expect("state dir");
    std::fs::create_dir_all(root.path().join("library")).expect("library dir");

    let config_path = config_dir.join("init.lua");
    std::fs::write(&config_path, TEST_CONFIG).expect("write test config");

    let (snapshot, _vm) = MediaEngine::new(config_path)
        .load()
        .expect("the test config loads");

    (root, snapshot)
}

/// A test `ServerState` plus the temp dir its config paths point into.
///
/// `Deref` lets the tests pass it where a `&ServerState` is expected. The media
/// engine is a dummy: these tests only read the logic index and the config.
struct TestState {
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

fn test_state(logic: LogicEngine) -> TestState {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    test_state_with_mpd(logic, tx)
}

fn test_state_with_mpd(
    logic: LogicEngine,
    tx: tokio::sync::mpsc::Sender<MpdCommand>,
) -> TestState {
    let media = Arc::new(MediaEngine::new(PathBuf::from("/config/init.lua")));
    let actor = crate::lua_actor::LuaActor::start(Arc::clone(&media)).expect("actor");
    let (root, snapshot) = test_snapshot();
    let startup = crate::Startup {
        logic,
        snapshot,
        ui_state: json!({}),
    };

    let state = Arc::new(ServerState::new(
        startup,
        actor,
        media,
        MpdEngine::new(tx),
        crate::ShutdownSignal::default(),
        Arc::new(PoolCost::new()),
    ));

    TestState { state, root }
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

    let request = |index: usize| EvaluationRequest {
        media_type: Arc::from("album"),
        raw_json: Arc::from(format!(r#"{{"album": {{"id": "{index}"}}}}"#)),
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
    let target =
        TargetKey::try_from(("A".to_string(), vec![Step::Key(ALBUM.to_string())]))
            .expect("target key");

    let resolved = state
        .resolve_action_targets(&[target])
        .expect("resolve from the index");

    assert_eq!(resolved.locks.len(), 1);
    assert_eq!(resolved.locks[0].entity.id, "A");
    assert_eq!(resolved.targets[0].lock_index, 1);
}

/// A stop report must not erase the file MPD played last.
///
/// `/api/playback/current` and the `playing` action target read this value. An
/// empty status file means "stopped", not "forget the track".
#[tokio::test]
async fn an_empty_status_file_keeps_the_last_played_file() {
    let state = test_state(engine_with(&[]));
    state
        .set_playing_file("Artist/Album/01.flac".to_string())
        .await;
    state.set_playing_file(String::new()).await;

    assert_eq!(state.playing_file().await, "Artist/Album/01.flac");
}

/// A new socket must subscribe before it asks MPD to refresh.
///
/// The refresh answer is the only status a fresh client gets. If the answer
/// arrives between the send and the subscribe, the client misses it and shows
/// an empty queue until the next MPD event.
#[tokio::test]
async fn a_new_socket_subscribes_before_it_refreshes_mpd() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    tx.send(MpdCommand::Refresh).await.unwrap();
    let state = test_state_with_mpd(engine_with(&[]), tx);
    let status = json!({"type": "MPD_STATUS", "state": "stop"});

    let broadcasting = {
        let state = Arc::clone(&state.state);
        tokio::spawn(async move {
            // Send while the refresh still waits for buffer space, so the
            // order of the subscribe and the send decides the outcome.
            state.broadcast(&status);
            rx.recv().await;
        })
    };

    let mut events = crate::api::websocket::subscribe_and_refresh(&state).await;
    broadcasting.await.expect("broadcast task");

    assert!(
        events.try_recv().is_ok(),
        "the status sent during the refresh was missed"
    );
}

/// Parses one raw `/ws` frame exactly the way `handle_socket` does.
fn ws_request(message: Value) -> WsRequest {
    serde_json::from_value(message).expect("a valid ws request")
}

/// The response one parsed client message produces.
async fn request(state: &ServerState, message: Value) -> Value {
    request_response(state, ws_request(message)).await
}

/// One owner renders a path; the next waiter is told when the owner finishes.
#[test]
fn image_registry_singleflights_and_notifies() {
    let registry = Arc::new(ImageTaskRegistry::default());
    let path = PathBuf::from("/cache/master.qoi");

    let Some(ImageClaim::Claimed(guard)) = registry.claim(path.clone()) else {
        panic!("first claim must own the path");
    };

    let Some(ImageClaim::InFlight(mut rx)) = registry.claim(path.clone()) else {
        panic!("second claim must wait");
    };

    drop(guard);

    assert!(*rx.borrow_and_update());
    assert!(matches!(registry.claim(path), Some(ImageClaim::Claimed(_))));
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

/// A queue entry keeps the MPD tags and carries every owner Target inline, so
/// the client can pick its own media type without a server preference.
#[test]
fn mpd_queue_item_carries_the_owners() {
    let owners = vec![OwnerTarget {
        media: ALBUM.to_string(),
        id: "a".to_string(),
        steps: vec![
            Step::Key("nodes".to_string()),
            Step::Key("track".to_string()),
            Step::Index(3),
        ],
    }];
    let song = RawQueueSong {
        id: 7,
        file: "a/03.flac".to_string(),
        title: Some("Song".to_string()),
        artist: Some("Band".to_string()),
    };

    let value = crate::mpd_bridge::queue_item(&song, &owners);

    assert_eq!(value["title"], json!("Song"));
    assert_eq!(value["artist"], json!("Band"));
    assert_eq!(value["owners"][0]["media"], json!(ALBUM));
    assert_eq!(value["owners"][0]["id"], json!("a"));
    assert_eq!(value["owners"][0]["steps"], json!(["nodes", "track", 3]));

    let unknown = crate::mpd_bridge::queue_item(&song, &[]);
    assert_eq!(unknown["owners"], json!([]));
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
        is_file: true,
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
        is_file: true,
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

/// INIT carries both media types, even when they share an id.
#[tokio::test]
async fn init_payload_groups_media_by_type() {
    let state = test_state(engine_with(&[
        (ALBUM, "Dune", album_eval()),
        (BOOK, "Dune", books_eval()),
    ]));

    let payload: Value =
        serde_json::from_str(&crate::api::websocket::init_payload(&state).await)
            .expect("init payload");

    assert_eq!(payload["type"], json!("INIT"));
    assert_eq!(payload["media"][ALBUM]["Dune"]["id"], json!("Dune"));
    assert_eq!(payload["media"][BOOK]["Dune"]["id"], json!("Dune"));
    assert_eq!(payload["shelves"]["recent"], json!(["Dune"]));
    assert_eq!(
        payload["actions"]["open_folder"]["label"],
        json!("Open folder")
    );
}

/// The whole-library snapshot sorts its keys, so the same state always
/// serializes to the same bytes instead of `HashMap` iteration order.
#[tokio::test]
async fn init_payload_sorts_media_keys() {
    let state = test_state(engine_with(&[
        (ALBUM, "b", album_eval()),
        (ALBUM, "a", album_eval()),
        (BOOK, "c", books_eval()),
    ]));

    let init: Value =
        serde_json::from_str(&crate::api::websocket::init_payload(&state).await)
            .expect("init json");

    let keys = |value: &Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };
    assert_eq!(keys(&init["media"]), [ALBUM, BOOK]);
    assert_eq!(keys(&init["media"][ALBUM]), ["a", "b"]);
}

/// An empty config still produces the INIT skeleton: empty media and shelf
/// maps, not a missing or invented one.
#[tokio::test]
async fn init_payload_on_an_empty_config_is_an_empty_skeleton() {
    let state = test_state(empty_engine());

    let payload: Value =
        serde_json::from_str(&crate::api::websocket::init_payload(&state).await)
            .expect("init payload");

    assert_eq!(payload["type"], json!("INIT"));
    assert_eq!(payload["media"], json!({}));
    assert_eq!(payload["shelves"], json!({}));
    assert_eq!(payload["manifest"]["libraries"], json!({}));
}

/// INIT carries the `logic` object beside the legacy manifest.
/// This catches maps that leak declaration arrays or non-logic units, or
/// labels and group order that do not match the configuration.
#[tokio::test]
async fn init_payload_carries_the_logic_wire_shape() {
    let mut custom: LogicManifest = serde_json::from_value(json!({
        "filters": {
            "filter10": { "media": "album", "label": "Ten" },
            "filter2": { "media": "album" }
        },
        "groupers": {
            "g10": { "media": "album", "groups": ["Rock", "Jazz"] },
            "g2": { "media": "album", "label": "Two" }
        },
        "orders": {
            "order10": { "media": "album" },
            "order2": { "media": "album", "label": "Two" }
        },
        "libraries": { "all": { "media": "album", "label": "All" } },
        "shelves": { "recent": { "media": "album", "label": "Recent" } },
        "cabinets": { "default": { "media": "album", "label": "Music" } }
    }))
    .expect("manifest fixture");
    custom.normalize();
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), custom);
    engine.build_cache();
    let state = test_state(engine);

    let payload: Value =
        serde_json::from_str(&crate::api::websocket::init_payload(&state).await)
            .expect("init payload");
    let logic = &payload["logic"];
    let keys = |value: &Value| -> Vec<String> {
        value.as_object().expect("object").keys().cloned().collect()
    };

    assert_eq!(keys(logic), ["filters", "groupers", "orders"]);
    assert_eq!(keys(&logic["filters"]), ["filter2", "filter10"]);
    assert!(logic["filters"]["filter2"].get("label").is_none());
    assert_eq!(logic["filters"]["filter10"]["label"], json!("Ten"));
    assert_eq!(keys(&logic["groupers"]), ["g2", "g10"]);
    assert!(logic["groupers"]["g10"].get("label").is_none());
    assert_eq!(logic["groupers"]["g10"]["groups"], json!(["Rock", "Jazz"]));
    assert_eq!(logic["groupers"]["g2"]["label"], json!("Two"));
    assert_eq!(keys(&logic["orders"]), ["order2", "order10"]);
    assert!(logic["orders"]["order10"].get("label").is_none());
    assert!(logic.get("filters_order").is_none());
    assert!(logic.get("groupers_order").is_none());
    assert!(logic.get("orders_order").is_none());
    assert!(logic.get("libraries").is_none());
    assert!(logic.get("shelves").is_none());
    assert!(logic.get("cabinets").is_none());
    assert_eq!(
        payload["manifest"]["filters"]["filter2"]["label"],
        json!("filter2")
    );
    assert!(payload["manifest"]["libraries"].is_object());
}

/// `LOGIC_UPDATE` replaces the `logic` maps with the new manifest.
/// This catches a payload that keeps old entries or drops the `logic` key.
#[test]
fn logic_update_payload_replaces_the_logic_maps() {
    let mut first: LogicManifest = serde_json::from_value(json!({
        "filters": { "old": { "media": "album" } }
    }))
    .expect("first manifest");
    first.normalize();
    let mut second: LogicManifest = serde_json::from_value(json!({
        "filters": { "new": { "media": "album", "label": "New" } }
    }))
    .expect("second manifest");
    second.normalize();
    let actions = datamile_domain::ActionMap::new();

    let first_payload = crate::state::logic_update_payload(&first, &actions);
    assert!(first_payload["logic"]["filters"].get("old").is_some());
    assert!(first_payload["logic"]["filters"].get("new").is_none());

    let second_payload = crate::state::logic_update_payload(&second, &actions);
    assert!(second_payload["logic"]["filters"].get("new").is_some());
    assert!(second_payload["logic"]["filters"].get("old").is_none());
}

/// A request that names no media type resolves from a single-media library or
/// shelf, so the unambiguous case keeps working.
#[tokio::test]
async fn websocket_resolves_an_omitted_media_type_from_a_single_media_unit() {
    let state = test_state(engine_with(&[(ALBUM, "Dune", album_eval())]));

    let view = request(&state, json!({ "type": "VIEW_REQUEST", "library": "all" })).await;
    assert_eq!(view["media_type"], json!(ALBUM));
    assert_eq!(view["ids"], json!(["Dune"]));

    let shelf = request(
        &state,
        json!({ "type": "SHELF_REQUEST", "shelf": "recent" }),
    )
    .await;
    assert_eq!(shelf["media_type"], json!(ALBUM));
    assert_eq!(shelf["ids"], json!(["Dune"]));
}

/// An omitted media type on an unknown or multi-media library is not a guess:
/// the response is empty and names no media type.
#[tokio::test]
async fn websocket_omitted_media_type_on_an_ambiguous_library_is_empty() {
    let state = test_state(engine_with(&[(ALBUM, "Dune", album_eval())]));

    for library in ["shared", "missing"] {
        let view = request(
            &state,
            json!({ "type": "VIEW_REQUEST", "library": library }),
        )
        .await;
        assert_eq!(view["media_type"], Value::Null, "library {library}");
        assert_eq!(view["ids"], json!([]), "library {library}");

        let group = request(
            &state,
            json!({ "type": "GROUP_REQUEST", "library": library, "key": "genre" }),
        )
        .await;
        assert_eq!(group["media_type"], Value::Null, "library {library}");
        assert_eq!(group["result"], json!([]), "library {library}");
    }
}

/// An omitted media type on an unknown or multi-media shelf is empty too.
#[tokio::test]
async fn websocket_omitted_media_type_on_an_ambiguous_shelf_is_empty() {
    let state = test_state(engine_with(&[(ALBUM, "Dune", album_eval())]));

    for shelf in ["both", "missing"] {
        let response =
            request(&state, json!({ "type": "SHELF_REQUEST", "shelf": shelf })).await;
        assert_eq!(response["media_type"], Value::Null, "shelf {shelf}");
        assert_eq!(response["ids"], json!([]), "shelf {shelf}");
    }
}

/// View, group and shelf responses are scoped by `media_type` and omit
/// `sublabel`.
#[tokio::test]
async fn websocket_requests_are_scoped_by_media_type() {
    let state = test_state(engine_with(&[
        (ALBUM, "Dune", album_eval()),
        (BOOK, "Dune", books_eval()),
    ]));

    let album_view = request(
        &state,
        json!({ "type": "VIEW_REQUEST", "media_type": "album", "library": "all" }),
    )
    .await;
    assert_eq!(album_view["media_type"], json!(ALBUM));
    assert_eq!(album_view["ids"], json!(["Dune"]));

    let book_view = request(
        &state,
        json!({ "type": "VIEW_REQUEST", "media_type": "book", "library": "books" }),
    )
    .await;
    assert_eq!(book_view["media_type"], json!(BOOK));
    assert_eq!(book_view["ids"], json!(["Dune"]));

    let group = request(
        &state,
        json!({
            "type": "GROUP_REQUEST",
            "media_type": "album",
            "library": "all",
            "key": "genre"
        }),
    )
    .await;
    assert_eq!(group["media_type"], json!(ALBUM));
    assert_eq!(group["result"][0]["value"], json!("Rock"));
    assert_eq!(group["result"][0]["children"], json!([]));
    assert!(group["result"][0].get("sublabel").is_none());

    let shelf = request(
        &state,
        json!({ "type": "SHELF_REQUEST", "media_type": "album", "shelf": "recent" }),
    )
    .await;
    assert_eq!(shelf["media_type"], json!(ALBUM));
    assert_eq!(shelf["ids"], json!(["Dune"]));
}

/// A view filter and the reverse flag reach the query, so the sidebar narrows
/// and flips order through the same frame.
///
/// This catches a handler that drops the filter or the direction on its way to
/// the engine.
#[tokio::test]
async fn websocket_view_applies_the_filter_and_reverse_flag() {
    let state = test_state(engine_with(&[
        (ALBUM, "A", album_eval()),
        (
            ALBUM,
            "B",
            EvaluatedEntity {
                libraries: BTreeSet::from(["all".to_string()]),
                groupers: HashMap::from([(
                    "genre".to_string(),
                    vec!["Jazz".to_string()],
                )]),
                orders: HashMap::from([(
                    "alpha".to_string(),
                    SortKey::String("z".to_string()),
                )]),
                ..EvaluatedEntity::default()
            },
        ),
    ]));

    let view = request(
        &state,
        json!({
            "type": "VIEW_REQUEST",
            "media_type": "album",
            "library": "all",
            "sort": "alpha",
            "filter": { "key": "genre", "val": "Jazz" }
        }),
    )
    .await;
    assert_eq!(view["ids"], json!(["B"]));

    let reversed = request(
        &state,
        json!({
            "type": "VIEW_REQUEST",
            "media_type": "album",
            "library": "all",
            "sort": "alpha",
            "reverse": true
        }),
    )
    .await;
    assert_eq!(reversed["ids"], json!(["B", "A"]));
}

/// A view frame parses into its own payload, including the filter pair. This
/// catches a `type` tag mapped to the wrong payload, or a field that silently
/// stays `None` because its wire name drifted.
#[test]
fn a_view_request_parses_into_a_typed_payload() {
    let WsRequest::View(view) = ws_request(json!({
        "type": "VIEW_REQUEST",
        "media_type": "album",
        "library": "all",
        "library_filter": "owned",
        "sort": "alpha",
        "reverse": true,
        "filter": { "key": "genre", "val": "Rock" }
    })) else {
        panic!("a VIEW_REQUEST must parse into a view request");
    };
    assert_eq!(view.media_type.as_deref(), Some(ALBUM));
    assert_eq!(view.library.as_deref(), Some("all"));
    assert_eq!(view.library_filter.as_deref(), Some("owned"));
    assert_eq!(view.sort.as_deref(), Some("alpha"));
    assert_eq!(view.reverse.order(), SortOrder::Reverse);
    assert_eq!(view.grouper_filter(), Some(("genre", "Rock")));
}

/// A shelf frame keeps `order: null` as no order, so the shelf's own order
/// applies. This catches a missing order read as the empty string.
#[test]
fn a_shelf_request_parses_into_a_typed_payload() {
    let WsRequest::Shelf(shelf) = ws_request(json!({
        "type": "SHELF_REQUEST",
        "media_type": "album",
        "shelf": "recent",
        "order": null,
        "reverse": false
    })) else {
        panic!("a SHELF_REQUEST must parse into a shelf request");
    };
    assert_eq!(shelf.media_type.as_deref(), Some(ALBUM));
    assert_eq!(shelf.shelf.as_deref(), Some("recent"));
    assert!(shelf.order.is_none());
    assert_eq!(shelf.reverse.order(), SortOrder::Forward);
}

/// A group frame parses into its own payload, with a null library filter. This
/// catches a null filter read as a filter on the string "null".
#[test]
fn a_group_request_parses_into_a_typed_payload() {
    let WsRequest::Group(group) = ws_request(json!({
        "type": "GROUP_REQUEST",
        "media_type": "album",
        "library": "all",
        "library_filter": null,
        "key": "genre"
    })) else {
        panic!("a GROUP_REQUEST must parse into a group request");
    };
    assert_eq!(group.media_type.as_deref(), Some(ALBUM));
    assert_eq!(group.library.as_deref(), Some("all"));
    assert!(group.library_filter.is_none());
    assert_eq!(group.key.as_deref(), Some("genre"));
}

/// A frame this server does not serve is dropped, not answered: an unknown
/// `type`, a missing `type`, and a payload field of the wrong type all fail to
/// parse. This catches a parser that falls back to a guess.
#[test]
fn ws_requests_reject_unknown_or_malformed_frames() {
    for message in [
        json!({ "type": "UNKNOWN_REQUEST" }),
        json!({ "library": "all" }),
        json!({ "type": "VIEW_REQUEST", "reverse": "yes" }),
        json!({ "type": "SHELF_REQUEST", "shelf": 7 }),
    ] {
        assert!(
            serde_json::from_value::<WsRequest>(message.clone()).is_err(),
            "{message} must not parse"
        );
    }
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
