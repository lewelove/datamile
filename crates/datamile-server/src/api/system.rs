use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::state::ServerState;

/// `GET /api/init`: the one client bootstrap snapshot.
pub(crate) async fn init(State(state): State<Arc<ServerState>>) -> Response {
    let revision = state.revision();
    let payload = state.snapshot_payload(None, revision).await;
    Json(payload).into_response()
}

/// `POST /api/reload`: reload the configuration and Logic manifest on demand.
pub(crate) async fn trigger_reload(State(state): State<Arc<ServerState>>) -> Response {
    match crate::reload::reload_config(&state).await {
        Ok(()) => Json(json!({"status": "ok"})).into_response(),
        Err(error) => {
            log::error!("Config reload failed: {error:?}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": error.to_string()})),
            )
                .into_response()
        }
    }
}

pub(crate) async fn trigger_reset(State(state): State<Arc<ServerState>>) -> Response {
    log::info!("Rebuilding library database...");
    let start_time = std::time::Instant::now();

    let state_for_scan = Arc::clone(&state);
    let scanned =
        tokio::task::spawn_blocking(move || state_for_scan.rebuild_index()).await;

    let (count, _manifest) = match scanned {
        Ok(Ok(rescan)) => (rescan.count, rescan.manifest),
        Ok(Err(e)) => {
            log::error!("Failed to rescan the library: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
                .into_response();
        }
        Err(e) => {
            log::error!("Rescan task failed: {e}");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": e.to_string()})),
            )
                .into_response();
        }
    };

    let elapsed = start_time.elapsed().as_millis();
    log::info!("Updated {count} media items.");
    log::info!("Rebuilt Logic Engine in {elapsed}ms.");

    state.broadcast_config_update().await;

    Json(json!({"status": "ok"})).into_response()
}
