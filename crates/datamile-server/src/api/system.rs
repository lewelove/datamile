use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::state::ServerState;
use crate::{Identity, UpdateRequest, VERSION};

/// `POST /api/update`: one serialized event per line, consumed only by the CLI.
pub(crate) async fn trigger_update(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<UpdateRequest>,
) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(100);

    state.spawn_update(payload, vec![tx.clone()]);
    // The background task owns the only other sender; dropping ours ends the
    // stream when the pass is over.
    drop(tx);

    let stream = futures::stream::unfold(rx, |mut rx| async move {
        let msg = rx.recv().await?;
        Some((Ok::<_, std::convert::Infallible>(format!("{msg}\n")), rx))
    });

    Response::builder()
        .header(
            axum::http::header::CONTENT_TYPE,
            "application/x-ndjson; charset=utf-8",
        )
        .body(axum::body::Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// `GET /api/init`: the one client bootstrap snapshot.
pub(crate) async fn init(State(state): State<Arc<ServerState>>) -> Response {
    let revision = state.revision();
    Json(state.snapshot_payload(None, revision).await).into_response()
}

/// `GET /api/identity`: what a CLI compares before it delegates anything.
pub(crate) async fn identity(State(state): State<Arc<ServerState>>) -> Response {
    // Already canonical: the config load resolved it once, so this handler does
    // no filesystem work.
    let config = state.config_snapshot().await;
    let config_path = config.state.config_path.clone();
    let reload_error = state.reload_error().await;

    Json(Identity {
        config_path: config_path.to_string_lossy().into_owned(),
        version: VERSION.to_string(),
        reload_error,
    })
    .into_response()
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

pub(crate) async fn update_state(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let Some(payload) = payload.as_object() else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "state must be a JSON object"})),
        )
            .into_response();
    };

    match state.save_ui_state(payload).await {
        Ok(()) => Json(json!({"status": "saved"})).into_response(),
        Err(error) => {
            log::error!("Failed to save the UI state: {error}");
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
