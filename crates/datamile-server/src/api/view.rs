//! `POST /api/view`: one query that returns the ordered targets, optional
//! projected trees, and optional split buckets in one response.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use datamile_logic::{ViewError, ViewRequest};

use super::{JsonStatus, error_response, json_body};
use crate::state::ServerState;

/// `POST /api/view`: evaluate one View against the in-memory index.
pub(crate) async fn view(
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<ViewRequest>, JsonRejection>,
) -> Response {
    let request = match json_body(payload, JsonStatus::BadRequest) {
        Ok(request) => request,
        Err(response) => return response,
    };

    let result = tokio::task::spawn_blocking(move || state.view_query(&request)).await;

    match result {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(error)) => view_error_response(&error),
        Err(error) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("view task panicked: {error}"),
        ),
    }
}

fn view_error_response(error: &ViewError) -> Response {
    let status = match error {
        ViewError::Invalid(_) => StatusCode::BAD_REQUEST,
        ViewError::CorruptLock { .. } => StatusCode::INTERNAL_SERVER_ERROR,
    };

    error_response(status, &error.to_string())
}
