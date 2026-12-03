use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use datamile_media::UpdateRequest;
use serde_json::json;

use crate::state::ServerState;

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

/// `GET /api/identity`: what a CLI compares before it delegates anything.
pub(crate) async fn identity(State(state): State<Arc<ServerState>>) -> Response {
    let config_path = state.config.read().await.config_path.clone();
    // Canonical on both sides, so the CLI's match rule cannot fail on a symlink.
    let config_path = config_path.canonicalize().unwrap_or(config_path);
    let reload_error = state.reload_error.read().await.clone();

    Json(json!({
        "config_path": config_path.to_string_lossy(),
        "version": crate::VERSION,
        "reload_error": reload_error,
    }))
    .into_response()
}

pub(crate) async fn update_state(
    State(state): State<Arc<ServerState>>,
    Json(payload): Json<serde_json::Value>,
) -> Response {
    let content = {
        let mut ui = state.ui_state.write().await;
        if let Some(obj) = payload.as_object()
            && let Some(ui_obj) = ui.as_object_mut()
        {
            for (k, v) in obj {
                ui_obj.insert(k.clone(), v.clone());
            }
        }
        serde_json::to_string_pretty(&*ui).ok()
    };

    if let Some(data) = content {
        let state_file = {
            let guard = state.config.read().await;
            guard.state_root.join("state.json")
        };
        let _ = tokio::fs::write(state_file, data).await;
    }

    Json(json!({"status": "saved"})).into_response()
}

pub(crate) async fn trigger_reset(State(state): State<Arc<ServerState>>) -> Response {
    log::info!("Rebuilding library database...");
    let start_time = std::time::Instant::now();

    let logic_arc = Arc::clone(&state.logic);
    let media = Arc::clone(&state.media);

    let scanned = tokio::task::spawn_blocking(
        move || -> anyhow::Result<(usize, datamile_lua_domain::LogicManifest)> {
            let mut logic = logic_arc.blocking_write();
            media.scan_library(&mut logic)?;
            Ok((logic.entity_count(), logic.manifest.clone()))
        },
    )
    .await;

    let (count, manifest) = match scanned {
        Ok(Ok(pair)) => pair,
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

    let actions = state.config.read().await.actions.clone();
    let _ = state.tx.send(
        json!({
            "type": "LOGIC_UPDATE",
            "manifest": manifest,
            "actions": actions
        })
        .to_string(),
    );

    Json(json!({"status": "ok"})).into_response()
}
