//! The private local control socket and its request protocol.
//!
//! One daemon serves `datamile` CLI commands over this Unix socket. The
//! protocol carries LF-terminated UTF-8 JSON object messages. This module owns
//! the socket lifecycle, the framing rules, and the configuration session.

use std::collections::VecDeque;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use datamile_domain::{
    ActionTarget, MPD_COMMAND_METHOD, MpdCall, MpdHost, ResolvedActionTarget,
    SessionObject, validate_jobs,
};
use datamile_lock::LockFile;
use serde::de::value::MapAccessDeserializer;
use serde::de::{DeserializeOwned, DeserializeSeed, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader, BufWriter,
};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::OwnedRwLockReadGuard;
use tokio::sync::mpsc::channel;
use tokio::task::JoinSet;

use crate::ShutdownSignal;
use crate::instance::{VERSION as SERVER_VERSION, create_state_dir};
use crate::state::{ActionTargetError, ServerState};
use crate::update::{PendingControlUpdate, submit_control_update};

/// The largest one control line may be, in bytes.
pub const MAX_CONTROL_LINE: usize = 1_048_576;

const SOCKET_MODE: u32 = 0o600;
const UPDATE_EVENT_QUEUE: usize = 100;

/// The method name of a session open request.
const OPEN_SESSION_METHOD: &str = "open_session";
/// The method name of an update request.
const UPDATE_METHOD: &str = "update";
/// The method name of an MPD session read request.
const MPD_SESSION_METHOD: &str = "mpd_session";
/// The method name of a target resolution request.
const RESOLVE_TARGETS_METHOD: &str = "resolve_targets";

/// The control socket path for the current user.
#[must_use]
pub fn socket_path() -> Option<PathBuf> {
    dirs::home_dir().map(|home| socket_path_under(&home))
}

/// The socket path for one home directory, shared with the server bootstrap.
pub(crate) fn socket_path_under(home: &Path) -> PathBuf {
    home.join(".local/state/datamile/control.sock")
}

/// One `open_session` request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenSessionRequest {
    #[serde(default = "open_session_method")]
    pub method: String,
    pub version: String,
}

fn open_session_method() -> String {
    OPEN_SESSION_METHOD.to_string()
}

impl OpenSessionRequest {
    #[must_use]
    pub fn new(version: &str) -> Self {
        Self {
            method: open_session_method(),
            version: version.to_string(),
        }
    }
}

/// One successful `open_session` answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenSessionResponse {
    pub ok: bool,
    pub config_path: String,
    pub config_digest: String,
}

/// One error answer. Its only keys are `ok` and `error`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorResponse {
    pub ok: bool,
    pub error: String,
}

/// One `mpd_session` request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MpdSessionRequest {
    #[serde(default = "mpd_session_method")]
    pub method: String,
}

fn mpd_session_method() -> String {
    MPD_SESSION_METHOD.to_string()
}

impl MpdSessionRequest {
    #[must_use]
    pub fn new() -> Self {
        Self {
            method: mpd_session_method(),
        }
    }
}

impl Default for MpdSessionRequest {
    fn default() -> Self {
        Self::new()
    }
}

/// One successful `mpd_session` answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MpdSessionResponse {
    pub ok: bool,
    pub mpd: SessionObject,
}

/// One successful `mpd_command` answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MpdCommandResponse {
    pub ok: bool,
}

/// One `resolve_targets` request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveTargetsRequest {
    #[serde(default = "resolve_targets_method")]
    pub method: String,
    pub name: String,
    pub targets: Vec<ActionTarget>,
}

fn resolve_targets_method() -> String {
    RESOLVE_TARGETS_METHOD.to_string()
}

impl ResolveTargetsRequest {
    #[must_use]
    pub fn new(name: &str, targets: Vec<ActionTarget>) -> Self {
        Self {
            method: resolve_targets_method(),
            name: name.to_string(),
            targets,
        }
    }
}

/// One successful `resolve_targets` answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolveTargetsResponse {
    pub ok: bool,
    pub locks: Vec<LockFile>,
    pub targets: Vec<ResolvedActionTarget>,
}

/// One `update` request sent on a fresh control connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlUpdateRequest {
    #[serde(default = "update_method")]
    pub method: String,
    pub version: String,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub jobs: Option<i64>,
    #[serde(default)]
    pub config_path: Option<PathBuf>,
}

fn update_method() -> String {
    UPDATE_METHOD.to_string()
}

/// The bound listener ready to accept one daemon's control clients.
pub(crate) struct ControlSocket {
    path: Option<PathBuf>,
    listener: Option<UnixListener>,
}

/// A running control accept loop and the connection tasks it owns.
pub(crate) struct RunningControl {
    path: PathBuf,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl ControlSocket {
    /// Binds the control socket after checking the old path and permissions.
    pub(crate) fn bind(path: &Path) -> Result<Self> {
        prepare_socket_path(path)?;
        let listener = UnixListener::bind(path).with_context(|| {
            format!("cannot bind control socket '{}'", path.display())
        })?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(SOCKET_MODE))
            .with_context(|| {
                format!("cannot set control socket mode '{}'", path.display())
            })?;

        Ok(Self {
            path: Some(path.to_path_buf()),
            listener: Some(listener),
        })
    }

    /// Starts accepting clients until the shared shutdown signal fires.
    pub(crate) fn start(
        mut self,
        state: Arc<ServerState>,
        shutdown: ShutdownSignal,
    ) -> RunningControl {
        let path = self
            .path
            .take()
            .expect("a bound control socket always owns its path");
        let listener = self
            .listener
            .take()
            .expect("a bound control socket always owns its listener");
        let task = tokio::spawn(accept_loop(listener, state, shutdown));

        RunningControl {
            path,
            task: Some(task),
        }
    }
}

impl Drop for ControlSocket {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = unlink_socket(path);
        }
    }
}

impl RunningControl {
    /// Waits for every control connection to close, then unlinks the socket.
    pub(crate) async fn finish(mut self) -> Result<()> {
        let task = self
            .task
            .take()
            .expect("a running control socket always owns its task");
        let joined = task.await.context("the control accept task panicked");
        let removed = unlink_socket(&self.path);

        joined?;
        removed
    }
}

impl Drop for RunningControl {
    fn drop(&mut self) {
        let _ = unlink_socket(&self.path);
    }
}

fn prepare_socket_path(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        create_state_dir(parent).with_context(|| {
            format!("cannot create state directory '{}'", parent.display())
        })?;
    }

    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            std::fs::remove_file(path).with_context(|| {
                format!("cannot remove stale control socket '{}'", path.display())
            })?;
        }
        Ok(_) => {
            bail!(
                "control socket path is not a Unix socket: {}",
                path.display()
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| {
                format!("cannot inspect control socket path '{}'", path.display())
            });
        }
    }

    Ok(())
}

fn unlink_socket(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| {
            format!("cannot unlink control socket '{}'", path.display())
        }),
    }
}

async fn accept_loop(
    listener: UnixListener,
    state: Arc<ServerState>,
    shutdown: ShutdownSignal,
) {
    let mut connections = JoinSet::new();

    loop {
        tokio::select! {
            biased;
            () = shutdown.wait() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        if !same_user(&stream) {
                            continue;
                        }
                        let state = Arc::clone(&state);
                        let shutdown = shutdown.clone();
                        connections.spawn(async move {
                            serve_connection(state, stream, shutdown).await;
                        });
                    }
                    Err(error) => {
                        log::warn!("Control socket accept failed: {error}");
                    }
                }
            }
            Some(joined) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = joined {
                    log::error!("Control connection task failed: {error}");
                }
            }
        }
    }

    drop(listener);
    while let Some(joined) = connections.join_next().await {
        if let Err(error) = joined {
            log::error!("Control connection task failed: {error}");
        }
    }
}

fn same_user(stream: &UnixStream) -> bool {
    let Ok(credentials) = stream.peer_cred() else {
        return false;
    };

    // SAFETY: geteuid has no preconditions and reads this process's user id.
    credentials.uid() == unsafe { libc::geteuid() }
}

enum ConnectionStep {
    Continue,
    Close,
    Opened(OwnedRwLockReadGuard<()>),
}

#[derive(Clone, Copy)]
enum SessionPhase {
    Fresh,
    Open,
}

async fn serve_connection(
    state: Arc<ServerState>,
    stream: UnixStream,
    shutdown: ShutdownSignal,
) {
    let (reader, writer) = stream.into_split();
    let mut reader = BufReader::new(reader);
    let mut writer = BufWriter::new(writer);
    let mut session_gate: Option<OwnedRwLockReadGuard<()>> = None;

    loop {
        let Some(line) = read_control_line(&mut reader, &shutdown).await else {
            break;
        };
        let Ok(text) = std::str::from_utf8(&line) else {
            break;
        };
        let phase = if session_gate.is_some() {
            SessionPhase::Open
        } else {
            SessionPhase::Fresh
        };
        let step =
            serve_request(&state, text, &mut writer, phase, shutdown.clone()).await;
        match step {
            ConnectionStep::Continue => {}
            ConnectionStep::Close => break,
            ConnectionStep::Opened(gate) => session_gate = Some(gate),
        }
    }
}

async fn read_control_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    shutdown: &ShutdownSignal,
) -> Option<Vec<u8>> {
    tokio::select! {
        biased;
        () = shutdown.wait() => None,
        read = read_line_limited(reader) => match read {
            Ok(Some(line)) => Some(line),
            Ok(None) | Err(_) => None,
        },
    }
}

async fn serve_request<W: AsyncWrite + Unpin>(
    state: &Arc<ServerState>,
    text: &str,
    writer: &mut W,
    phase: SessionPhase,
    shutdown: ShutdownSignal,
) -> ConnectionStep {
    let request = match parse_request(text) {
        Ok(request) => request,
        Err(RequestFailure::Close) => return ConnectionStep::Close,
        Err(RequestFailure::Shape(message)) => {
            let written = write_error(writer, &message).await.is_ok();
            return if written && matches!(phase, SessionPhase::Open) {
                ConnectionStep::Continue
            } else {
                ConnectionStep::Close
            };
        }
    };

    match phase {
        SessionPhase::Open => serve_session_request(state, request, writer).await,
        SessionPhase::Fresh => {
            serve_fresh_request(state, request, writer, shutdown).await
        }
    }
}

async fn serve_fresh_request<W: AsyncWrite + Unpin>(
    state: &Arc<ServerState>,
    request: ControlRequest,
    writer: &mut W,
    shutdown: ShutdownSignal,
) -> ConnectionStep {
    match request {
        ControlRequest::Update(request) => {
            serve_update_connection(state, request, writer, shutdown).await;
            ConnectionStep::Close
        }
        ControlRequest::OpenSession(request) => {
            match open_session(state, request).await {
                Ok((response, gate)) => {
                    if write_response(writer, &response).await.is_ok() {
                        ConnectionStep::Opened(gate)
                    } else {
                        ConnectionStep::Close
                    }
                }
                Err(message) => {
                    log_write(
                        write_error(writer, &message).await,
                        "Control error write failed",
                    );
                    ConnectionStep::Close
                }
            }
        }
        other => {
            let error = format!("method: unknown control method '{}'", other.name());
            log_write(
                write_error(writer, &error).await,
                "Control error write failed",
            );
            ConnectionStep::Close
        }
    }
}

async fn serve_session_request<W: AsyncWrite + Unpin>(
    state: &Arc<ServerState>,
    request: ControlRequest,
    writer: &mut W,
) -> ConnectionStep {
    let keep_open = match request {
        request @ (ControlRequest::OpenSession(_) | ControlRequest::Update(_)) => {
            let error =
                format!("method: '{}' is not allowed in a session", request.name());
            log_write(
                write_error(writer, &error).await,
                "Control error write failed",
            );
            return ConnectionStep::Close;
        }
        ControlRequest::ResolveTargets(request) => {
            reply_resolve_targets(state, request, writer).await
        }
        ControlRequest::MpdSession(request) => {
            drop(request);
            reply_mpd_session(state, writer).await
        }
        ControlRequest::MpdCommand(call) => reply_mpd_command(state, call, writer).await,
    };

    if keep_open {
        ConnectionStep::Continue
    } else {
        ConnectionStep::Close
    }
}

fn log_write(result: std::io::Result<()>, label: &str) {
    if let Err(error) = result {
        log::debug!("{label}: {error}");
    }
}

struct PreparedUpdate {
    force: bool,
    jobs: Option<usize>,
    config_path: Option<PathBuf>,
}

async fn prepare_update_request<W: AsyncWrite + Unpin>(
    request: ControlUpdateRequest,
    writer: &mut W,
) -> Option<PreparedUpdate> {
    if request.version != SERVER_VERSION {
        let message = format!(
            "version mismatch: daemon '{SERVER_VERSION}', CLI '{}'",
            request.version
        );
        log_write(
            write_error(writer, &message).await,
            "Control error write failed",
        );
        return None;
    }
    let jobs = match validate_jobs(request.jobs) {
        Ok(jobs) => jobs,
        Err(message) => {
            for line in crate::state::start_failure_lines(&message) {
                if let Err(error) = write_line(writer, &line).await {
                    log::debug!("Control event write failed: {error}");
                    return None;
                }
            }
            return None;
        }
    };

    Some(PreparedUpdate {
        force: request.force,
        jobs,
        config_path: request.config_path,
    })
}

async fn serve_update_connection<W: AsyncWrite + Unpin>(
    state: &Arc<ServerState>,
    request: ControlUpdateRequest,
    writer: &mut W,
    shutdown: ShutdownSignal,
) {
    let Some(prepared) = prepare_update_request(request, writer).await else {
        return;
    };

    let (event_tx, event_rx) = channel::<String>(UPDATE_EVENT_QUEUE);
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
    let control = PendingControlUpdate {
        force: prepared.force,
        jobs: prepared.jobs,
        config_path: prepared.config_path,
        event_tx,
        reply: reply_tx,
    };
    if let Err(error) = submit_control_update(state, control) {
        let message = format!("update queue failed: {error:#}");
        log_write(
            write_error(writer, &message).await,
            "Control error write failed",
        );
        return;
    }

    let reply = tokio::select! {
        biased;
        () = shutdown.wait() => return,
        reply = reply_rx => reply,
    };
    match reply {
        Ok(Ok(())) => stream_update_events(event_rx, writer, shutdown).await,
        Ok(Err(message)) => log_write(
            write_error(writer, &message).await,
            "Control error write failed",
        ),
        Err(error) => {
            log::debug!("Control update reply channel closed: {error}");
        }
    }
}

async fn stream_update_events<W: AsyncWrite + Unpin>(
    mut events: tokio::sync::mpsc::Receiver<String>,
    writer: &mut W,
    shutdown: ShutdownSignal,
) {
    loop {
        let line = tokio::select! {
            biased;
            () = shutdown.wait() => return,
            line = events.recv() => line,
        };
        let Some(line) = line else {
            return;
        };
        if let Err(error) = write_line(writer, &line).await {
            log::debug!("Control event write failed: {error}");
            return;
        }
    }
}

async fn write_line<W: AsyncWrite + Unpin>(
    writer: &mut W,
    line: &str,
) -> std::io::Result<()> {
    writer.write_all(line.as_bytes()).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}

async fn reply_resolve_targets<W: AsyncWrite + Unpin>(
    state: &Arc<ServerState>,
    request: ResolveTargetsRequest,
    writer: &mut W,
) -> bool {
    let state = Arc::clone(state);
    let name = request.name;
    let targets = request.targets;
    let result =
        tokio::task::spawn_blocking(move || state.resolve_named_locks(&name, &targets))
            .await;

    match result {
        Ok(Ok(resolved)) => {
            let response = ResolveTargetsResponse {
                ok: true,
                locks: resolved.locks,
                targets: resolved.targets,
            };
            write_response(writer, &response).await.is_ok()
        }
        Ok(Err(error)) => write_error(writer, &error.message()).await.is_ok(),
        Err(error) => {
            let message = ActionTargetError::Task(error.to_string()).message();
            write_error(writer, &message).await.is_ok()
        }
    }
}

async fn reply_mpd_session<W: AsyncWrite + Unpin>(
    state: &Arc<ServerState>,
    writer: &mut W,
) -> bool {
    let host = Arc::clone(&state.mpd_host);

    match tokio::task::spawn_blocking(move || host.session()).await {
        Ok(Ok(session)) => {
            let response = MpdSessionResponse {
                ok: true,
                mpd: session,
            };
            write_response(writer, &response).await.is_ok()
        }
        Ok(Err(message)) => write_error(writer, &message).await.is_ok(),
        Err(error) => {
            let message = format!("mpd_session task failed: {error}");
            write_error(writer, &message).await.is_ok()
        }
    }
}

async fn reply_mpd_command<W: AsyncWrite + Unpin>(
    state: &Arc<ServerState>,
    call: MpdCall,
    writer: &mut W,
) -> bool {
    let host = Arc::clone(&state.mpd_host);

    match tokio::task::spawn_blocking(move || host.call(call)).await {
        Ok(Ok(())) => write_response(writer, &MpdCommandResponse { ok: true })
            .await
            .is_ok(),
        Ok(Err(message)) => write_error(writer, &message).await.is_ok(),
        Err(error) => {
            let message = format!("mpd_command task failed: {error}");
            write_error(writer, &message).await.is_ok()
        }
    }
}

async fn open_session(
    state: &Arc<ServerState>,
    request: OpenSessionRequest,
) -> std::result::Result<(OpenSessionResponse, OwnedRwLockReadGuard<()>), String> {
    if request.version != SERVER_VERSION {
        return Err(format!(
            "version mismatch: daemon '{SERVER_VERSION}', CLI '{}'",
            request.version
        ));
    }

    let gate = state.commit_read().await;
    if let Some(error) = state.reload_error().await {
        return Err(format!("reload_error: {error}"));
    }

    let config = state.config_snapshot().await;
    let config_path = config
        .state
        .config_path
        .to_str()
        .ok_or_else(|| {
            format!(
                "config_path is not valid UTF-8: {}",
                config.state.config_path.display()
            )
        })?
        .to_string();

    Ok((
        OpenSessionResponse {
            ok: true,
            config_path,
            config_digest: config.config_digest.clone(),
        },
        gate,
    ))
}

enum ControlRequest {
    OpenSession(OpenSessionRequest),
    Update(ControlUpdateRequest),
    ResolveTargets(ResolveTargetsRequest),
    MpdSession(MpdSessionRequest),
    MpdCommand(MpdCall),
}

impl ControlRequest {
    fn name(&self) -> &'static str {
        match self {
            Self::OpenSession(_) => OPEN_SESSION_METHOD,
            Self::Update(_) => UPDATE_METHOD,
            Self::ResolveTargets(_) => RESOLVE_TARGETS_METHOD,
            Self::MpdSession(_) => MPD_SESSION_METHOD,
            Self::MpdCommand(_) => MPD_COMMAND_METHOD,
        }
    }
}

impl<'de> Deserialize<'de> for ControlRequest {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_map(RequestVisitor)
    }
}

struct RequestVisitor;

impl<'de> Visitor<'de> for RequestVisitor {
    type Value = ControlRequest;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a control request object")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Self::Value, A::Error> {
        let mut method = None;
        let mut fields = Vec::new();

        while let Some(key) = map.next_key::<String>()? {
            if key == "method" {
                if method.is_some() {
                    return Err(serde::de::Error::custom("duplicate field `method`"));
                }
                method = Some(map.next_value::<Box<RawValue>>()?);
                continue;
            }
            if fields
                .iter()
                .any(|(existing, _): &(String, Box<RawValue>)| existing == &key)
            {
                return Err(serde::de::Error::custom(format!("duplicate field `{key}`")));
            }
            fields.push((key, map.next_value::<Box<RawValue>>()?));
        }

        let Some(method) = method else {
            return Err(serde::de::Error::custom("missing field `method`"));
        };
        let method: String = serde_json::from_str(method.get())
            .map_err(|error| serde::de::Error::custom(format!("`method`: {error}")))?;
        let field_map = RequestFields {
            entries: fields.into(),
        };

        match method.as_str() {
            OPEN_SESSION_METHOD => deserialize_fields::<OpenSessionRequest>(
                field_map,
                ControlRequest::OpenSession,
            )
            .map_err(serde::de::Error::custom),
            UPDATE_METHOD => deserialize_fields::<ControlUpdateRequest>(
                field_map,
                ControlRequest::Update,
            )
            .map_err(serde::de::Error::custom),
            RESOLVE_TARGETS_METHOD => deserialize_fields::<ResolveTargetsRequest>(
                field_map,
                ControlRequest::ResolveTargets,
            )
            .map_err(serde::de::Error::custom),
            MPD_SESSION_METHOD => deserialize_fields::<MpdSessionRequest>(
                field_map,
                ControlRequest::MpdSession,
            )
            .map_err(serde::de::Error::custom),
            MPD_COMMAND_METHOD => {
                deserialize_fields::<MpdCall>(field_map, ControlRequest::MpdCommand)
                    .map_err(serde::de::Error::custom)
            }
            _ => Err(serde::de::Error::custom(format!(
                "unknown control method '{method}'"
            ))),
        }
    }
}

fn deserialize_fields<T: DeserializeOwned>(
    fields: RequestFields,
    wrap: impl FnOnce(T) -> ControlRequest,
) -> Result<ControlRequest, serde_json::Error> {
    T::deserialize(MapAccessDeserializer::new(fields)).map(wrap)
}

struct RequestFields {
    entries: VecDeque<(String, Box<RawValue>)>,
}

impl<'de> MapAccess<'de> for RequestFields {
    type Error = serde_json::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> std::result::Result<Option<K::Value>, Self::Error> {
        let Some((key, _)) = self.entries.front() else {
            return Ok(None);
        };
        let key =
            serde::de::value::StringDeserializer::<serde_json::Error>::new(key.clone());

        seed.deserialize(key).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> std::result::Result<V::Value, Self::Error> {
        let Some((key, raw)) = self.entries.pop_front() else {
            return Err(serde::de::Error::custom("value without a field name"));
        };
        let bytes = raw.get().as_bytes().to_vec();
        let mut deserializer =
            serde_json::Deserializer::from_reader(std::io::Cursor::new(bytes));
        let value = seed
            .deserialize(&mut deserializer)
            .and_then(|value| {
                deserializer.end()?;
                Ok(value)
            })
            .map_err(|error| serde::de::Error::custom(format!("`{key}`: {error}")))?;

        Ok(value)
    }
}

enum RequestFailure {
    Close,
    Shape(String),
}

fn parse_request(text: &str) -> std::result::Result<ControlRequest, RequestFailure> {
    let trimmed = text.trim_start();

    if !trimmed.starts_with('{') {
        return Err(RequestFailure::Close);
    }

    let mut deserializer = serde_json::Deserializer::from_str(text);
    let request = match ControlRequest::deserialize(&mut deserializer) {
        Ok(request) => request,
        Err(error) => {
            if error.is_syntax() || error.is_eof() {
                return Err(RequestFailure::Close);
            }

            return Err(RequestFailure::Shape(shape_error(&error.to_string())));
        }
    };
    deserializer.end().map_err(|_| RequestFailure::Close)?;

    Ok(request)
}

fn shape_error(message: &str) -> String {
    if let Some(rest) = message.strip_prefix('`')
        && let Some((field, tail)) = rest.split_once("`: ")
    {
        return format!("{field}: {tail}");
    }

    let identifier = backtick_field(message).unwrap_or_else(|| "method".to_string());

    format!("{identifier}: {message}")
}

fn backtick_field(message: &str) -> Option<String> {
    let start = message.find('`')? + 1;
    let rest = &message[start..];
    let end = rest.find('`')?;

    Some(rest[..end].to_string())
}

async fn read_line_limited<R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();

    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }

            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unterminated control line",
            ));
        }

        if let Some(position) = available.iter().position(|byte| *byte == b'\n') {
            if line.len() + position > MAX_CONTROL_LINE {
                return Err(too_long());
            }
            line.extend_from_slice(&available[..position]);
            reader.consume(position + 1);
            return Ok(Some(line));
        }

        let length = available.len();
        if line.len() + length > MAX_CONTROL_LINE {
            return Err(too_long());
        }
        line.extend_from_slice(available);
        reader.consume(length);
    }
}

fn too_long() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "control line exceeds the 1 MiB limit",
    )
}

async fn write_response<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    response: &T,
) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec(response).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await
}

async fn write_error<W: AsyncWrite + Unpin>(
    writer: &mut W,
    error: &str,
) -> std::io::Result<()> {
    write_response(
        writer,
        &ErrorResponse {
            ok: false,
            error: error.to_string(),
        },
    )
    .await
}
