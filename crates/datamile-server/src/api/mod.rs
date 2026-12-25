pub(crate) mod images;
pub(crate) mod system;
pub(crate) mod view;
pub(crate) mod websocket;
pub(crate) mod x;

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::state::ServerState;

/// The JSON error body every API route shares.
pub(crate) fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// How one route maps JSON body rejections to status codes.
#[derive(Clone, Copy)]
pub(crate) enum JsonStatus {
    /// Every JSON rejection is 400, as `/api/view` documents.
    BadRequest,
    /// Missing content type is 415, a data error is 400, and other JSON errors
    /// are 422, as `/api/x` documents.
    ActionRoute,
    /// The standard JSON rejection status codes, as `/api/update` documents.
    Standard,
}

impl JsonStatus {
    fn status(self, rejection: &JsonRejection) -> StatusCode {
        match self {
            Self::BadRequest => StatusCode::BAD_REQUEST,
            Self::ActionRoute => match rejection {
                JsonRejection::MissingJsonContentType(_) => {
                    StatusCode::UNSUPPORTED_MEDIA_TYPE
                }
                JsonRejection::JsonDataError(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::UNPROCESSABLE_ENTITY,
            },
            Self::Standard => rejection.status(),
        }
    }
}

/// Reads one typed JSON body with the route's rejection status rule.
pub(crate) fn json_body<T>(
    payload: Result<Json<T>, JsonRejection>,
    status: JsonStatus,
) -> Result<T, Response> {
    match payload {
        Ok(Json(value)) => Ok(value),
        Err(rejection) => Err(error_response(
            status.status(&rejection),
            &rejection.body_text(),
        )),
    }
}

pub(crate) fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/ws", get(websocket::ws_handler))
        .route("/api/init", get(system::init))
        .route("/api/x", post(x::run))
        .route("/api/view", post(view::view))
        // `get` answers `HEAD` too, and the handler keeps the bytes off the
        // wire for it.
        .route("/api/images/{file}", get(images::image))
        .route("/api/update", post(system::trigger_update))
        .route("/api/identity", get(system::identity))
        .route("/api/reload", post(system::trigger_reload))
        .route("/api/reset", post(system::trigger_reset))
        .with_state(state)
}
