mod api;
mod control;
mod evaluate;
mod instance;
mod lua_actor;
pub(crate) mod mpd_bridge;
mod reload;
mod state;
mod update;
mod watcher;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
pub use api::x::XRequest;
use axum::extract::{Request, State};
use axum::http::uri::{Authority, Uri};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
pub use control::{
    ControlUpdateRequest, ErrorResponse, MAX_CONTROL_LINE, MpdCommandResponse,
    MpdSessionRequest, MpdSessionResponse, OpenSessionRequest, OpenSessionResponse,
    ResolveTargetsRequest, ResolveTargetsResponse, socket_path as control_socket_path,
};
use datamile_domain::worker_pool::PoolCost;
pub use datamile_domain::{
    ActionInput, ActionLock, ActionNames, ActionTarget, ActionTargets, ConfigSnapshot,
    ForceMode, MediaEngine, ResolvedActionTarget, UpdateScope, default_port,
};
use datamile_domain::{AllowedOrigin, ParsedEntity};
pub use datamile_lock::{EntityKey, Step};
use datamile_logic::LogicEngine;
pub use instance::{InstanceError, InstanceLock};
use lua_actor::LuaActor;
use serde_json::json;
pub use state::ShutdownSignal;
use state::{ServerState, mpd_translation_base};

/// The control error text for a recorded reload failure.
pub(crate) fn reload_error_message(error: &str) -> String {
    format!("reload_error: {error}")
}

/// The `host:port` every client dials for a daemon bound to `host`.
///
/// A wildcard bind is not a destination, so it dials loopback; an IPv6 literal
/// needs brackets. `server.host` is validated as an `IpAddr`, so the fallback
/// only keeps a misconfigured host readable.
#[must_use]
pub fn client_authority(host: &str, port: u16) -> String {
    let port = default_port(port);
    let host = if host.is_empty() { "127.0.0.1" } else { host };

    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) if ip.is_unspecified() => format!("127.0.0.1:{port}"),
        Ok(IpAddr::V6(ip)) if ip.is_unspecified() => format!("[::1]:{port}"),
        Ok(IpAddr::V6(ip)) => format!("[{ip}]:{port}"),
        Ok(IpAddr::V4(ip)) => format!("{ip}:{port}"),
        Err(_) => format!("{host}:{port}"),
    }
}
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

fn create_directories(cache_root: &Path) {
    if let Err(error) = std::fs::create_dir_all(cache_root) {
        log::error!(
            "Failed to create cache root {}: {error}",
            cache_root.display()
        );
    }
    if let Err(error) = std::fs::create_dir_all(cache_root.join("objects")) {
        log::error!(
            "Failed to create object cache in {}: {error}",
            cache_root.display()
        );
    }
}

/// A loaded daemon, ready to serve.
///
/// `load` does every startup step that must finish before the first request:
/// config load, directory creation, the entity scan, the watcher's first
/// `sync_watches`, and the initial update pass. `run` only binds and serves.
/// Tests build the same type, bind their own `127.0.0.1:0` listener and call
/// `run_on`, so there is no test-only entry point and no port race.
pub struct Server {
    state: Arc<ServerState>,
    mpd_launch: Option<mpd_bridge::MpdLaunch>,
    control: Option<control::ControlSocket>,
}

/// What the blocking startup task hands back to the async side.
///
/// It carries the compiled index and the config snapshot.
/// [`ServerState::new`] turns the snapshot into the shared value it swaps on a
/// reload.
pub(crate) struct Startup {
    pub(crate) logic: LogicEngine,
    pub(crate) snapshot: ConfigSnapshot,
}

impl Server {
    /// Loads the config and media state, starts the watcher and completes the
    /// initial update pass.
    pub async fn load(config_path: PathBuf) -> Result<Self> {
        let home = dirs::home_dir().context("cannot locate the home directory")?;

        Self::load_under_home(config_path, &home).await
    }

    /// Loads the server with the control socket under one explicit home.
    ///
    /// Tests use one temporary home per server, so control sockets never
    /// collide while integration tests run in parallel.
    pub async fn load_under_home(config_path: PathBuf, home: &Path) -> Result<Self> {
        Self::load_under_home_with(config_path, home, |mpd_config| {
            mpd_translation_base(&mpd_config)
        })
        .await
    }

    async fn load_under_home_with<F>(
        config_path: PathBuf,
        home: &Path,
        base_lookup: F,
    ) -> Result<Self>
    where
        F: FnOnce(datamile_mpd::MpdConfig) -> Result<Option<PathBuf>> + Send + 'static,
    {
        let media = Arc::new(MediaEngine::new(config_path));
        let actor = LuaActor::start(Arc::clone(&media))?;

        let startup_actor = actor.clone();
        // The cost of a logic pass outlives startup: later reloads and resets
        // reuse the measurement to choose between the actor and the pool.
        let logic_cost = Arc::new(PoolCost::new());
        let startup_cost = Arc::clone(&logic_cost);
        let startup = tokio::task::spawn_blocking(move || {
            let snapshot =
                crate::evaluate::reload_and_record_boot(&startup_actor, &startup_cost)
                    .context("Failed to load application configuration")?;
            create_directories(&snapshot.state.cache_root);

            let parsed: Vec<ParsedEntity> = startup_actor.scan_locks()?;
            let requests = crate::evaluate::requests_from_parsed(&parsed);
            let evaluations = crate::evaluate::evaluate_requests(
                &startup_actor,
                &snapshot.state.config_path,
                snapshot.state.compiler_jobs(),
                requests,
                &startup_cost,
            )?;

            let mut logic = LogicEngine::new(
                snapshot.state.config_path.clone(),
                snapshot.manifest.clone(),
            );
            logic.set_declared_media(snapshot.state.media_types());
            for (parsed, evaluation) in parsed.into_iter().zip(evaluations) {
                let indexed =
                    crate::update::index_entity_with(&mut logic, parsed, evaluation);
                if let Some(error) = indexed.error {
                    return Err(error);
                }
            }
            startup_actor.apply_facet_values(&mut logic)?;
            logic.build_cache();

            Ok::<_, anyhow::Error>(Startup { logic, snapshot })
        })
        .await
        .context("config load task panicked")??;
        let shutdown = ShutdownSignal::default();
        let state = Arc::new(ServerState::new(
            startup,
            actor,
            Arc::clone(&media),
            shutdown,
            logic_cost,
        ));
        let mpd_config = state.config_snapshot().await.state.mpd().clone();
        let lookup_config = mpd_config.clone();
        let base = tokio::task::spawn_blocking(move || base_lookup(lookup_config))
            .await
            .context("MPD translation base task panicked")??;
        let launch = state.reconcile_mpd(&mpd_config, base);
        state.record_current_session().await;

        // The first update writes the state files that list external
        // dependencies, so the watcher starts after it. The watcher then does
        // its first `sync_watches` before `load` returns, which is before the
        // listener accepts anything.
        match update::run_logged_pass(&state, UpdateScope::All, ForceMode::Preserve, None)
            .await
        {
            Ok(_) => {}
            Err(e) => {
                log::error!("Startup auto-update error: {e}");
            }
        }

        watcher::start(Arc::clone(&state)).await;
        let control_path = control::socket_path_under(home);
        let control = tokio::task::spawn_blocking(move || {
            control::ControlSocket::bind(&control_path)
        })
        .await
        .context("the control socket bind task panicked")??;

        Ok(Self {
            state,
            mpd_launch: launch,
            control: Some(control),
        })
    }

    /// Binds `server.host:server.port` and serves until shutdown.
    pub async fn run(self) -> Result<()> {
        let (host, port) = self.state.bind_address().await;
        let host: IpAddr = host
            .parse()
            .with_context(|| format!("server.host '{host}' is not an IP address"))?;
        let listener =
            tokio::net::TcpListener::bind(SocketAddr::new(host, default_port(port)))
                .await?;

        self.run_on(listener).await
    }

    /// Serves on a caller-provided listener until shutdown.
    ///
    /// A reload that changes the bound address cannot move this socket. It asks
    /// for a shutdown instead, so the lock is released and the next start binds
    /// the new address.
    pub async fn run_on(mut self, listener: tokio::net::TcpListener) -> Result<()> {
        let addr = listener.local_addr()?;
        if let Some(launch) = self.mpd_launch.take() {
            self.state.start_mpd_launch(launch);
        }
        let app = secured_router(Arc::clone(&self.state));
        log::info!("Datamile Server listening on http://{addr}");
        let control = self
            .control
            .take()
            .context("the control socket is not bound")?;
        let running_control =
            control.start(Arc::clone(&self.state), self.state.shutdown.clone());

        let shutdown = self.state.shutdown.clone();
        let served = serve(listener, app, shutdown.clone()).await;
        let control_result = running_control.finish().await;
        self.state.wait_work_idle().await;
        self.state.retire_mpd();
        served?;
        control_result?;
        log::info!("Datamile Server stopped");

        Ok(())
    }

    /// The stop signal, so a caller can request and await a clean stop.
    #[must_use]
    pub fn shutdown(&self) -> ShutdownSignal {
        self.state.shutdown.clone()
    }
}

/// Boots the HTTP/WS server for the config at `config_path`.
pub async fn run(config_path: PathBuf) -> Result<()> {
    Server::load(config_path).await?.run().await
}

/// Serves `app` on `listener` until `shutdown` fires, then lets open
/// connections finish.
///
/// Returning `Ok(())` is what lets the caller drop the instance lock and exit
/// cleanly, so the next start can bind the new address.
async fn serve(
    listener: tokio::net::TcpListener,
    app: Router,
    shutdown: ShutdownSignal,
) -> Result<()> {
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown.wait().await })
        .await?;

    Ok(())
}

/// The API router with the `Host`/`Origin` guard and the matching CORS policy.
/// Both read the same allowlist, which a config reload refreshes in place.
pub(crate) fn secured_router(state: Arc<ServerState>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate({
            let state = Arc::clone(&state);
            move |origin, _parts| state.origin_allowed(origin)
        }))
        .allow_methods(Any)
        .allow_headers([header::CONTENT_TYPE]);

    api::router(Arc::clone(&state))
        .layer(axum::middleware::from_fn_with_state(state, guard))
        .layer(cors)
}

/// Built-in `192.168.0.0/16` allowance: the LAN range the daemon trusts without
/// an explicit `server.allowed_origins` entry.
const LAN_OCTETS: (u8, u8) = (192, 168);
const LOOPBACK_HOST: &str = "localhost";

/// Everything a `Host` or `Origin` header may name. `ServerState` holds one
/// behind a lock so a config reload can replace it in place.
#[derive(Clone, Default)]
pub(crate) struct AllowList {
    bound: Option<IpAddr>,
    extra: Vec<AllowedOrigin>,
}

impl AllowList {
    pub(crate) fn from_config(host: &str, allowed_origins: &[AllowedOrigin]) -> Self {
        Self {
            bound: host.parse().ok(),
            extra: allowed_origins.to_vec(),
        }
    }

    /// `host` arrives with any port already stripped.
    fn host_allowed(&self, host: &str) -> bool {
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);

        if host.eq_ignore_ascii_case(LOOPBACK_HOST) {
            return true;
        }

        if let Ok(ip) = host.parse::<IpAddr>() {
            return ip.is_loopback()
                || is_lan(ip)
                || Some(ip) == self.bound
                || self.extra.iter().any(|origin| origin.allows(ip));
        }

        self.extra.iter().any(
            |entry| matches!(entry, AllowedOrigin::Host(name) if name.eq_ignore_ascii_case(host)),
        )
    }

    /// A full `Origin` value (`scheme://host[:port]`) names an allowed host.
    fn origin_allowed(&self, origin: &HeaderValue) -> bool {
        let Ok(text) = origin.to_str() else {
            return false;
        };
        let Ok(uri) = text.parse::<Uri>() else {
            return false;
        };
        let Some(authority) = uri.authority() else {
            return false;
        };

        self.host_allowed(authority.host())
    }
}

const fn is_lan(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else {
        return false;
    };
    let octets = ip.octets();

    octets[0] == LAN_OCTETS.0 && octets[1] == LAN_OCTETS.1
}

async fn guard(
    State(state): State<Arc<ServerState>>,
    request: Request,
    next: Next,
) -> Response {
    let denied = if is_mutating_api(request.method(), request.uri().path()) {
        state.request_denied(request.headers())
    } else {
        None
    };

    if let Some(error) = denied {
        return (StatusCode::FORBIDDEN, Json(json!({ "error": error }))).into_response();
    }

    next.run(request).await
}

fn is_mutating_api(method: &Method, path: &str) -> bool {
    matches!(*method, Method::POST | Method::PUT | Method::DELETE)
        && path.starts_with("/api/")
}

pub(crate) fn check_request(
    allow: &AllowList,
    headers: &HeaderMap,
) -> Result<(), String> {
    let Some(host) = headers.get(header::HOST) else {
        return Err("missing Host header".to_string());
    };
    let Ok(host) = host.to_str() else {
        return Err("invalid Host header".to_string());
    };
    let Ok(authority) = host.parse::<Authority>() else {
        return Err(format!("Host '{host}' is not allowed"));
    };
    if !allow.host_allowed(authority.host()) {
        return Err(format!("Host '{host}' is not allowed"));
    }

    let Some(origin) = headers.get(header::ORIGIN) else {
        return Ok(());
    };
    if !allow.origin_allowed(origin) {
        return Err("Origin is not allowed".to_string());
    }

    Ok(())
}

/// Directory holding the watcher's extra non-recursive watch targets.
#[must_use]
pub(crate) fn dependency_dirs(dependencies: &[PathBuf]) -> Vec<PathBuf> {
    let mut dirs = HashSet::new();
    for dep in dependencies {
        if let Some(parent) = dep.parent() {
            dirs.insert(parent.to_path_buf());
        }
    }
    dirs.into_iter().collect()
}
