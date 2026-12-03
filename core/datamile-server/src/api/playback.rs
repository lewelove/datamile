use std::collections::HashMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::response::{IntoResponse, Response};
use datamile_mpd::MpdCommand;
use serde_json::json;

use crate::state::ServerState;

/// A `start`/`count` window over one entity's playable URIs.
#[derive(Debug, Clone, Copy, Default)]
struct PlaybackSlice {
    start: Option<usize>,
    count: Option<usize>,
}

impl PlaybackSlice {
    fn apply<'a>(&self, uris: &'a [String]) -> &'a [String] {
        let start = self.start.unwrap_or(0).min(uris.len());
        let end = self.count.map_or(uris.len(), |count| {
            start.saturating_add(count).min(uris.len())
        });
        &uris[start..end]
    }
}

fn parse_usize(params: &HashMap<String, String>, key: &str) -> Option<usize> {
    params.get(key).and_then(|value| value.parse().ok())
}

/// The slice of playable URIs one entity owns, taken from the entity index.
fn playback_uris(
    logic: &datamile_logic::LogicEngine,
    media_type: &str,
    id: &str,
    slice: PlaybackSlice,
) -> Vec<String> {
    let Some(record) = logic.entity_record(media_type, id) else {
        return Vec::new();
    };

    slice.apply(&record.playable_uris).to_vec()
}

async fn send_play(state: &Arc<ServerState>, command: MpdCommand) -> Response {
    state.mpd_engine.send(command).await;
    Json(json!({"status": "ok"})).into_response()
}

#[allow(
    clippy::implicit_hasher,
    reason = "axum's Query extractor hands back the default hasher"
)]
pub(crate) async fn play_media(
    Path((media_type, id)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let slice = PlaybackSlice {
        start: parse_usize(&params, "start"),
        count: parse_usize(&params, "count"),
    };
    let offset = parse_usize(&params, "offset").unwrap_or(0);

    let tracks = {
        let logic = state.logic.read().await;
        playback_uris(&logic, &media_type, &id, slice)
    };

    send_play(&state, MpdCommand::Play { tracks, offset }).await
}

#[allow(
    clippy::implicit_hasher,
    reason = "axum's Query extractor hands back the default hasher"
)]
pub(crate) async fn queue_media(
    Path((media_type, id)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let slice = PlaybackSlice {
        start: parse_usize(&params, "start"),
        count: parse_usize(&params, "count"),
    };

    let tracks = {
        let logic = state.logic.read().await;
        playback_uris(&logic, &media_type, &id, slice)
    };

    send_play(&state, MpdCommand::Queue { tracks }).await
}

/// The file MPD is playing right now, so CLI callers need no MPD client.
pub(crate) async fn current_playback(State(state): State<Arc<ServerState>>) -> Response {
    let file = state.now_playing.read().await.clone();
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
