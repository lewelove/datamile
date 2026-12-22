use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use datamile_mpd::MpdCommand;
use serde::Deserialize;
use serde_json::json;

use crate::state::ServerState;

/// The slice and offset a playback request may carry.
///
/// A value that is not a number fails the request with `400` before the
/// handler runs, so a client that asks for a track window never gets the whole
/// album by accident.
#[derive(Deserialize)]
pub(crate) struct PlaybackQuery {
    start: Option<usize>,
    count: Option<usize>,
    offset: Option<usize>,
}

impl PlaybackQuery {
    /// The `start`/`count` window, clamped to the list that exists.
    fn slice<'a>(&self, uris: &'a [String]) -> &'a [String] {
        let start = self.start.unwrap_or(0).min(uris.len());
        let end = self.count.map_or(uris.len(), |count| {
            start.saturating_add(count).min(uris.len())
        });
        &uris[start..end]
    }
}

async fn send_play(state: &Arc<ServerState>, command: MpdCommand) -> Response {
    state.mpd.send(command).await;
    Json(json!({"status": "ok"})).into_response()
}

fn internal_error(error: &anyhow::Error) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error": format!("{error:#}")})),
    )
        .into_response()
}

pub(crate) async fn play_media(
    Path((media_type, id)): Path<(String, String)>,
    Query(query): Query<PlaybackQuery>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let uris = match state.playable_uris(&media_type, &id).await {
        Ok(uris) => uris,
        Err(error) => return internal_error(&error),
    };
    let tracks = query.slice(&uris).to_vec();
    let offset = query.offset.unwrap_or(0);

    send_play(&state, MpdCommand::Play { tracks, offset }).await
}

pub(crate) async fn queue_media(
    Path((media_type, id)): Path<(String, String)>,
    Query(query): Query<PlaybackQuery>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let uris = match state.playable_uris(&media_type, &id).await {
        Ok(uris) => uris,
        Err(error) => return internal_error(&error),
    };
    let tracks = query.slice(&uris).to_vec();

    send_play(&state, MpdCommand::Queue { tracks }).await
}

/// The file MPD is playing right now, so CLI callers need no MPD client.
pub(crate) async fn current_playback(State(state): State<Arc<ServerState>>) -> Response {
    let file = state.playing_file().await;
    Json(json!({ "file": file })).into_response()
}

pub(crate) async fn jump_to_index(
    Path(index): Path<usize>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    send_play(&state, MpdCommand::Jump { index }).await
}

pub(crate) async fn next_track(State(state): State<Arc<ServerState>>) -> Response {
    send_play(&state, MpdCommand::Next).await
}

pub(crate) async fn prev_track(State(state): State<Arc<ServerState>>) -> Response {
    send_play(&state, MpdCommand::Prev).await
}

pub(crate) async fn stop_playback(State(state): State<Arc<ServerState>>) -> Response {
    send_play(&state, MpdCommand::Stop).await
}

pub(crate) async fn clear_queue(State(state): State<Arc<ServerState>>) -> Response {
    send_play(&state, MpdCommand::Clear).await
}

pub(crate) async fn toggle_pause(State(state): State<Arc<ServerState>>) -> Response {
    send_play(&state, MpdCommand::TogglePause).await
}
