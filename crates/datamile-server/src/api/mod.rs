pub(crate) mod images;
pub(crate) mod media;
pub(crate) mod system;
pub(crate) mod view;
pub(crate) mod websocket;
pub(crate) mod x;

use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::state::ServerState;

/// The JSON error body every API route shares.
pub(crate) fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub(crate) fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/ws", get(websocket::ws_handler))
        .route("/api/init", get(system::init))
        .route(
            "/api/media/{media_type}/update/{*id}",
            post(media::update_media),
        )
        .route("/api/x", post(x::run))
        .route("/api/view", post(view::view))
        // `get` answers `HEAD` too, and the handler keeps the bytes off the
        // wire for it.
        .route("/api/images/{file}", get(images::image))
        .route("/api/state", post(system::update_state))
        .route("/api/update", post(system::trigger_update))
        .route("/api/identity", get(system::identity))
        .route("/api/reload", post(system::trigger_reload))
        .route("/api/reset", post(system::trigger_reset))
        .with_state(state)
}
