use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use datamile_lock::LockFile;
use serde::Deserialize;
use serde_json::json;

use crate::EntityKey;
use crate::state::ServerState;

#[derive(Deserialize)]
pub(crate) struct DepthQuery {
    pub depth: Option<usize>,
}

#[derive(Deserialize)]
pub(crate) struct ListQuery {
    pub q: Option<String>,
}

pub(crate) async fn list_types(State(state): State<Arc<ServerState>>) -> Response {
    let types: BTreeMap<String, usize> = {
        let logic = state.logic.read().await;
        logic.media_types().into_iter().collect()
    };

    Json(json!({ "types": types })).into_response()
}

pub(crate) async fn list_media(
    Path(media_type): Path<String>,
    Query(query): Query<ListQuery>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let logic = state.logic.read().await;

    let ids = logic.find_ids(&media_type, query.q.as_deref().unwrap_or(""));

    let items: Vec<serde_json::Value> = ids
        .into_iter()
        .filter_map(|id| logic.entity_record(&media_type, &id))
        .map(|record| {
            json!({
                "type": record.media_type,
                "id": record.id,
                "path": record.path,
            })
        })
        .collect();

    drop(logic);
    Json(items).into_response()
}

pub(crate) async fn media_by_id(
    Path((media_type, id)): Path<(String, String)>,
    Query(query): Query<DepthQuery>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let raw = {
        let logic = state.logic.read().await;
        logic.entity_json(&media_type, &id)
    };

    let Some(raw) = raw else {
        return StatusCode::NOT_FOUND.into_response();
    };

    // The stored lock is already the exact response body, so the common fetch
    // parses nothing.
    let Some(depth) = query.depth else {
        return json_body(raw.to_string());
    };

    let Ok(lock) = LockFile::from_json_str(&media_type, &raw) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Ok(body) = lock.truncated(depth).to_json_pretty() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };

    json_body(body)
}

/// A raw JSON body, already serialized by the lock that owns the shape.
fn json_body(body: String) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

pub(crate) async fn update_media(
    Path((media_type, id)): Path<(String, String)>,
    State(state): State<Arc<ServerState>>,
) -> Response {
    let key = {
        let logic = state.logic.read().await;
        logic
            .entity_record(&media_type, &id)
            .map(|record| EntityKey {
                media_type: record.media_type.clone(),
                dir: record.path.clone(),
            })
    };

    let Some(key) = key else {
        return StatusCode::NOT_FOUND.into_response();
    };

    state.spawn_update(datamile_media::force_entity_request(key), Vec::new());

    Json(json!({"status": "ok"})).into_response()
}
