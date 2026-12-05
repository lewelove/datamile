//! In-crate unit tests: pieces that need no live server and no fixture.
//!
//! Everything that drives HTTP, actions, images or hot reload against a real
//! daemon lives in `core/datamile-tests/`.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use datamile_logic::{EntityRecord, LogicEngine, LogicManifest, PlayableLookupItem};
use datamile_media::{ActionEntry, ActionMap, ActionPresentation, MediaEngine};
use datamile_mpd::MpdEngine;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::state::{ImageClaim, ImageTaskRegistry, ServerConfig, ServerState};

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
        playable_uris: Vec::new(),
        image_namespaces: Vec::new(),
    }
}

fn playable(media_type: &str, media_id: &str, uri: &str) -> PlayableLookupItem {
    PlayableLookupItem {
        media_type: media_type.to_string(),
        media_id: media_id.to_string(),
        node_index: 0,
        node_path: vec![("track".to_string(), 0)],
        path: uri.to_string(),
        meta: json!({ "title": "Track" }),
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

fn album_eval() -> Value {
    json!({
        "libraries": { "all": true },
        "filters": { "owned": true },
        "shelves": { "recent": true },
        "groupers": { "genre": ["Rock"] },
        "orders": { "alpha": "a" },
        "shelf_sorts": { "recent": "a" }
    })
}

fn engine_with(entries: &[(&str, &str, Value)]) -> LogicEngine {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    for (media_type, id, eval) in entries {
        engine
            .upsert_entity(
                record(
                    media_type,
                    id,
                    &lock_json(media_type, id, &[("01.flac", json!({}))]),
                ),
                Vec::new(),
                Vec::new(),
                eval.clone(),
            )
            .expect("entity ingests");
    }
    engine.build_cache();
    engine
}

/// One generic action and one scoped to `album`.
fn action_map() -> ActionMap {
    let album = BTreeMap::from([(
        ALBUM.to_string(),
        ActionPresentation {
            label: "Open Album".to_string(),
            description: None,
        },
    )]);

    BTreeMap::from([
        (
            "open_folder".to_string(),
            ActionEntry {
                label: "Open folder".to_string(),
                description: None,
                media: None,
            },
        ),
        (
            "open_album".to_string(),
            ActionEntry {
                label: "Open album".to_string(),
                description: None,
                media: Some(album),
            },
        ),
    ])
}

fn test_config() -> ServerConfig {
    ServerConfig {
        watch_roots: Vec::new(),
        mpd: datamile_mpd::MpdConfig::default(),
        cache_root: PathBuf::from("/cache"),
        state_root: PathBuf::from("/state"),
        resolved_dependencies: Vec::new(),
        interfaces: HashMap::new(),
        actions: action_map(),
        media_types: vec![ALBUM.to_string(), BOOK.to_string()],
        config_dir: PathBuf::from("/config"),
        config_path: PathBuf::from("/config/init.lua"),
        compiler_jobs: None,
        host: "127.0.0.1".to_string(),
        allowed_origins: Vec::new(),
        port: crate::default_port(0),
    }
}

/// A `ServerState` with a dummy engine. These tests never call into the media
/// engine; they only read the logic index and the config.
fn test_state(logic: LogicEngine) -> Arc<ServerState> {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let (broadcast_tx, _) = tokio::sync::broadcast::channel(1);
    let config = test_config();
    let allow = std::sync::RwLock::new(crate::AllowList::from_config(
        &config.host,
        &config.allowed_origins,
    ));

    Arc::new(ServerState {
        logic: Arc::new(tokio::sync::RwLock::new(logic)),
        ui_state: tokio::sync::RwLock::new(json!({})),
        tx: broadcast_tx,
        config: tokio::sync::RwLock::new(config),
        allow,
        mpd_engine: MpdEngine::new(tx),
        image_tasks: Arc::new(ImageTaskRegistry::default()),
        now_playing: tokio::sync::RwLock::new("Artist/Album/01.flac".to_string()),
        reload_error: tokio::sync::RwLock::new(None),
        shutdown: crate::ShutdownSignal::default(),
        media: Arc::new(MediaEngine::new(PathBuf::from("/config/init.lua"))),
    })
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

/// One file playable under several media types reports the `album` owner to
/// MPD until `datamile-mpv` replaces the bridge.
#[test]
fn mpd_bridge_prefers_the_album_owner() {
    let mut engine = engine_with(&[]);
    engine
        .upsert_entity(
            record(
                ALBUM,
                "a",
                &lock_json(ALBUM, "a", &[("01.flac", json!({}))]),
            ),
            vec![playable(ALBUM, "a", "a/01.flac")],
            Vec::new(),
            album_eval(),
        )
        .expect("album ingests");
    engine
        .upsert_entity(
            record(
                "vinyl",
                "a",
                &lock_json("vinyl", "a", &[("01.flac", json!({}))]),
            ),
            vec![playable("vinyl", "a", "a/01.flac")],
            Vec::new(),
            json!({}),
        )
        .expect("vinyl ingests");

    let item = crate::mpd_bridge::track_meta(&engine, "/a/01.flac").expect("track");

    assert_eq!(item.media_type, ALBUM);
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
            crate::watcher::bind_change(old_host, old_port, new_host, new_port),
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
        let message = crate::watcher::bind_change(old_host, old_port, new_host, new_port)
            .unwrap_or_else(|| panic!("{old_host}:{old_port} -> {new_host}:{new_port}"));
        assert!(message.contains("stopping"), "message: {message}");
    }
}

/// INIT carries both media types, even when they share an id.
#[tokio::test]
async fn init_payload_groups_media_by_type() {
    let state = test_state(engine_with(&[
        (ALBUM, "Dune", album_eval()),
        (BOOK, "Dune", json!({ "libraries": { "books": true } })),
    ]));

    let payload: Value =
        serde_json::from_str(&crate::api::websocket::init_payload(&state).await)
            .expect("init payload");

    assert_eq!(payload["type"], json!("INIT"));
    assert_eq!(payload["media"][ALBUM]["Dune"]["id"], json!("Dune"));
    assert_eq!(payload["media"][BOOK]["Dune"]["id"], json!("Dune"));
    assert_eq!(payload["shelves"]["recent"], json!(["Dune"]));
    assert_eq!(
        payload["actions"]["open_album"]["media"][ALBUM]["label"],
        json!("Open Album")
    );
}

/// The whole-library snapshot sorts its keys, so the same state always
/// serializes to the same bytes instead of `HashMap` iteration order.
#[tokio::test]
async fn init_payload_sorts_media_keys() {
    let state = test_state(engine_with(&[
        (ALBUM, "b", album_eval()),
        (ALBUM, "a", album_eval()),
        (BOOK, "c", json!({ "libraries": { "books": true } })),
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

/// A request that names no media type resolves from a single-media library or
/// shelf, so the unambiguous case keeps working.
#[tokio::test]
async fn websocket_resolves_an_omitted_media_type_from_a_single_media_unit() {
    let state = test_state(engine_with(&[(ALBUM, "Dune", album_eval())]));

    let view = crate::api::websocket::view_response(
        &state,
        &json!({ "type": "VIEW_REQUEST", "library": "all" }),
    )
    .await;
    assert_eq!(view["media_type"], json!(ALBUM));
    assert_eq!(view["ids"], json!(["Dune"]));

    let shelf = crate::api::websocket::shelf_response(
        &state,
        &json!({ "type": "SHELF_REQUEST", "shelf": "recent" }),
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
        let view = crate::api::websocket::view_response(
            &state,
            &json!({ "type": "VIEW_REQUEST", "library": library }),
        )
        .await;
        assert_eq!(view["media_type"], Value::Null, "library {library}");
        assert_eq!(view["ids"], json!([]), "library {library}");

        let group = crate::api::websocket::group_response(
            &state,
            &json!({ "type": "GROUP_REQUEST", "library": library, "key": "genre" }),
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
        let response = crate::api::websocket::shelf_response(
            &state,
            &json!({ "type": "SHELF_REQUEST", "shelf": shelf }),
        )
        .await;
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
        (BOOK, "Dune", json!({ "libraries": { "books": true } })),
    ]));

    let album_view = crate::api::websocket::view_response(
        &state,
        &json!({ "type": "VIEW_REQUEST", "media_type": "album", "library": "all" }),
    )
    .await;
    assert_eq!(album_view["media_type"], json!(ALBUM));
    assert_eq!(album_view["ids"], json!(["Dune"]));

    let book_view = crate::api::websocket::view_response(
        &state,
        &json!({ "type": "VIEW_REQUEST", "media_type": "book", "library": "books" }),
    )
    .await;
    assert_eq!(book_view["media_type"], json!(BOOK));
    assert_eq!(book_view["ids"], json!(["Dune"]));

    let group = crate::api::websocket::group_response(
        &state,
        &json!({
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

    let shelf = crate::api::websocket::shelf_response(
        &state,
        &json!({ "type": "SHELF_REQUEST", "media_type": "album", "shelf": "recent" }),
    )
    .await;
    assert_eq!(shelf["media_type"], json!(ALBUM));
    assert_eq!(shelf["ids"], json!(["Dune"]));
}
