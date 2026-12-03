use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use datamile_lock::lock_path;
use datamile_logic::{
    EntityRecord, ImageEditMeta, ImageSpecMeta, LogicEngine, PlayableLookupItem,
};
use datamile_lua_domain::{
    ActionCtx, ActionEntry, ActionMap, ActionPresentation, LogicManifest,
};
use datamile_mpd::MpdEngine;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::backend::{MediaBackend, PlaybackSlice, UpdateRequest};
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

fn image_spec() -> ImageSpecMeta {
    ImageSpecMeta {
        edit: Some(ImageEditMeta {
            fit: "inside".to_string(),
            filter: "catmullrom".to_string(),
            width: 16,
            height: 16,
        }),
    }
}

/// `ImageSpecMeta` with no edit, for an identity master.
fn identity_spec() -> ImageSpecMeta {
    ImageSpecMeta { edit: None }
}

/// A tiny PNG so the cold-cache image path has a real source to render.
fn write_png(path: &std::path::Path) {
    let img = image::RgbImage::from_fn(8, 8, |x, y| {
        image::Rgb([
            u8::try_from(x).unwrap_or(0),
            u8::try_from(y).unwrap_or(0),
            0x40,
        ])
    });
    img.save_with_format(path, image::ImageFormat::Png)
        .expect("png fixture");
}

/// A tiny PNG with an alpha channel, so an identity master must keep 4 QOI
/// channels.
fn write_rgba_png(path: &std::path::Path) {
    let img = image::RgbaImage::from_fn(8, 8, |x, y| {
        image::Rgba([
            u8::try_from(x).unwrap_or(0),
            u8::try_from(y).unwrap_or(0),
            0x40,
            0x80,
        ])
    });
    img.save_with_format(path, image::ImageFormat::Png)
        .expect("rgba png fixture");
}

/// QOI header fields: width, height, channel count.
fn qoi_header(path: &std::path::Path) -> (u32, u32, u8) {
    let bytes = std::fs::read(path).expect("master bytes");
    assert_eq!(&bytes[..4], b"qoif", "not a QOI file");
    let width = u32::from_be_bytes(bytes[4..8].try_into().expect("width"));
    let height = u32::from_be_bytes(bytes[8..12].try_into().expect("height"));
    (width, height, bytes[12])
}

fn manifest() -> LogicManifest {
    let mut manifest: LogicManifest = serde_json::from_value(json!({
        "filters": { "owned": { "media": "album", "label": "Owned" } },
        "groupers": { "genre": { "media": "album", "label": "Genre" } },
        "orders": { "alpha": { "media": "album", "label": "A-Z" } },
        "libraries": {
            "all": { "media": "album", "label": "All" },
            "books": { "media": "book", "label": "Books" }
        },
        "shelves": { "recent": { "media": "album", "label": "Recent" } },
        "cabinets": {}
    }))
    .expect("manifest fixture");
    manifest.normalize();
    manifest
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

struct MockBackend {
    payloads: Arc<Mutex<Vec<ActionCtx>>>,
    /// Makes `trigger_update` fail, as a pass that cannot start does.
    update_fails: bool,
}

/// One generic action, one scoped to `album`, and one that always raises.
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
        (
            "fail".to_string(),
            ActionEntry {
                label: "Fail".to_string(),
                description: None,
                media: None,
            },
        ),
    ])
}

impl MockBackend {
    fn new() -> Self {
        Self {
            payloads: Arc::new(Mutex::new(Vec::new())),
            update_fails: false,
        }
    }

    fn failing() -> Self {
        Self {
            update_fails: true,
            ..Self::new()
        }
    }
}

impl MediaBackend for MockBackend {
    fn scan_library(&self, _logic: &mut LogicEngine) {}

    fn reload_config_and_logic(
        &self,
        _logic: &mut LogicEngine,
    ) -> anyhow::Result<ServerConfig> {
        Ok(ServerConfig {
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
            port: crate::DEFAULT_PORT,
        })
    }

    fn resolve_playback_uris(
        &self,
        _media_type: &str,
        _id: &str,
        _slice: PlaybackSlice,
        _logic: &LogicEngine,
    ) -> Vec<String> {
        Vec::new()
    }

    fn execute_action(&self, name: &str, ctx: &ActionCtx) -> anyhow::Result<()> {
        if name == "fail" {
            anyhow::bail!("the action raised");
        }

        self.payloads.lock().expect("payloads").push(ctx.clone());
        Ok(())
    }

    fn handle_fs_events<'a>(
        &'a self,
        _paths: &'a [PathBuf],
        _state: &'a Arc<ServerState>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    fn extra_watch_dirs(&self, _state: &ServerState) -> (Vec<PathBuf>, Vec<PathBuf>) {
        (Vec::new(), Vec::new())
    }

    fn trigger_update(
        &self,
        _state: Arc<ServerState>,
        _request: UpdateRequest,
        _event_txs: Vec<tokio::sync::mpsc::Sender<String>>,
    ) -> anyhow::Result<()> {
        if self.update_fails {
            anyhow::bail!("the compile pool could not start");
        }

        Ok(())
    }

    fn force_update_entity(
        &self,
        _state: Arc<ServerState>,
        _media_type: &str,
        _id: &str,
    ) -> anyhow::Result<bool> {
        Ok(false)
    }
}

async fn test_state(logic: LogicEngine) -> Arc<ServerState> {
    test_state_with_backend(logic, Arc::new(MockBackend::new())).await
}

#[allow(
    clippy::unused_async,
    reason = "async keeps every test-state helper callable with `.await`, like its callers"
)]
async fn test_state_with_backend(
    logic: LogicEngine,
    backend: Arc<MockBackend>,
) -> Arc<ServerState> {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let (broadcast_tx, _) = tokio::sync::broadcast::channel(1);
    let config = MockBackend::new()
        .reload_config_and_logic(&mut LogicEngine::new(
            PathBuf::new(),
            LogicManifest::default(),
        ))
        .expect("config");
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
        backend,
    })
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    serde_json::from_slice(&bytes).expect("json body")
}

/// One entity per `(media type, id, entity dir)` tuple, at that exact dir.
fn engine_at(entries: &[(&str, &str, &Path)]) -> LogicEngine {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    for (media_type, id, dir) in entries {
        let lock = lock_json(media_type, id, &[("01.flac", json!({}))]);
        let mut record = record(media_type, id, &lock);
        record.path = dir.to_path_buf();
        engine
            .upsert_entity(record, Vec::new(), Vec::new(), album_eval())
            .expect("entity ingests");
    }
    engine.build_cache();
    engine
}

/// Writes the lock the resolver reads next to the entity.
fn write_lock(dir: &Path, media_type: &str, id: &str) {
    let lock = lock_json(media_type, id, &[("01.flac", json!({}))]);
    std::fs::write(lock_path(dir, media_type), lock.to_string()).expect("lock file");
}

fn json_request(path: &str, body: &Value) -> Request<Body> {
    Request::post(path)
        .header("host", "127.0.0.1:8000")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .expect("request")
}

fn empty_post(path: &str) -> Request<Body> {
    Request::post(path)
        .header("host", "127.0.0.1:8000")
        .body(Body::empty())
        .expect("request")
}

async fn x_status(app: &axum::Router, request: Request<Body>) -> StatusCode {
    app.clone()
        .oneshot(request)
        .await
        .expect("response")
        .status()
}

/// Object keys in the order the payload serialized them.
fn object_keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("object")
        .keys()
        .map(String::as_str)
        .collect()
}

/// A lock with one level of child nodes below each track.
fn nested_lock() -> Value {
    lock_json(
        ALBUM,
        "a",
        &[(
            "01.flac",
            json!({ "nodes": { "chapter": [{ "tags": { "title": "Ch" } }] } }),
        )],
    )
}

/// A router holding one entity with a two-level node tree.
async fn nested_router() -> axum::Router {
    let mut engine = LogicEngine::new(PathBuf::from("/config/init.lua"), manifest());
    engine
        .upsert_entity(
            record(ALBUM, "a", &nested_lock()),
            Vec::new(),
            Vec::new(),
            album_eval(),
        )
        .expect("entity ingests");
    engine.build_cache();

    crate::api::router(test_state(engine).await)
}

/// `depth=0` drops the root's nodes.
#[tokio::test]
async fn router_depth_zero_drops_root_nodes() {
    let response = nested_router()
        .await
        .oneshot(
            Request::get("/api/media/album/a?depth=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert!(body[ALBUM].get("nodes").is_none());
    assert_eq!(body[ALBUM]["location"]["kind"], json!("dir"));
}

/// `depth=1` keeps `nodes.track` and drops their children.
#[tokio::test]
async fn router_depth_one_keeps_track_nodes() {
    let response = nested_router()
        .await
        .oneshot(
            Request::get("/api/media/album/a?depth=1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(
        body[ALBUM]["nodes"]["track"][0]["location"]["path"],
        json!("01.flac")
    );
    assert!(body[ALBUM]["nodes"]["track"][0].get("nodes").is_none());
}

/// `depth=2` keeps one more level of children.
#[tokio::test]
async fn router_depth_two_keeps_grandchildren() {
    let response = nested_router()
        .await
        .oneshot(
            Request::get("/api/media/album/a?depth=2")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(
        body[ALBUM]["nodes"]["track"][0]["nodes"]["chapter"][0]["tags"]["title"],
        json!("Ch")
    );
    assert!(
        body[ALBUM]["nodes"]["track"][0]["nodes"]["chapter"][0]
            .get("nodes")
            .is_none()
    );
}

/// Without `depth` the response is the stored lock, parsed by nobody.
#[tokio::test]
async fn router_without_depth_returns_the_full_lock() {
    let response = nested_router()
        .await
        .oneshot(
            Request::get("/api/media/album/a")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await, nested_lock());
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

#[tokio::test]
async fn router_lists_media_types_and_items() {
    let state = test_state(engine_with(&[(ALBUM, "a", album_eval())])).await;
    let app = crate::api::router(state);

    let response = app
        .clone()
        .oneshot(Request::get("/api/media").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["types"]["album"], json!(1));

    let response = app
        .oneshot(
            Request::get("/api/media/album?q=a")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await[0]["id"], json!("a"));
}

/// The whole-library snapshot and the type listing sort their keys, so the same
/// state always serializes to the same bytes instead of `HashMap` iteration order.
#[tokio::test]
async fn init_payload_and_type_list_sort_keys() {
    let state = test_state(engine_with(&[
        (ALBUM, "b", album_eval()),
        (ALBUM, "a", album_eval()),
        (BOOK, "c", json!({ "libraries": { "books": true } })),
    ]))
    .await;

    let init = crate::api::websocket::init_payload(&state).await;
    let init: Value = serde_json::from_str(&init).expect("init json");
    assert_eq!(object_keys(&init["media"]), [ALBUM, BOOK]);
    assert_eq!(object_keys(&init["media"][ALBUM]), ["a", "b"]);

    let response = crate::api::media::list_types(axum::extract::State(state)).await;
    let body = body_json(response).await;
    assert_eq!(object_keys(&body["types"]), [ALBUM, BOOK]);
}

/// The same id under two media types resolves to each type's own lock.
#[tokio::test]
async fn router_scopes_media_by_type() {
    let state = test_state(engine_with(&[
        (ALBUM, "Dune", album_eval()),
        (BOOK, "Dune", json!({ "libraries": { "books": true } })),
    ]))
    .await;
    let app = crate::api::router(state);

    let album = app
        .clone()
        .oneshot(
            Request::get("/api/media/album/Dune")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(album.status(), StatusCode::OK);
    assert!(body_json(album).await.get(ALBUM).is_some());

    let book = app
        .oneshot(
            Request::get("/api/media/book/Dune")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(book.status(), StatusCode::OK);
    assert!(body_json(book).await.get(BOOK).is_some());
}

/// The current file is exposed so the CLI never needs an MPD client.
#[tokio::test]
async fn router_reports_current_playback() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::api::router(state);

    let response = app
        .oneshot(
            Request::get("/api/playback/current")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await["file"],
        json!("Artist/Album/01.flac")
    );
}

/// A generic action with no target runs once with no lock and no media, in both
/// the execute and the delegate mode.
#[tokio::test]
async fn x_runs_a_generic_action_targetless() {
    let backend = Arc::new(MockBackend::new());
    let payloads = Arc::clone(&backend.payloads);
    let state = test_state_with_backend(
        engine_with(&[(ALBUM, "a", album_eval())]),
        Arc::clone(&backend),
    )
    .await;
    let app = crate::secured_router(state);

    for execute in [true, false] {
        let response = app
            .clone()
            .oneshot(json_request(
                "/api/x",
                &json!({ "name": "open_folder", "execute": execute }),
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["runs"][0]["media"], json!(null));
        assert_eq!(body["runs"][0]["dir"], json!(null));
        assert!(body["runs"][0].get("lock").is_none());
    }

    let ctx = payloads
        .lock()
        .expect("payloads")
        .first()
        .expect("one executed run")
        .clone();
    assert_eq!(ctx.lock, None);
    assert_eq!(ctx.media, None);
    assert!(!ctx.isatty);
}

/// A generic action picks the media type the request names, out of the types
/// that share one dir, and the run carries that type's lock.
#[tokio::test]
async fn x_resolves_each_explicit_media_type_in_a_shared_dir() {
    let dir = tempfile::tempdir().expect("temp");
    write_lock(dir.path(), ALBUM, "a");
    write_lock(dir.path(), BOOK, "b");

    let state = test_state(engine_at(&[
        (ALBUM, "a", dir.path()),
        (BOOK, "b", dir.path()),
    ]))
    .await;
    let app = crate::secured_router(state);

    for (media, id) in [(ALBUM, "a"), (BOOK, "b")] {
        let response = app
            .clone()
            .oneshot(json_request(
                "/api/x",
                &json!({
                    "name": "open_folder",
                    "dirs": [dir.path().to_string_lossy()],
                    "media": media,
                    "execute": false
                }),
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = body_json(response).await;
        assert_eq!(body["runs"].as_array().expect("runs").len(), 1);
        assert_eq!(body["runs"][0]["media"], json!(media));
        assert_eq!(body["runs"][0]["lock"][media]["id"], json!(id));
    }
}

/// A generic action with no explicit media type infers the one indexed type at
/// the dir and runs against that lock.
#[tokio::test]
async fn x_infers_the_media_type_for_a_generic_action() {
    let dir = tempfile::tempdir().expect("temp");
    write_lock(dir.path(), ALBUM, "a");
    let backend = Arc::new(MockBackend::new());
    let payloads = Arc::clone(&backend.payloads);
    let state = test_state_with_backend(
        engine_at(&[(ALBUM, "a", dir.path())]),
        Arc::clone(&backend),
    )
    .await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_folder",
                "dirs": [dir.path().to_string_lossy()],
                "execute": true
            }),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["runs"][0]["media"], json!(ALBUM));
    assert!(body["runs"][0].get("lock").is_none());

    let ctx = payloads
        .lock()
        .expect("payloads")
        .first()
        .expect("one executed run")
        .clone();
    assert_eq!(ctx.media.as_deref(), Some(ALBUM));
    assert!(ctx.lock.is_some());
}

/// Two indexed types at one dir are ambiguous for a generic action: the run
/// fails and names `--media` instead of running targetless.
#[tokio::test]
async fn x_reports_ambiguity_for_a_generic_action() {
    let dir = tempfile::tempdir().expect("temp");
    write_lock(dir.path(), ALBUM, "a");
    write_lock(dir.path(), BOOK, "b");
    let state = test_state(engine_at(&[
        (ALBUM, "a", dir.path()),
        (BOOK, "b", dir.path()),
    ]))
    .await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_folder",
                "dirs": [dir.path().to_string_lossy()],
                "execute": false
            }),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["runs"][0]["media"], json!(null));
    assert!(body["runs"][0].get("lock").is_none());
    let error = body["runs"][0]["error"].as_str().expect("error");
    assert!(error.contains("ambiguous"), "{error}");
    assert!(error.contains("--media"), "{error}");
}

/// A generic action over a dir that holds no indexed entity runs targetless, so
/// a dir outside the library does not fail the request.
#[tokio::test]
async fn x_runs_a_generic_action_targetless_on_an_unindexed_dir() {
    let dir = tempfile::tempdir().expect("temp");
    let backend = Arc::new(MockBackend::new());
    let payloads = Arc::clone(&backend.payloads);
    let state = test_state_with_backend(engine_with(&[]), Arc::clone(&backend)).await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_folder",
                "dirs": [dir.path().to_string_lossy()],
                "execute": true
            }),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["runs"][0]["media"], json!(null));
    assert_eq!(body["runs"][0]["dir"], json!(null));
    assert!(body["runs"][0].get("lock").is_none());

    let ctx = payloads
        .lock()
        .expect("payloads")
        .first()
        .expect("one executed run")
        .clone();
    assert_eq!(ctx.media, None);
    assert_eq!(ctx.lock, None);
}

/// A scoped action refuses an explicit media type outside its declared scope
/// before resolving a target or starting a run.
#[tokio::test]
async fn x_rejects_an_out_of_scope_media_type() {
    let backend = Arc::new(MockBackend::new());
    let payloads = Arc::clone(&backend.payloads);
    let state = test_state_with_backend(engine_with(&[]), Arc::clone(&backend)).await;
    let app = crate::secured_router(state);

    let response = app
        .clone()
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_album",
                "dirs": ["/library"],
                "media": BOOK,
                "execute": true
            }),
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = body_json(response).await;
    let error = body["error"].as_str().expect("error");
    assert!(error.contains("open_album"), "{error}");
    assert!(error.contains(BOOK), "{error}");
    assert!(error.contains(ALBUM), "{error}");

    assert!(
        payloads.lock().expect("payloads").is_empty(),
        "a rejected request starts no run"
    );
}

/// A scoped action still runs when every explicit media type is in its scope.
#[tokio::test]
async fn x_runs_a_scoped_action_with_an_in_scope_media_type() {
    let dir = tempfile::tempdir().expect("temp");
    write_lock(dir.path(), ALBUM, "a");
    let backend = Arc::new(MockBackend::new());
    let payloads = Arc::clone(&backend.payloads);
    let state = test_state_with_backend(
        engine_at(&[(ALBUM, "a", dir.path())]),
        Arc::clone(&backend),
    )
    .await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_album",
                "dirs": [dir.path().to_string_lossy()],
                "media": ALBUM,
                "execute": true
            }),
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["runs"][0]["media"], json!(ALBUM));

    let ctx = payloads
        .lock()
        .expect("payloads")
        .first()
        .expect("one executed run")
        .clone();
    assert_eq!(ctx.media.as_deref(), Some(ALBUM));
}

/// A generic action executes once for the one explicitly named media type and
/// keeps that type's lock.
#[tokio::test]
async fn x_runs_a_generic_action_with_an_explicit_media_type() {
    let dir = tempfile::tempdir().expect("temp");
    write_lock(dir.path(), BOOK, "b");
    let backend = Arc::new(MockBackend::new());
    let payloads = Arc::clone(&backend.payloads);
    let state = test_state_with_backend(
        engine_at(&[(BOOK, "b", dir.path())]),
        Arc::clone(&backend),
    )
    .await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_folder",
                "dirs": [dir.path().to_string_lossy()],
                "media": BOOK,
                "execute": true
            }),
        ))
        .await
        .expect("response");

    assert_eq!(response.status(), StatusCode::OK);
    let payloads = payloads.lock().expect("payloads").clone();
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0].media.as_deref(), Some(BOOK));
    assert!(payloads[0].lock.is_some());
}

/// Two directories with one media type produce one run per directory, in
/// argument order, each with the lock read from disk.
#[tokio::test]
async fn x_resolves_several_dirs_with_one_media_type() {
    let first = tempfile::tempdir().expect("temp");
    let second = tempfile::tempdir().expect("temp");
    write_lock(first.path(), ALBUM, "a");
    write_lock(second.path(), ALBUM, "b");

    let state = test_state(self::engine_at(&[
        (ALBUM, "a", first.path()),
        (ALBUM, "b", second.path()),
    ]))
    .await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_album",
                "dirs": [
                    first.path().to_string_lossy(),
                    second.path().to_string_lossy()
                ],
                "media": ALBUM,
                "execute": false
            }),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["runs"][0]["media"], json!(ALBUM));
    assert_eq!(body["runs"][1]["media"], json!(ALBUM));
    assert_eq!(body["runs"][0]["lock"][ALBUM]["id"], json!("a"));
    assert_eq!(body["runs"][1]["lock"][ALBUM]["id"], json!("b"));
}

/// A lock on disk that is missing or names another media type is one failing
/// run, not a failed request.
#[tokio::test]
async fn x_reports_a_missing_or_invalid_lock() {
    let dir = tempfile::tempdir().expect("temp");
    let state = test_state(engine_at(&[(ALBUM, "a", dir.path())])).await;
    let app = crate::secured_router(state);

    let request = || {
        json_request(
            "/api/x",
            &json!({
                "name": "open_folder",
                "dirs": [dir.path().to_string_lossy()],
                "media": ALBUM,
                "execute": false
            }),
        )
    };
    let error_of = |body: &Value| body["runs"][0]["error"].as_str().map(str::to_owned);

    let missing = body_json(app.clone().oneshot(request()).await.unwrap()).await;
    assert!(
        error_of(&missing).is_some_and(|e| e.contains("missing or invalid")),
        "missing lock must fail the run: {missing}"
    );
    assert!(missing["runs"][0].get("lock").is_none());

    // A lock that parses but names another media type is invalid as well.
    std::fs::write(
        lock_path(dir.path(), ALBUM),
        lock_json(BOOK, "b", &[]).to_string(),
    )
    .expect("mismatched lock");

    let invalid = body_json(app.oneshot(request()).await.unwrap()).await;
    assert!(
        error_of(&invalid).is_some_and(|e| e.contains("missing or invalid")),
        "mismatched lock must fail the run: {invalid}"
    );
    assert!(invalid["runs"][0].get("lock").is_none());
}

/// A failing `run(ctx)` is reported per run and does not fail the request.
#[tokio::test]
async fn x_reports_a_per_run_action_error() {
    let dir = tempfile::tempdir().expect("temp");
    write_lock(dir.path(), ALBUM, "a");
    let state = test_state(self::engine_at(&[(ALBUM, "a", dir.path())])).await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "fail",
                "dirs": [dir.path().to_string_lossy()],
                "execute": true
            }),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["runs"][0]["error"], json!("the action raised"));
    assert!(body["runs"][0].get("lock").is_none());
}

/// Every request-shape failure maps to its documented status.
#[tokio::test]
async fn x_rejects_bad_requests() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    let cases = [
        (
            json_request("/api/x", &json!({ "name": "open_album" })),
            StatusCode::BAD_REQUEST,
        ),
        (
            json_request(
                "/api/x",
                &json!({"name": "open_folder", "dirs": ["relative"]}),
            ),
            StatusCode::BAD_REQUEST,
        ),
        (
            json_request("/api/x", &json!({"name": "open_folder", "media": "movie"})),
            StatusCode::BAD_REQUEST,
        ),
        (
            json_request("/api/x", &json!({ "name": "missing" })),
            StatusCode::NOT_FOUND,
        ),
    ];

    for (request, expected) in cases {
        assert_eq!(x_status(&app, request).await, expected);
    }
}

/// `media` is one optional media type, so an array fails at the extractor.
#[tokio::test]
async fn x_rejects_a_media_array() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    let request = json_request(
        "/api/x",
        &json!({"name": "open_folder", "dirs": ["/library"], "media": [ALBUM, BOOK]}),
    );

    assert_eq!(
        x_status(&app, request).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

/// `execute: false` is a CLI-only mode; a browser marker rejects it.
#[tokio::test]
async fn x_rejects_a_browser_delegation() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    for header in [
        ("origin", "http://localhost:5173"),
        ("sec-fetch-site", "same-origin"),
    ] {
        let request = Request::post("/api/x")
            .header("host", "127.0.0.1:8000")
            .header("content-type", "application/json")
            .header(header.0, header.1)
            .body(Body::from(
                json!({ "name": "open_folder", "execute": false }).to_string(),
            ))
            .unwrap();

        assert_eq!(
            x_status(&app, request).await,
            StatusCode::BAD_REQUEST,
            "{}",
            header.0
        );
    }
}

/// A body that is not JSON fails at the extractor, not in the handler.
#[tokio::test]
async fn x_rejects_a_non_json_body() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    let text = Request::post("/api/x")
        .header("host", "127.0.0.1:8000")
        .header("content-type", "text/plain")
        .body(Body::from("name=open_folder"))
        .unwrap();
    assert_eq!(
        x_status(&app, text).await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );

    let broken = Request::post("/api/x")
        .header("host", "127.0.0.1:8000")
        .header("content-type", "application/json")
        .body(Body::from("{"))
        .unwrap();
    assert_eq!(
        x_status(&app, broken).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

/// A missing or unindexed target is a run error, not a request error.
#[tokio::test]
async fn x_reports_unresolved_targets_in_the_run() {
    let dir = tempfile::tempdir().expect("temp");
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    let response = app
        .clone()
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_album",
                "dirs": [dir.path().to_string_lossy()],
                "execute": false
            }),
        ))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert!(
        body["runs"][0]["error"]
            .as_str()
            .expect("error")
            .contains("run 'datamile update'")
    );

    let missing = dir.path().join("gone");
    let response = app
        .clone()
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_folder",
                "dirs": [missing.to_string_lossy()],
                "execute": false
            }),
        ))
        .await
        .unwrap();
    let body = body_json(response).await;
    assert!(
        body["runs"][0]["error"]
            .as_str()
            .expect("error")
            .contains("does not exist")
    );

    // An explicit media type must not replace the directory error with a lock
    // read error, and it must not multiply the error per media type.
    let response = app
        .clone()
        .oneshot(json_request(
            "/api/x",
            &json!({
                "name": "open_folder",
                "dirs": [missing.to_string_lossy()],
                "media": ALBUM,
                "execute": false
            }),
        ))
        .await
        .unwrap();
    let body = body_json(response).await;
    let runs = body["runs"].as_array().expect("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["media"], json!(ALBUM));
    assert!(
        runs[0]["error"]
            .as_str()
            .expect("error")
            .contains("does not exist")
    );
}

/// A dir indexed only outside a scoped action's media types reports the
/// mismatch instead of suggesting a `--media` the guard would reject.
#[tokio::test]
async fn x_reports_a_scoped_action_mismatch() {
    let dir = tempfile::tempdir().expect("temp");
    write_lock(dir.path(), BOOK, "b");
    let state = test_state(engine_at(&[(BOOK, "b", dir.path())])).await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/x",
            &json!({ "name": "open_album", "dirs": [dir.path().to_string_lossy()] }),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    let error = body["runs"][0]["error"].as_str().expect("error");
    assert!(error.contains(BOOK), "{error}");
    assert!(error.contains(ALBUM), "{error}");
    assert!(!error.contains("pass --media"), "{error}");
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

/// The guard rejects a Host that could only come from DNS rebinding.
#[tokio::test]
async fn mutating_routes_require_an_allowed_host() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    for path in ["/api/reset", "/api/x", "/api/playback/clear"] {
        let evil = Request::post(path)
            .header("host", "evil.com:8000")
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            x_status(&app, evil).await,
            StatusCode::FORBIDDEN,
            "path {path}"
        );
    }

    let missing = Request::post("/api/reset").body(Body::empty()).unwrap();
    assert_eq!(x_status(&app, missing).await, StatusCode::FORBIDDEN);

    for host in [
        "localhost",
        "127.0.0.1:8000",
        "[::1]",
        "[::1]:8000",
        "192.168.1.5:9000",
    ] {
        let request = Request::post("/api/reset")
            .header("host", host)
            .body(Body::empty())
            .unwrap();
        assert_eq!(x_status(&app, request).await, StatusCode::OK, "host {host}");
    }
}

/// Configured hostnames and CIDRs extend the built-in allowlist for both the
/// `Host` guard and the CORS policy.
#[tokio::test]
async fn mutating_routes_allow_configured_origins() {
    let state = test_state(engine_with(&[])).await;
    state.reload_allow(
        "127.0.0.1",
        &["box.lan".to_string(), "10.0.0.0/8".to_string()],
    );
    let app = crate::secured_router(state);

    for host in ["box.lan:8000", "10.1.2.3:8000"] {
        let request = Request::post("/api/reset")
            .header("host", host)
            .body(Body::empty())
            .unwrap();
        assert_eq!(x_status(&app, request).await, StatusCode::OK, "host {host}");
    }

    let origin = Request::post("/api/reset")
        .header("host", "127.0.0.1:8000")
        .header("origin", "https://box.lan:5173")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(origin).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .expect("cors header"),
        "https://box.lan:5173"
    );
}

/// A bare address in `server.allowed_origins` admits the Host that names it,
/// because a request Host may be an address literal.
#[tokio::test]
async fn mutating_routes_allow_a_bare_address_entry() {
    let state = test_state(engine_with(&[])).await;
    state.reload_allow(
        "127.0.0.1",
        &["10.0.0.5".to_string(), "[fd00::1]".to_string()],
    );
    let app = crate::secured_router(state);

    for host in ["10.0.0.5:8000", "[fd00::1]:8000"] {
        let request = Request::post("/api/reset")
            .header("host", host)
            .body(Body::empty())
            .unwrap();
        assert_eq!(x_status(&app, request).await, StatusCode::OK, "host {host}");
    }

    let other = Request::post("/api/reset")
        .header("host", "10.0.0.6:8000")
        .body(Body::empty())
        .unwrap();
    assert_eq!(x_status(&app, other).await, StatusCode::FORBIDDEN);
}

/// A config reload refreshes the allowlist that both the Host guard and the
/// CORS policy read, so a new origin works without a daemon restart.
#[tokio::test]
async fn reloading_the_allowlist_reaches_the_guard_and_the_cors_policy() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(Arc::clone(&state));

    let before = Request::post("/api/reset")
        .header("host", "box.lan:8000")
        .header("origin", "https://box.lan:5173")
        .body(Body::empty())
        .unwrap();
    assert_eq!(x_status(&app, before).await, StatusCode::FORBIDDEN);

    state.reload_allow("127.0.0.1", &["box.lan".to_string()]);

    let after = Request::post("/api/reset")
        .header("host", "box.lan:8000")
        .header("origin", "https://box.lan:5173")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(after).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .expect("cors header"),
        "https://box.lan:5173"
    );
}

/// `Origin: null` and public origins are rejected on mutating routes.
#[tokio::test]
async fn mutating_routes_require_an_allowed_origin() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    for origin in ["null", "https://example.com"] {
        let request = Request::post("/api/reset")
            .header("host", "127.0.0.1:8000")
            .header("origin", origin)
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            x_status(&app, request).await,
            StatusCode::FORBIDDEN,
            "origin {origin}"
        );
    }

    let allowed = Request::post("/api/reset")
        .header("host", "127.0.0.1:8000")
        .header("origin", "http://localhost:5173")
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(allowed).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .expect("cors header"),
        "http://localhost:5173"
    );
}

/// `INIT` and `LOGIC_UPDATE` carry the derived action map, not a flat one.
#[tokio::test]
async fn init_and_logic_update_broadcast_the_action_map() {
    let state = test_state(engine_with(&[])).await;
    let mut events = state.tx.subscribe();

    let init: Value =
        serde_json::from_str(&crate::api::websocket::init_payload(&state).await)
            .expect("init json");
    assert_eq!(
        init["actions"]["open_folder"]["label"],
        json!("Open folder")
    );
    assert_eq!(
        init["actions"]["open_album"]["media"][ALBUM]["label"],
        json!("Open Album")
    );

    let app = crate::secured_router(state);
    let response = app.oneshot(empty_post("/api/reset")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let event: Value =
        serde_json::from_str(&events.recv().await.expect("event")).expect("event json");
    assert_eq!(event["type"], json!("LOGIC_UPDATE"));
    assert_eq!(
        event["actions"]["open_album"]["media"][ALBUM]["label"],
        json!("Open Album")
    );
}

#[tokio::test]
async fn router_rejects_an_empty_image_cache_request() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request(
            "/api/images/cache",
            &json!({"format": "bmp", "size": 200, "filter": "lanczos"}),
        ))
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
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

/// A cold-cache image read falls back to the next owner that still has its
/// source file on disk.
#[tokio::test]
async fn image_cold_cache_recovers_from_a_surviving_owner() {
    let dir = tempfile::tempdir().expect("temp");
    let cache_root = dir.path().join("cache");
    let gone = dir.path().join("gone.png");
    let alive = dir.path().join("alive.png");
    write_png(&alive);

    let address = "shared-address";
    let mut engine = engine_with(&[]);
    engine
        .upsert_entity(
            record(ALBUM, "a", &lock_json(ALBUM, "a", &[])),
            Vec::new(),
            vec![(address.to_string(), image_spec(), gone)],
            json!({}),
        )
        .expect("first owner ingests");
    engine
        .upsert_entity(
            record(BOOK, "a", &lock_json(BOOK, "a", &[])),
            Vec::new(),
            vec![(address.to_string(), image_spec(), alive)],
            json!({}),
        )
        .expect("second owner ingests");

    let state = test_state(engine).await;
    state.config.write().await.cache_root = cache_root.clone();

    let response = crate::api::router(state)
        .oneshot(
            Request::get(format!("/api/images/{address}.png"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let master = cache_root.join("images").join(address).join("master.qoi");
    assert!(master.exists(), "the surviving owner renders the master");
    assert_eq!(
        qoi_header(&master),
        (16, 16, 3),
        "the rebuild renders to the size the lock carries"
    );
}

/// A cold-cache identity master is rebuilt as a copy, keeping the source alpha
/// channel.
#[tokio::test]
async fn image_cold_cache_rebuilds_an_identity_master() {
    let dir = tempfile::tempdir().expect("temp");
    let cache_root = dir.path().join("cache");
    let source = dir.path().join("cover.png");
    write_rgba_png(&source);

    let address = "identity-address";
    let mut engine = engine_with(&[]);
    engine
        .upsert_entity(
            record(ALBUM, "a", &lock_json(ALBUM, "a", &[])),
            Vec::new(),
            vec![(address.to_string(), identity_spec(), source)],
            json!({}),
        )
        .expect("identity owner ingests");

    let state = test_state(engine).await;
    state.config.write().await.cache_root = cache_root.clone();

    let response = crate::api::router(state)
        .oneshot(
            Request::get(format!("/api/images/{address}.png"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let master = cache_root.join("images").join(address).join("master.qoi");
    assert_eq!(qoi_header(&master), (8, 8, 4), "alpha survives the rebuild");
}

/// INIT carries both media types, even when they share an id.
#[tokio::test]
async fn init_payload_groups_media_by_type() {
    let state = test_state(engine_with(&[
        (ALBUM, "Dune", album_eval()),
        (BOOK, "Dune", json!({ "libraries": { "books": true } })),
    ]))
    .await;

    let payload: Value =
        serde_json::from_str(&crate::api::websocket::init_payload(&state).await)
            .expect("init payload");

    assert_eq!(payload["type"], json!("INIT"));
    assert_eq!(payload["media"][ALBUM]["Dune"]["id"], json!("Dune"));
    assert_eq!(payload["media"][BOOK]["Dune"]["id"], json!("Dune"));
    assert_eq!(payload["shelves"]["recent"], json!(["Dune"]));
}

/// View, group and shelf responses are scoped by `media_type` and omit
/// `sublabel`.
#[tokio::test]
async fn websocket_requests_are_scoped_by_media_type() {
    let state = test_state(engine_with(&[
        (ALBUM, "Dune", album_eval()),
        (BOOK, "Dune", json!({ "libraries": { "books": true } })),
    ]))
    .await;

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

/// `/api/identity` is what a CLI compares before delegating: the config it
/// serves, its version, and whether its last reload failed.
#[tokio::test]
async fn router_reports_identity() {
    let state = test_state(engine_with(&[])).await;
    let app = crate::api::router(state);

    let response = app
        .oneshot(Request::get("/api/identity").body(Body::empty()).unwrap())
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["config_path"], json!("/config/init.lua"));
    assert_eq!(body["version"], json!(crate::VERSION));
    assert_eq!(body["reload_error"], json!(null));
}

/// A pass that cannot start still ends the stream with `Finished`, so the CLI
/// reports the failure instead of a truncated stream.
#[tokio::test]
async fn update_stream_reports_a_start_failure_as_events() {
    let state =
        test_state_with_backend(engine_with(&[]), Arc::new(MockBackend::failing())).await;
    let app = crate::secured_router(state);

    let response = app
        .oneshot(json_request("/api/update", &json!({"force": false})))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    let text = String::from_utf8(bytes.to_vec()).expect("utf8");
    let events: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON event per line"))
        .collect();

    assert_eq!(events.len(), 2, "{text}");
    assert_eq!(events[0]["event"], json!("failed"));
    assert_eq!(
        events[0]["error"],
        json!("the compile pool could not start")
    );
    assert_eq!(events[1]["event"], json!("finished"));
    assert_eq!(events[1]["failed"], json!(1));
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
