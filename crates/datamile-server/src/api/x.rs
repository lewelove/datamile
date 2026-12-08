//! `POST /api/x`: resolve action targets against the in-memory index, then
//! either run the action here or hand the locks and coordinates to a CLI.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use datamile_domain::{ActionInput, ActionTargets};
use datamile_lock::TargetKey;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::state::{ActionTargetError, ServerState};

const UPDATE_HINT: &str = "run 'datamile update'";

/// The body of `POST /api/x`: which action to run, on which targets, and
/// whether this process runs it or only resolves it.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct XRequest {
    pub name: String,
    #[serde(default)]
    pub targets: Vec<TargetKey>,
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
    headers: HeaderMap,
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

    if !request.execute && is_browser(&headers) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "execute=false is restricted to CLI callers",
        );
    }

    let resolved = resolve_in_background(&state, request.targets.clone()).await;
    let resolved = match resolved {
        Ok(targets) => targets,
        Err(error) => return target_error_response(error),
    };

    if !request.execute {
        return Json(resolved).into_response();
    }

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

/// Resolves every target on a blocking thread.
///
/// The entity index is behind a blocking lock and reading `raw_json` can parse
/// a lock, so the whole batch runs on one blocking thread. No lock is held
/// across an await.
async fn resolve_in_background(
    state: &Arc<ServerState>,
    targets: Vec<TargetKey>,
) -> Result<ActionTargets, ActionTargetError> {
    let state = Arc::clone(state);

    tokio::task::spawn_blocking(move || state.resolve_action_targets(&targets))
        .await
        .map_err(|error| ActionTargetError::Task(error.to_string()))?
}

fn target_error_response(error: ActionTargetError) -> Response {
    match error {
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
        ActionTargetError::InvalidPath(message) => {
            error_response(StatusCode::BAD_REQUEST, &message)
        }
        ActionTargetError::Task(message) => error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("target resolution failed: {message}"),
        ),
    }
}

/// A non-JSON body is `415`; anything else the extractor rejects is `422`.
const fn json_error_status(rejection: &JsonRejection) -> StatusCode {
    if matches!(rejection, JsonRejection::MissingJsonContentType(_)) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE;
    }

    StatusCode::UNPROCESSABLE_ENTITY
}

/// A browser always sends `Origin` or `Sec-Fetch-Site`; `datamile x` sends
/// neither.
fn is_browser(headers: &HeaderMap) -> bool {
    headers.contains_key(header::ORIGIN) || headers.contains_key("sec-fetch-site")
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
