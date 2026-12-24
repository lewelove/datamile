use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::state::ServerState;

pub(crate) async fn update_media(
    Path((media_type, id)): Path<(String, String)>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let key = state.entity_key(&media_type, &id).await;

    let Some(key) = key else {
        return StatusCode::NOT_FOUND.into_response();
    };

    state.spawn_update(crate::update::force_entity_request(key), Vec::new());

    Json(json!({"status": "ok"})).into_response()
}
