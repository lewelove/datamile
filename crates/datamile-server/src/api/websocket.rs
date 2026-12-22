//! The `/ws` socket: the request frames it parses and the replies it sends.
//!
//! The request types live here beside the socket adapter that reads them. The
//! state queries take them as they are, so a client frame has one parsed form.

use std::sync::Arc;

use ax_ws::WebSocket;
use axum::extract::{State, WebSocketUpgrade, ws as ax_ws};
use axum::response::Response;
use datamile_logic::SortOrder;
use datamile_mpd::MpdCommand;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::state::{ServerState, logic_payload, presets_payload};

/// The library a request falls back to when it names none.
pub(crate) const DEFAULT_LIBRARY: &str = "library";

/// The sort key a view falls back to when it names none.
pub(crate) const DEFAULT_SORT: &str = "default";

pub(crate) async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<ServerState>>,
) -> Response {
    ws.on_upgrade(|socket| handle_socket(socket, state))
}

pub(crate) async fn init_payload(state: &ServerState) -> String {
    let init = state.init_snapshot().await;
    let logic = logic_payload(&init.manifest);
    let presets = presets_payload(&init.manifest);
    let manifest = init.manifest.legacy_wire();

    json!({
        "type": "INIT",
        "media": init.media,
        "manifest": manifest,
        "logic": logic,
        "presets": presets,
        "actions": init.actions,
        "shelves": init.shelves,
        "ui_state": init.ui_state
    })
    .to_string()
}

/// Subscribes a new socket before it asks MPD for a status.
///
/// A status that arrives during the refresh must reach the new socket. If the
/// socket subscribed after the send, it would miss that status and show an
/// empty queue until the next MPD event.
pub(crate) async fn subscribe_and_refresh(
    state: &ServerState,
) -> broadcast::Receiver<String> {
    let events = state.events.subscribe();
    state.mpd.send(MpdCommand::Refresh).await;
    events
}

async fn send_json(socket: &mut WebSocket, payload: Value) {
    let _ = socket
        .send(ax_ws::Message::Text(payload.to_string().into()))
        .await;
}

/// The response to one parsed client request.
pub(crate) async fn request_response(state: &ServerState, request: WsRequest) -> Value {
    match request {
        WsRequest::View(request) => {
            let (media_type, ids) = state.view(&request).await;
            json!({ "type": "VIEW_DATA", "media_type": media_type, "ids": ids })
        }
        WsRequest::Shelf(request) => {
            let (media_type, ids) = state.shelf(&request).await;
            json!({ "type": "SHELF_DATA", "media_type": media_type, "ids": ids })
        }
        WsRequest::Group(request) => {
            let (media_type, result) = state.group(&request).await;
            json!({
                "type": "GROUP_RESULT",
                "media_type": media_type,
                "key": request.key.as_deref().unwrap_or(""),
                "result": result
            })
        }
    }
}

async fn process_client_msg(text: &str, socket: &mut WebSocket, state: &ServerState) {
    let Ok(request) = serde_json::from_str::<WsRequest>(text) else {
        return;
    };

    send_json(socket, request_response(state, request).await).await;
}

async fn handle_inbound_msg(
    msg: Result<ax_ws::Message, axum::Error>,
    socket: &mut WebSocket,
    state: &ServerState,
) -> bool {
    match msg {
        Ok(ax_ws::Message::Text(text)) => {
            process_client_msg(&text, socket, state).await;
            true
        }
        Ok(ax_ws::Message::Close(_)) | Err(_) => {
            log::info!("Client disconnected");
            false
        }
        _ => true,
    }
}

async fn handle_broadcast_msg(
    res: Result<String, tokio::sync::broadcast::error::RecvError>,
    socket: &mut WebSocket,
) -> bool {
    match res {
        Ok(msg) => socket.send(ax_ws::Message::Text(msg.into())).await.is_ok(),
        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
            log::warn!("Client lagged by {skipped} messages");
            true
        }
        Err(_) => false,
    }
}

async fn handle_socket(mut socket: WebSocket, state: Arc<ServerState>) {
    log::info!("Client connected");

    let init_payload = init_payload(&state).await;
    if socket
        .send(ax_ws::Message::Text(init_payload.into()))
        .await
        .is_err()
    {
        return;
    }

    let mut rx = subscribe_and_refresh(&state).await;
    loop {
        tokio::select! {
            Some(msg) = socket.recv() => {
                if !handle_inbound_msg(msg, &mut socket, &state).await {
                    break;
                }
            }
            res = rx.recv() => {
                if !handle_broadcast_msg(res, &mut socket).await {
                    break;
                }
            }
        }
    }
}

/// One inbound `/ws` frame, tagged by its `type` field.
///
/// A frame that matches no variant is dropped: the client asked for something
/// this server does not serve, and guessing a reply would hide the mistake.
#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
pub(crate) enum WsRequest {
    #[serde(rename = "VIEW_REQUEST")]
    View(ViewRequest),
    #[serde(rename = "SHELF_REQUEST")]
    Shelf(ShelfRequest),
    #[serde(rename = "GROUP_REQUEST")]
    Group(GroupRequest),
}

/// The wire's `reverse` flag, read once into the sort type the engine takes.
#[derive(Debug, Default, Deserialize)]
#[serde(transparent)]
pub(crate) struct SortDirection(bool);

impl SortDirection {
    pub(crate) const fn order(&self) -> SortOrder {
        if self.0 {
            SortOrder::Reverse
        } else {
            SortOrder::Forward
        }
    }
}

/// The library view a client asks for.
#[derive(Debug, Deserialize)]
pub(crate) struct ViewRequest {
    pub(crate) media_type: Option<String>,
    pub(crate) library: Option<String>,
    pub(crate) library_filter: Option<String>,
    pub(crate) sort: Option<String>,
    #[serde(default)]
    pub(crate) reverse: SortDirection,
    filter: Option<Filter>,
}

impl ViewRequest {
    /// The grouper key and value the view filters on.
    ///
    /// A filter with only one half counts as absent: a key with no value would
    /// match nothing and hide the client's mistake.
    pub(crate) fn grouper_filter(&self) -> Option<(&str, &str)> {
        let filter = self.filter.as_ref()?;

        match (filter.key.as_deref(), filter.val.as_deref()) {
            (Some(key), Some(value)) => Some((key, value)),
            _ => None,
        }
    }
}

/// The one grouper value a view filters on.
#[derive(Debug, Deserialize)]
struct Filter {
    key: Option<String>,
    val: Option<String>,
}

/// The shelf a client asks for.
#[derive(Debug, Deserialize)]
pub(crate) struct ShelfRequest {
    pub(crate) media_type: Option<String>,
    pub(crate) shelf: Option<String>,
    pub(crate) order: Option<String>,
    #[serde(default)]
    pub(crate) reverse: SortDirection,
}

/// The sidebar grouping a client asks for.
#[derive(Debug, Deserialize)]
pub(crate) struct GroupRequest {
    pub(crate) media_type: Option<String>,
    pub(crate) library: Option<String>,
    pub(crate) library_filter: Option<String>,
    pub(crate) key: Option<String>,
}
