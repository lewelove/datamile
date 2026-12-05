use std::sync::Arc;

use ax_ws::WebSocket;
use axum::extract::{State, WebSocketUpgrade, ws as ax_ws};
use axum::response::Response;
use datamile_logic::SortOrder;
use datamile_mpd::MpdCommand;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::{GroupQuery, ServerState, ShelfQuery, ViewQuery};

/// The library a request falls back to when it names none.
const DEFAULT_LIBRARY: &str = "library";
/// The sort key a view falls back to when it names none.
const DEFAULT_SORT: &str = "default";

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
    pub(crate) filter: Option<Filter>,
}

impl ViewRequest {
    fn library(&self) -> &str {
        self.library.as_deref().unwrap_or(DEFAULT_LIBRARY)
    }
}

/// The one grouper value a view filters on.
#[derive(Debug, Deserialize)]
pub(crate) struct Filter {
    pub(crate) key: Option<String>,
    pub(crate) val: Option<String>,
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

impl GroupRequest {
    fn library(&self) -> &str {
        self.library.as_deref().unwrap_or(DEFAULT_LIBRARY)
    }
}

pub(crate) async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<ServerState>>,
) -> Response {
    ws.on_upgrade(|socket| handle_socket(socket, state))
}

pub(crate) async fn init_payload(state: &ServerState) -> String {
    let init = state.init_snapshot().await;

    json!({
        "type": "INIT",
        "media": init.media,
        "manifest": init.manifest,
        "actions": init.actions,
        "shelves": init.shelves,
        "ui_state": init.ui_state
    })
    .to_string()
}

async fn send_json(socket: &mut WebSocket, payload: Value) {
    let _ = socket
        .send(ax_ws::Message::Text(payload.to_string().into()))
        .await;
}

/// The response to one parsed client request.
pub(crate) async fn request_response(state: &ServerState, request: WsRequest) -> Value {
    match request {
        WsRequest::View(request) => view_response(state, &request).await,
        WsRequest::Shelf(request) => shelf_response(state, &request).await,
        WsRequest::Group(request) => group_response(state, &request).await,
    }
}

async fn view_response(state: &ServerState, request: &ViewRequest) -> Value {
    let filter =
        request
            .filter
            .as_ref()
            .and_then(|filter| match (&filter.key, &filter.val) {
                (Some(key), Some(value)) => Some((key.as_str(), value.as_str())),
                _ => None,
            });
    let data = state
        .view(ViewQuery {
            media_type: request.media_type.as_deref(),
            library: request.library(),
            library_filter: request.library_filter.as_deref(),
            sort: request.sort.as_deref().unwrap_or(DEFAULT_SORT),
            filter,
            direction: request.reverse.order(),
        })
        .await;

    json!({ "type": "VIEW_DATA", "media_type": data.media_type, "ids": data.ids })
}

async fn shelf_response(state: &ServerState, request: &ShelfRequest) -> Value {
    let data = state
        .shelf(ShelfQuery {
            media_type: request.media_type.as_deref(),
            shelf: request.shelf.as_deref().unwrap_or(""),
            order: request.order.as_deref(),
            direction: request.reverse.order(),
        })
        .await;

    json!({ "type": "SHELF_DATA", "media_type": data.media_type, "ids": data.ids })
}

async fn group_response(state: &ServerState, request: &GroupRequest) -> Value {
    let key = request.key.as_deref().unwrap_or("");
    let data = state
        .group(GroupQuery {
            media_type: request.media_type.as_deref(),
            library: request.library(),
            library_filter: request.library_filter.as_deref(),
            key,
        })
        .await;

    json!({
        "type": "GROUP_RESULT",
        "media_type": data.media_type,
        "key": key,
        "result": data.result
    })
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

    state.send_mpd(MpdCommand::Refresh).await;

    let mut rx = state.subscribe();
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
