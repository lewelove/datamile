use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};

use crate::state::ServerState;

/// `GET /api/init`: the one client bootstrap snapshot.
pub(crate) async fn init(State(state): State<Arc<ServerState>>) -> Response {
    let revision = state.revision();
    let payload = state.snapshot_payload(None, revision).await;
    Json(payload).into_response()
}
