//! The `/ws` socket: it sends `INIT` and the broadcast frames.

use std::sync::Arc;

use ax_ws::WebSocket;
use axum::extract::{State, WebSocketUpgrade, ws as ax_ws};
use axum::response::Response;
use datamile_mpd::MpdCommand;
use serde_json::json;
use tokio::sync::broadcast;

use crate::state::{ServerState, logic_payload, presets_payload};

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

    json!({
        "type": "INIT",
        "media": init.media,
        "logic": logic,
        "presets": presets,
        "actions": init.actions,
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

fn handle_inbound_msg(msg: &Result<ax_ws::Message, axum::Error>) -> bool {
    // The socket serves broadcasts only, so an inbound text frame has no reply.
    match msg {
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

    // Subscribe before sending INIT, so a client that has read INIT receives
    // every later broadcast.
    let mut rx = subscribe_and_refresh(&state).await;

    let init_payload = init_payload(&state).await;
    if socket
        .send(ax_ws::Message::Text(init_payload.into()))
        .await
        .is_err()
    {
        return;
    }

    loop {
        tokio::select! {
            Some(msg) = socket.recv() => {
                if !handle_inbound_msg(&msg) {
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
