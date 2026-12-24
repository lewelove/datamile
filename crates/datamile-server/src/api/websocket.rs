//! The `/ws` socket: `INIT`, push-only update notifications, and named View
//! subscriptions.

use std::collections::BTreeMap;
use std::sync::Arc;

use ax_ws::{CloseFrame, Message, WebSocket};
use axum::extract::{State, WebSocketUpgrade, ws as ax_ws};
use axum::response::Response;
use datamile_domain::{SessionCurrent, SessionItem, SessionObject};
use datamile_logic::{
    Branches, PredicateExpr, Sequence, Split, ViewBucket, ViewRequest, ViewResponse,
    ViewTarget, ViewTrees,
};
use datamile_mpd::{PlayerState, SingleMode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::state::{ServerState, StatePublish};

/// The maximum number of open Views one socket can hold.
const MAX_OPEN_VIEWS: usize = 16;

/// The close reason a lagged socket receives before the server drops it.
pub(crate) const LAG_CLOSE_REASON: &str = "broadcast lagged; reconnect to refresh state";

/// The frame type names shared by the socket protocol.
const FRAME_INIT: &str = "INIT";
const FRAME_CONFIG_UPDATE: &str = "CONFIG_UPDATE";
const FRAME_MEDIA_UPDATE: &str = "MEDIA_UPDATE";
const FRAME_SESSIONS: &str = "SESSIONS";
const FRAME_SESSIONS_DELTA: &str = "SESSIONS_DELTA";
const FRAME_VIEW: &str = "VIEW";
const FRAME_VIEW_DELTA: &str = "VIEW_DELTA";
const FRAME_VIEW_ERROR: &str = "VIEW_ERROR";
const FRAME_ERROR: &str = "ERROR";
const FRAME_VIEW_REQUEST: &str = "VIEW_REQUEST";
const FRAME_VIEW_CLOSE: &str = "VIEW_CLOSE";

pub(crate) async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<ServerState>>,
) -> Response {
    ws.on_upgrade(|socket| handle_socket(socket, state))
}

/// One open View on one socket: the accepted request and the last complete
/// document the client received for it.
struct OpenView {
    id: String,
    request: ViewRequest,
    last_sent: ViewResponse,
}

/// One connection's View map. The vector keeps open-view order, which is the
/// order recompute frames are sent in.
struct OpenViews {
    entries: Vec<OpenView>,
}

impl OpenViews {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    fn remove(&mut self, id: &str) {
        self.entries.retain(|entry| entry.id != id);
    }

    fn replace(&mut self, index: usize, request: ViewRequest, response: ViewResponse) {
        let entry = &mut self.entries[index];
        entry.request = request;
        entry.last_sent = response;
    }

    fn push(&mut self, id: String, request: ViewRequest, response: ViewResponse) {
        self.entries.push(OpenView {
            id,
            request,
            last_sent: response,
        });
    }
}

#[derive(Serialize)]
struct NoticeFrame<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    revision: u64,
}

#[derive(Serialize)]
struct SessionsFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    revision: u64,
    mpd: Option<&'a SessionObject>,
}

/// A present delta field that carries either a value or an explicit null.
#[derive(Serialize)]
#[serde(untagged)]
enum Nullable<T> {
    Value(T),
    Null,
}

/// One partial session object in a `SESSIONS_DELTA` frame.
///
/// An absent field keeps the old value. `duration` and `current` carry a nullable
/// value, so a cleared field writes an explicit `null` instead of omitting it.
#[derive(Serialize)]
struct SessionDelta<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<PlayerState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    volume: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeat: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    random: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    single: Option<SingleMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    consume: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    crossfade: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration: Option<Nullable<f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current: Option<Nullable<SessionCurrent>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    items: Option<&'a [SessionItem]>,
}

#[derive(Serialize)]
struct SessionsDeltaFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    base: u64,
    revision: u64,
    mpd: SessionDelta<'a>,
}

#[derive(Serialize)]
struct MediaUpdateFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    revision: u64,
    media_type: &'a str,
    changed: &'a [String],
    removed: &'a [String],
}

#[derive(Serialize)]
struct FullViewFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    view: &'a str,
    #[serde(flatten)]
    response: &'a ViewResponse,
}

#[derive(Serialize)]
struct DeltaViewFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    view: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    targets: Option<&'a [ViewTarget]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trees: Option<&'a BTreeMap<String, BTreeMap<String, Option<&'a Value>>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    buckets: Option<&'a [ViewBucket]>,
}

#[derive(Serialize)]
struct ErrorFrame<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    view: Option<&'a str>,
    error: &'a str,
}

struct ViewDelta<'a> {
    targets: Option<&'a [ViewTarget]>,
    trees: Option<BTreeMap<String, BTreeMap<String, Option<&'a Value>>>>,
    buckets: Option<&'a [ViewBucket]>,
}

#[derive(Deserialize)]
struct FrameHead {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct ViewIdFrame {
    #[serde(default)]
    view: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewCloseFrame {
    #[serde(rename = "type")]
    _kind: String,
    #[serde(rename = "view")]
    _view: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewRequestFrame {
    #[serde(rename = "type")]
    _kind: String,
    view: String,
    #[serde(default)]
    predicate: PredicateExpr,
    #[serde(default)]
    sequence: Sequence,
    #[serde(default)]
    split: Option<Split>,
    #[serde(default)]
    branches: Option<Branches>,
}

impl ViewRequestFrame {
    fn into_parts(self) -> (String, ViewRequest) {
        let request = ViewRequest {
            predicate: self.predicate,
            sequence: self.sequence,
            split: self.split,
            branches: self.branches,
        };
        (self.view, request)
    }
}

fn encode<T: Serialize>(frame: &T) -> String {
    serde_json::to_string(frame).expect("a socket frame always serializes")
}

async fn send_text(socket: &mut WebSocket, text: String) -> bool {
    socket.send(Message::Text(text.into())).await.is_ok()
}

async fn send_error_frame(
    socket: &mut WebSocket,
    kind: &'static str,
    view: Option<&str>,
    error: &str,
) -> bool {
    let frame = encode(&ErrorFrame { kind, view, error });
    send_text(socket, frame).await
}

async fn send_view_error(socket: &mut WebSocket, view: &str, error: &str) -> bool {
    send_error_frame(socket, FRAME_VIEW_ERROR, Some(view), error).await
}

async fn send_generic_error(socket: &mut WebSocket, error: &str) -> bool {
    send_error_frame(socket, FRAME_ERROR, None, error).await
}

async fn evaluate_view(
    state: &Arc<ServerState>,
    request: &ViewRequest,
) -> Result<ViewResponse, String> {
    let state = Arc::clone(state);
    let request = request.clone();
    let result = tokio::task::spawn_blocking(move || state.view_query(&request)).await;

    match result {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(format!("view task failed: {error}")),
    }
}

/// Builds the changed sections of a `VIEW_DELTA` against `old`.
fn delta_document<'a>(
    old: &'a ViewResponse,
    new: &'a ViewResponse,
) -> Option<ViewDelta<'a>> {
    let targets = (old.targets != new.targets).then_some(new.targets.as_slice());
    let trees = trees_delta(old.trees.as_ref(), new.trees.as_ref());
    let buckets =
        (old.buckets != new.buckets).then(|| new.buckets.as_deref().unwrap_or(&[]));
    if targets.is_none() && trees.is_none() && buckets.is_none() {
        return None;
    }

    Some(ViewDelta {
        targets,
        trees,
        buckets,
    })
}

fn trees_delta<'a>(
    old: Option<&'a ViewTrees>,
    new: Option<&'a ViewTrees>,
) -> Option<BTreeMap<String, BTreeMap<String, Option<&'a Value>>>> {
    let Some(new_trees) = new else {
        return trees_removal(old);
    };
    if new_trees.is_empty() {
        let had_trees = old.is_some_and(|trees| !trees.is_empty());
        return had_trees.then(BTreeMap::new);
    }
    let mut delta: BTreeMap<String, BTreeMap<String, Option<&'a Value>>> =
        BTreeMap::new();

    for (media, entries) in new_trees {
        for (id, tree) in entries {
            let old_tree = old
                .and_then(|trees| trees.get(media))
                .and_then(|entries| entries.get(id));
            if old_tree != Some(tree) {
                delta
                    .entry(media.clone())
                    .or_default()
                    .insert(id.clone(), Some(tree));
            }
        }
    }

    if let Some(old_trees) = old {
        for (media, entries) in old_trees {
            for id in entries.keys() {
                let kept = new_trees
                    .get(media)
                    .is_some_and(|entries| entries.contains_key(id));
                if !kept {
                    delta
                        .entry(media.clone())
                        .or_default()
                        .insert(id.clone(), None);
                }
            }
        }
    }

    (!delta.is_empty()).then_some(delta)
}

fn trees_removal(
    old: Option<&ViewTrees>,
) -> Option<BTreeMap<String, BTreeMap<String, Option<&Value>>>> {
    let had_trees = old.is_some_and(|trees| !trees.is_empty());
    had_trees.then(BTreeMap::new)
}

/// Returns the frame to send for one changed View.
///
/// The full `VIEW` is sent when the encoded delta is not smaller, so a large
/// change never costs more bytes than a fresh document.
pub(crate) fn change_frame(
    view_id: &str,
    old: &ViewResponse,
    new: &ViewResponse,
) -> Option<String> {
    let delta = delta_document(old, new)?;
    let delta_frame = DeltaViewFrame {
        kind: FRAME_VIEW_DELTA,
        view: view_id,
        targets: delta.targets,
        trees: delta.trees.as_ref(),
        buckets: delta.buckets,
    };
    let delta_json = encode(&delta_frame);
    let full_frame = FullViewFrame {
        kind: FRAME_VIEW,
        view: view_id,
        response: new,
    };
    let full_json = encode(&full_frame);

    if delta_json.len() < full_json.len() {
        Some(delta_json)
    } else {
        Some(full_json)
    }
}

async fn handle_view_request(
    request: ViewRequest,
    view_id: String,
    state: &Arc<ServerState>,
    views: &mut OpenViews,
    socket: &mut WebSocket,
) -> bool {
    let existing = views.index_of(&view_id);
    if existing.is_none() && views.entries.len() >= MAX_OPEN_VIEWS {
        return send_view_error(
            socket,
            &view_id,
            &format!("too many open views (max {MAX_OPEN_VIEWS})"),
        )
        .await;
    }

    let response = match evaluate_view(state, &request).await {
        Ok(response) => response,
        Err(error) => return send_view_error(socket, &view_id, &error).await,
    };
    let frame = encode(&FullViewFrame {
        kind: FRAME_VIEW,
        view: &view_id,
        response: &response,
    });
    if !send_text(socket, frame).await {
        return false;
    }
    match existing {
        Some(index) => views.replace(index, request, response),
        None => views.push(view_id, request, response),
    }
    true
}

fn require_frame_view(text: &str) -> Result<String, String> {
    let frame: ViewIdFrame =
        serde_json::from_str(text).map_err(|_| "view: must be a string".to_string())?;
    match frame.view {
        Some(view) if !view.is_empty() => Ok(view),
        Some(_) => Err("view: must be a non-empty string".to_string()),
        None => Err("view: missing required field".to_string()),
    }
}

async fn handle_close_frame(
    text: &str,
    view_id: String,
    views: &mut OpenViews,
    socket: &mut WebSocket,
) -> bool {
    match serde_json::from_str::<ViewCloseFrame>(text) {
        Ok(_) => {
            views.remove(&view_id);
            true
        }
        Err(error) => send_view_error(socket, &view_id, &error.to_string()).await,
    }
}

async fn handle_request_frame(
    text: &str,
    view_id: String,
    state: &Arc<ServerState>,
    views: &mut OpenViews,
    socket: &mut WebSocket,
) -> bool {
    let frame: ViewRequestFrame = match serde_json::from_str(text) {
        Ok(frame) => frame,
        Err(error) => {
            return send_view_error(socket, &view_id, &error.to_string()).await;
        }
    };
    let (view_id, request) = frame.into_parts();
    handle_view_request(request, view_id, state, views, socket).await
}

async fn handle_client_text(
    text: &str,
    state: &Arc<ServerState>,
    views: &mut OpenViews,
    socket: &mut WebSocket,
) -> bool {
    let head: FrameHead = match serde_json::from_str(text) {
        Ok(head) => head,
        Err(error) => {
            let message = format!("malformed JSON: {error}");
            return send_generic_error(socket, &message).await;
        }
    };
    if head.kind != FRAME_VIEW_REQUEST && head.kind != FRAME_VIEW_CLOSE {
        let message = format!("unknown frame type '{}'", head.kind);
        return send_generic_error(socket, &message).await;
    }
    let view_id = match require_frame_view(text) {
        Ok(view_id) => view_id,
        Err(error) => {
            return send_error_frame(socket, FRAME_VIEW_ERROR, None, &error).await;
        }
    };
    if head.kind == FRAME_VIEW_CLOSE {
        return handle_close_frame(text, view_id, views, socket).await;
    }
    handle_request_frame(text, view_id, state, views, socket).await
}

async fn send_publish_base(publish: &StatePublish, socket: &mut WebSocket) -> bool {
    if publish.config_changed {
        let frame = encode(&NoticeFrame {
            kind: FRAME_CONFIG_UPDATE,
            revision: publish.revision,
        });
        if !send_text(socket, frame).await {
            return false;
        }
    }

    for update in &publish.media_updates {
        let frame = encode(&MediaUpdateFrame {
            kind: FRAME_MEDIA_UPDATE,
            revision: publish.revision,
            media_type: &update.media_type,
            changed: &update.changed,
            removed: &update.removed,
        });
        if !send_text(socket, frame).await {
            return false;
        }
    }

    true
}

/// The last session frame sent on one socket.
#[derive(Clone, Debug)]
pub(crate) struct SessionCursor {
    pub(crate) revision: u64,
    pub(crate) session: Option<SessionObject>,
}

fn nullable_or_null<T>(value: Option<T>) -> Nullable<T> {
    match value {
        Some(inner) => Nullable::Value(inner),
        None => Nullable::Null,
    }
}

fn float_changed(old: f64, new: f64) -> bool {
    old.to_bits() != new.to_bits()
}

fn optional_float_changed(old: Option<f64>, new: Option<f64>) -> bool {
    old.map(f64::to_bits) != new.map(f64::to_bits)
}

fn session_delta<'a>(old: &SessionObject, new: &'a SessionObject) -> SessionDelta<'a> {
    SessionDelta {
        state: (old.state != new.state).then_some(new.state),
        volume: (old.volume != new.volume).then_some(new.volume),
        repeat: (old.repeat != new.repeat).then_some(new.repeat),
        random: (old.random != new.random).then_some(new.random),
        single: (old.single != new.single).then_some(new.single),
        consume: (old.consume != new.consume).then_some(new.consume),
        crossfade: float_changed(old.crossfade, new.crossfade).then_some(new.crossfade),
        elapsed: float_changed(old.elapsed, new.elapsed).then_some(new.elapsed),
        duration: if optional_float_changed(old.duration, new.duration) {
            Some(nullable_or_null(new.duration))
        } else {
            None
        },
        current: if old.current == new.current {
            None
        } else {
            Some(nullable_or_null(new.current))
        },
        items: (old.items != new.items).then_some(new.items.as_slice()),
    }
}

/// Picks the smaller session frame for one socket.
///
/// A missing old session or an old `mpd: null` sends a full `SESSIONS` frame.
/// With two session objects it sends a `SESSIONS_DELTA` only when that encoded
/// frame is smaller than the full one.
pub(crate) fn session_frame_choice(
    cursor: &SessionCursor,
    revision: u64,
    session: Option<&SessionObject>,
) -> String {
    if let (Some(old), Some(new)) = (cursor.session.as_ref(), session) {
        let delta = encode(&SessionsDeltaFrame {
            kind: FRAME_SESSIONS_DELTA,
            base: cursor.revision,
            revision,
            mpd: session_delta(old, new),
        });
        let full = encode(&SessionsFrame {
            kind: FRAME_SESSIONS,
            revision,
            mpd: Some(new),
        });
        if delta.len() < full.len() {
            return delta;
        }
        return full;
    }

    encode(&SessionsFrame {
        kind: FRAME_SESSIONS,
        revision,
        mpd: session,
    })
}

async fn send_sessions(
    socket: &mut WebSocket,
    revision: u64,
    session: Option<&SessionObject>,
) -> bool {
    let frame = encode(&SessionsFrame {
        kind: FRAME_SESSIONS,
        revision,
        mpd: session,
    });
    send_text(socket, frame).await
}

async fn send_session_update(
    socket: &mut WebSocket,
    revision: u64,
    session: Option<&SessionObject>,
    cursor: &mut SessionCursor,
) -> bool {
    let frame = session_frame_choice(cursor, revision, session);
    if !send_text(socket, frame).await {
        return false;
    }
    cursor.revision = revision;
    cursor.session = session.cloned();
    true
}

async fn recompute_open_views(
    state: &Arc<ServerState>,
    views: &mut OpenViews,
    socket: &mut WebSocket,
) -> bool {
    for entry in &mut views.entries {
        let view_id = entry.id.clone();
        let request = entry.request.clone();

        let response = match evaluate_view(state, &request).await {
            Ok(response) => response,
            Err(error) => {
                let frame = encode(&ErrorFrame {
                    kind: FRAME_VIEW_ERROR,
                    view: Some(&view_id),
                    error: &error,
                });
                if !send_text(socket, frame).await {
                    return false;
                }
                continue;
            }
        };

        if entry.last_sent == response {
            continue;
        }
        let Some(frame) = change_frame(&view_id, &entry.last_sent, &response) else {
            continue;
        };
        if !send_text(socket, frame).await {
            return false;
        }
        entry.last_sent = response;
    }

    true
}

async fn handle_publish(
    publish: StatePublish,
    state: &Arc<ServerState>,
    views: &mut OpenViews,
    session: &mut SessionCursor,
    socket: &mut WebSocket,
) -> bool {
    if !send_publish_base(&publish, socket).await {
        return false;
    }

    if !recompute_open_views(state, views, socket).await {
        return false;
    }

    if publish.sessions_changed {
        return send_session_update(
            socket,
            publish.revision,
            publish.session.as_ref(),
            session,
        )
        .await;
    }

    true
}

async fn close_for_lag(socket: &mut WebSocket, skipped: u64) {
    log::warn!("Client lagged by {skipped} messages; closing socket");
    let frame = CloseFrame {
        code: ax_ws::close_code::ERROR,
        reason: LAG_CLOSE_REASON.into(),
    };
    if let Err(error) = socket.send(Message::Close(Some(frame))).await {
        log::debug!("Lag close failed: {error}");
    }
}

async fn handle_socket_message(
    message: Result<Message, axum::Error>,
    state: &Arc<ServerState>,
    views: &mut OpenViews,
    socket: &mut WebSocket,
) -> bool {
    match message {
        Ok(Message::Text(text)) => {
            handle_client_text(text.as_str(), state, views, socket).await
        }
        Ok(Message::Close(_)) | Err(_) => {
            log::info!("Client disconnected");
            false
        }
        Ok(_) => true,
    }
}

async fn send_init_and_sessions(
    state: &ServerState,
    socket: &mut WebSocket,
) -> Option<SessionCursor> {
    let revision = state.revision();
    let init_payload = state.snapshot_payload(Some(FRAME_INIT), revision).await;
    let session = state.session_object().await;
    if !send_text(socket, init_payload.to_string()).await {
        return None;
    }
    if !send_sessions(socket, revision, session.as_ref()).await {
        return None;
    }
    Some(SessionCursor { revision, session })
}

async fn handle_socket(mut socket: WebSocket, state: Arc<ServerState>) {
    log::info!("Client connected");

    // Subscribe before sending INIT, so a client that has read INIT receives
    // every later broadcast.
    let mut rx = state.events.subscribe();
    let Some(mut session) = send_init_and_sessions(&state, &mut socket).await else {
        return;
    };

    let mut views = OpenViews::new();
    loop {
        tokio::select! {
            maybe_msg = socket.recv() => {
                let Some(message) = maybe_msg else {
                    log::info!("Client disconnected");
                    break;
                };
                if !handle_socket_message(message, &state, &mut views, &mut socket).await {
                    break;
                }
            }
            result = rx.recv() => {
                match result {
                    Ok(publish) => {
                        if !handle_publish(publish, &state, &mut views, &mut session, &mut socket).await {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        close_for_lag(&mut socket, skipped).await;
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}
