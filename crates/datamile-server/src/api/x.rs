//! `POST /api/x`: resolve action targets against the in-memory index, then
//! either run the action here or hand the locks and coordinates to a CLI.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use datamile_domain::{ActionInput, ActionTarget, ActionTargets};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::error_response;
use crate::state::{ActionMode, ActionResolution, ActionTargetError, ServerState};

const UPDATE_HINT: &str = "run 'datamile update'";

/// The body of `POST /api/x`: which action to run, on which targets, and
/// whether this process runs it or only resolves it.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct XRequest {
    pub name: String,
    #[serde(default)]
    pub targets: Vec<ActionTarget>,
    /// `null` and an omitted field both mean no options.
    #[serde(default)]
    pub options: Option<Vec<String>>,
    #[serde(default = "default_true")]
    pub execute: bool,
}

const fn default_true() -> bool {
    true
}

/// The answer when `execute` is false: the locks and the coordinates a caller
/// needs to run the action in its own process.
pub type XResponse = ActionTargets;

/// `POST /api/x`: resolve every target against the daemon's in-memory index and
/// either run the action here (`execute: true`) or return the resolved locks
/// (`execute: false`).
pub(crate) async fn run(
    State(state): State<Arc<ServerState>>,
    payload: Result<Json<XRequest>, JsonRejection>,
) -> Response {
    let request = match payload {
        Ok(Json(request)) => request,
        Err(rejection) => {
            return error_response(json_error_status(&rejection), &rejection.body_text());
        }
    };

    let config = state.config_snapshot().await;
    let known = config.actions.contains_key(&request.name);
    drop(config);

    if !known {
        return error_response(
            StatusCode::NOT_FOUND,
            &format!("Action '{}' is not registered.", request.name),
        );
    }

    let mode = if request.execute {
        ActionMode::Execute
    } else {
        ActionMode::Delegate
    };
    let resolution = resolve_in_background(&state, &request.targets, mode).await;
    let resolution = match resolution {
        Ok(resolution) => resolution,
        Err(error) => return target_error_response(error),
    };

    let resolved = match resolution {
        ActionResolution::Delegated(targets) => return Json(targets).into_response(),
        ActionResolution::Executing(resolved) => resolved,
    };

    let input = ActionInput {
        locks: resolved.locks,
        targets: resolved.targets,
        options: request.options.unwrap_or_default(),
        isatty: false,
    };

    let state = Arc::clone(&state);
    let name = request.name;
    let action = name.clone();
    let result =
        tokio::task::spawn_blocking(move || state.actor.execute_action(&action, input))
            .await;

    match result {
        Ok(Ok(())) => Json(json!({ "status": "ok" })).into_response(),
        Ok(Err(error)) => {
            log::error!("Action '{name}' failed: {error:#}");
            error_response(StatusCode::INTERNAL_SERVER_ERROR, &format!("{error:#}"))
        }
        Err(error) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("action task panicked: {error}"),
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
    targets: &[ActionTarget],
    mode: ActionMode,
) -> Result<ActionResolution, ActionTargetError> {
    let state = Arc::clone(state);
    let targets = targets.to_vec();

    tokio::task::spawn_blocking(move || state.resolve_action(&targets, mode))
        .await
        .map_err(|error| ActionTargetError::Task(error.to_string()))?
}

fn target_error_response(error: ActionTargetError) -> Response {
    match error {
        ActionTargetError::InvalidTarget(message) => {
            error_response(StatusCode::BAD_REQUEST, &message)
        }
        ActionTargetError::UnknownMedia(media) => error_response(
            StatusCode::BAD_REQUEST,
            &format!("Media type '{media}' is not registered."),
        ),
        ActionTargetError::MissingEntity { media, id } => error_response(
            StatusCode::NOT_FOUND,
            &format!("Entity ('{media}', '{id}') is not indexed; {UPDATE_HINT}"),
        ),
        ActionTargetError::CorruptLock { media, id, message } => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("The stored lock for ('{media}', '{id}') is unreadable: {message}"),
        ),
        ActionTargetError::Task(message) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("target resolution failed: {message}"),
        ),
    }
}

/// A non-JSON body is `415`, a shape error in the JSON body is `400`, and a
/// broken JSON body is `422`.
const fn json_error_status(rejection: &JsonRejection) -> StatusCode {
    match rejection {
        JsonRejection::MissingJsonContentType(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
        JsonRejection::JsonDataError(_) => StatusCode::BAD_REQUEST,
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    }
}
