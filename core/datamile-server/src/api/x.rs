use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use datamile_lock::{LockFile, lock_path};
use datamile_logic::LogicEngine;
use datamile_lua_domain::{ActionCtx, ActionEntry, ActionPresentation};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::state::ServerState;

const UPDATE_HINT: &str = "run 'datamile update'";

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct XRequest {
    pub name: String,
    #[serde(default)]
    pub dirs: Vec<String>,
    #[serde(default)]
    pub media: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default = "default_true")]
    pub execute: bool,
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize)]
pub(crate) struct XRun {
    pub media: Option<String>,
    pub dir: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl XRun {
    /// A run with no target: `lock` and `media` stay absent. It serves a request
    /// with no dirs and a generic action whose dir holds no indexed entity.
    const fn targetless() -> Self {
        Self {
            media: None,
            dir: None,
            lock: None,
            error: None,
        }
    }

    fn target(dir: PathBuf, media: String) -> Self {
        Self {
            dir: Some(dir),
            media: Some(media),
            ..Self::targetless()
        }
    }

    const fn failed(dir: Option<PathBuf>, media: Option<String>, error: String) -> Self {
        Self {
            dir,
            media,
            lock: None,
            error: Some(error),
        }
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct XResponse {
    pub runs: Vec<XRun>,
}

/// `POST /api/x`: resolve the requested targets against the daemon's index and
/// either run the action here (`execute: true`) or hand the resolved locks back
/// to the CLI (`execute: false`).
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

    let name = request.name.replace('-', "_");
    let (action, media_types) = {
        let config = state.config.read().await;
        (
            config.actions.get(&name).cloned(),
            config.media_types.clone(),
        )
    };

    let Some(action) = action else {
        return error_response(
            StatusCode::NOT_FOUND,
            &format!("Action '{name}' is not registered."),
        );
    };

    if !request.execute && is_browser(&headers) {
        return error_response(
            StatusCode::BAD_REQUEST,
            "execute=false is restricted to CLI callers",
        );
    }

    if let Some(unknown) = &request.media
        && !media_types.contains(unknown)
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            &format!("Media type '{unknown}' is not registered."),
        );
    }

    // A scoped action is a hard guard: an explicit media type outside its
    // declared scope fails the whole request before any target resolves.
    if let Some(scope) = &action.media
        && let Some(media_type) = &request.media
        && !scope.contains_key(media_type)
    {
        let allowed = scope_label(scope);

        return error_response(
            StatusCode::BAD_REQUEST,
            &format!(
                "Action '{name}' is scoped to {allowed}; media type '{media_type}' is outside its scope."
            ),
        );
    }

    if let Some(raw) = request
        .dirs
        .iter()
        .find(|dir| !Path::new(dir).is_absolute())
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            &format!(
                "'{raw}' is not an absolute path; expand '~' and '.' before sending."
            ),
        );
    }

    let mut runs = if request.dirs.is_empty() {
        if request.media.is_some() {
            return error_response(StatusCode::BAD_REQUEST, "media requires dirs");
        }
        if action.media.is_some() {
            return error_response(
                StatusCode::BAD_REQUEST,
                &format!("Action '{name}' is scoped to a media type; pass dirs."),
            );
        }

        vec![XRun::targetless()]
    } else {
        resolve_in_background(&state, &action, &request).await
    };

    if request.execute {
        execute_runs(&state, &name, &request.options, &mut runs).await;
    }

    Json(XResponse { runs }).into_response()
}

/// Resolves every requested dir and reads its lock off the executor.
///
/// Canonicalizing a dir and reading a lock both hit the filesystem, and the
/// entity index is behind a blocking lock, so the whole step runs on a blocking
/// thread. No lock is held across an await.
async fn resolve_in_background(
    state: &Arc<ServerState>,
    action: &ActionEntry,
    request: &XRequest,
) -> Vec<XRun> {
    let logic = Arc::clone(&state.logic);
    let action = action.clone();
    let request = request.clone();

    let resolved = tokio::task::spawn_blocking(move || {
        let mut runs = {
            let logic = logic.blocking_read();
            resolve_targets(&logic, &action, &request)
        };

        for run in &mut runs {
            attach_lock(run);
        }

        runs
    })
    .await;

    match resolved {
        Ok(runs) => runs,
        Err(e) => vec![XRun::failed(
            None,
            None,
            format!("target resolution failed: {e}"),
        )],
    }
}

/// A non-JSON body is `415`; anything else the extractor rejects is `422`.
const fn json_error_status(rejection: &JsonRejection) -> StatusCode {
    if matches!(rejection, JsonRejection::MissingJsonContentType(_)) {
        return StatusCode::UNSUPPORTED_MEDIA_TYPE;
    }

    StatusCode::UNPROCESSABLE_ENTITY
}

/// Resolve every requested dir in argument order, against the one explicit
/// media type or else the media type the action leaves to the resolver. A
/// failing dir becomes a run with an `error` and does not stop the rest.
fn resolve_targets(
    logic: &LogicEngine,
    action: &ActionEntry,
    request: &XRequest,
) -> Vec<XRun> {
    let mut runs = Vec::new();

    for raw in &request.dirs {
        let Ok(dir) = std::fs::canonicalize(raw) else {
            runs.push(dir_error(raw, request.media.as_deref()));
            continue;
        };

        match &request.media {
            Some(media_type) => runs.push(entity_run(logic, &dir, media_type)),
            None => runs.push(resolve_default_media(logic, action, &dir)),
        }
    }

    runs
}

/// One missing directory yields one error, carrying the requested media type
/// when there is one.
fn dir_error(raw: &str, media: Option<&str>) -> XRun {
    XRun::failed(
        Some(PathBuf::from(raw)),
        media.map(str::to_owned),
        format!("target directory '{raw}' does not exist; {UPDATE_HINT}"),
    )
}

/// Resolves the media type a request leaves to the resolver. One indexed type
/// wins, several are ambiguous, and a generic action falls back to a targetless
/// run when the dir holds none.
fn resolve_default_media(logic: &LogicEngine, action: &ActionEntry, dir: &Path) -> XRun {
    let indexed = indexed_types(logic, dir);

    let Some(declared) = &action.media else {
        return match indexed.as_slice() {
            [] => XRun::targetless(),
            [only] => entity_run(logic, dir, only),
            _ => ambiguous(dir, &indexed),
        };
    };

    let matches: Vec<String> = indexed
        .iter()
        .filter(|media_type| declared.contains_key(*media_type))
        .cloned()
        .collect();

    match matches.as_slice() {
        [] if indexed.is_empty() => no_indexed(dir),
        // An indexed type outside the scope is a mismatch, not an ambiguity: no
        // `--media` can fix it, so name what the action allows instead.
        [] => no_matching(dir, &indexed, &scope_label(declared)),
        [only] => entity_run(logic, dir, only),
        _ => ambiguous(dir, &matches),
    }
}

/// The media types an action allows, as one list for human-readable messages.
fn scope_label(scope: &BTreeMap<String, ActionPresentation>) -> String {
    scope.keys().cloned().collect::<Vec<_>>().join(", ")
}

fn indexed_types(logic: &LogicEngine, dir: &Path) -> Vec<String> {
    logic
        .media_types()
        .into_iter()
        .filter(|(media_type, _)| logic.entity_id_by_path(media_type, dir).is_some())
        .map(|(media_type, _)| media_type)
        .collect()
}

fn entity_run(logic: &LogicEngine, dir: &Path, media_type: &str) -> XRun {
    if logic.entity_id_by_path(media_type, dir).is_some() {
        return XRun::target(dir.to_path_buf(), media_type.to_string());
    }

    XRun::failed(
        Some(dir.to_path_buf()),
        Some(media_type.to_string()),
        format!(
            "entity ('{media_type}', '{}') is not in the entity index; {UPDATE_HINT}",
            dir.display()
        ),
    )
}

fn no_indexed(dir: &Path) -> XRun {
    XRun::failed(
        Some(dir.to_path_buf()),
        None,
        format!("no indexed entity in '{}'; {UPDATE_HINT}", dir.display()),
    )
}

fn ambiguous(dir: &Path, types: &[String]) -> XRun {
    XRun::failed(
        Some(dir.to_path_buf()),
        None,
        format!(
            "ambiguous target at '{}' ({}); pass --media",
            dir.display(),
            types.join(", ")
        ),
    )
}

fn no_matching(dir: &Path, indexed: &[String], allowed: &str) -> XRun {
    XRun::failed(
        Some(dir.to_path_buf()),
        None,
        format!(
            "no matching entity at '{}' (indexed: {}; action allows: {allowed})",
            dir.display(),
            indexed.join(", ")
        ),
    )
}

/// Reads `<dir>/<media>.lock.json` into the run. A missing or broken lock is a
/// run error, so the caller sees one failing target instead of a failed request.
fn attach_lock(run: &mut XRun) {
    if run.error.is_some() {
        return;
    }

    let (Some(dir), Some(media_type)) = (&run.dir, &run.media) else {
        return;
    };
    let path = lock_path(dir, media_type);

    let resolved =
        LockFile::read(dir, media_type).and_then(|lock| Ok(serde_json::to_value(&lock)?));

    match resolved {
        Ok(lock) => run.lock = Some(lock),
        Err(_) => {
            run.error = Some(format!(
                "lock file '{}' is missing or invalid; {UPDATE_HINT}",
                path.display()
            ));
        }
    }
}

async fn execute_runs(
    state: &Arc<ServerState>,
    name: &str,
    options: &[String],
    runs: &mut [XRun],
) {
    for run in runs {
        if run.error.is_some() {
            continue;
        }

        let ctx = ActionCtx {
            // `execute: true` omits the lock from the response.
            lock: run.lock.take(),
            media: run.media.clone(),
            options: options.to_vec(),
            isatty: false,
        };

        if let Err(error) = execute(state, name, &ctx).await {
            log::error!("Action '{name}' failed: {error}");
            run.error = Some(error.to_string());
        }
    }
}

async fn execute(
    state: &Arc<ServerState>,
    name: &str,
    ctx: &ActionCtx,
) -> anyhow::Result<()> {
    let media = Arc::clone(&state.media);
    let name = name.to_string();
    let ctx = ctx.clone();

    tokio::task::spawn_blocking(move || media.execute_action(&name, &ctx))
        .await
        .context("action task panicked")?
}

/// A browser always sends `Origin` or `Sec-Fetch-Site`; `datamile x` sends
/// neither.
fn is_browser(headers: &HeaderMap) -> bool {
    headers.contains_key(header::ORIGIN) || headers.contains_key("sec-fetch-site")
}

fn error_response(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
