//! `POST /api/x`: resolve action targets against the in-memory index and run
//! the action in the daemon's Lua VM.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use datamile_domain::{ActionInput, ActionTarget};
use serde::Deserialize;
use serde_json::json;

use super::{JsonStatus, error_response, json_body};
use crate::state::{ActionTargetError, ResolvedActionChunks, ServerState};

/// The body of `POST /api/x`: which action to run, on which targets.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct XRequest {
    pub name: String,
    #[serde(default)]
    pub targets: Vec<ActionTarget>,
    /// `null` and an omitted field both mean no options.
    #[serde(default)]
    pub options: Option<Vec<String>>,
}

/// `POST /api/x`: resolve every target against the daemon's in-memory index and
/// run the action here.
pub(crate) async fn run(
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<XRequest>, JsonRejection>,
) -> Response {
    let request = match json_body(payload, JsonStatus::ActionRoute) {
        Ok(request) => request,
        Err(response) => return response,
    };

    let _commit = state.commit_read().await;
    let resolved =
        match resolve_in_background(&state, &request.name, &request.targets).await {
            Ok(resolved) => resolved,
            Err(error) => return target_error_response(&error),
        };

    let input = ActionInput {
        locks: resolved.locks,
        targets: resolved.targets,
        options: request.options.unwrap_or_default(),
        isatty: false,
    };

    let state_for_action = Arc::clone(&state);
    let name = request.name;
    let action = name.clone();
    let result = tokio::task::spawn_blocking(move || {
        state_for_action.actor.execute_action(&action, input)
    })
    .await;

    match result {
        Ok(Ok(())) => Json(json!({ "status": "ok" })).into_response(),
        Ok(Err(error)) => {
            log::error!("Action '{name}' failed: {error:#}");
            error_response(StatusCode::INTERNAL_SERVER_ERROR, &format!("{error:#}"))
        }
        Err(error) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("action task failed: {error}"),
        ),
    }
}

/// Resolves targets on a blocking thread.
///
/// The entity index is behind a blocking lock and reading `raw_json` can parse
/// a lock, so the whole batch runs on one blocking thread. No lock is held
/// across an await.
async fn resolve_in_background(
    state: &Arc<ServerState>,
    name: &str,
    targets: &[ActionTarget],
) -> Result<ResolvedActionChunks, ActionTargetError> {
    let state = Arc::clone(state);
    let name = name.to_string();
    let targets = targets.to_vec();

    tokio::task::spawn_blocking(move || state.resolve_named_execution(&name, &targets))
        .await
        .map_err(|error| ActionTargetError::Task(error.to_string()))?
}

/// Maps one resolution failure to the route's status and JSON error text.
fn target_error_response(error: &ActionTargetError) -> Response {
    let status = match &error {
        ActionTargetError::UnknownAction(_) | ActionTargetError::MissingEntity { .. } => {
            StatusCode::NOT_FOUND
        }
        ActionTargetError::InvalidTarget(_) | ActionTargetError::UnknownMedia(_) => {
            StatusCode::BAD_REQUEST
        }
        ActionTargetError::CorruptLock { .. } | ActionTargetError::Task(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };

    error_response(status, &error.message())
}
