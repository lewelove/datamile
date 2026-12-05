mod api;
mod instance;
mod lua_actor;
pub(crate) mod mpd_bridge;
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
pub use api::x::{XRequest, XResponse, XRun};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
pub use datamile_lock::EntityKey;
use datamile_logic::LogicEngine;
pub use datamile_media::{
    ActionCtx, ActionEntry, ActionMap, ConfigSnapshot, ForceMode, MediaEngine,
    UpdateScope, default_port,
};
pub(crate) use instance::VERSION;
pub use instance::{Identity, InstanceError, InstanceLock};
use lua_actor::LuaActor;
use serde_json::json;
use state::ServerState;
pub use state::ShutdownSignal;
pub use update::UpdateRequest;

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
use tokio::sync::broadcast;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

fn create_directories(cache_root: &Path, state_root: &Path) {
    std::fs::create_dir_all(cache_root).ok();
    std::fs::create_dir_all(cache_root.join("objects")).ok();
    std::fs::create_dir_all(state_root).ok();
}

/// The UI state the web app saved last time.
///
/// A missing or broken file is `{}`. The web app owns the UI defaults, so the
/// server never invents a layout the interface did not ask for.
fn load_state(state_root: &Path) -> serde_json::Value {
    let state_file = state_root.join("state.json");

    let data = match std::fs::read_to_string(&state_file) {
        Ok(data) => data,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return json!({});
        }
        Err(error) => {
            log::error!("Cannot read {}: {error}", state_file.display());
            return json!({});
        }
    };

    match serde_json::from_str(&data) {
        Ok(state) => state,
        Err(error) => {
            log::error!("Ignoring invalid {}: {error}", state_file.display());
            json!({})
        }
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
}

/// What the blocking startup task hands back to the async side.
///
/// It carries the state that must exist before the first request: the
/// compiled index, the config snapshot and the UI state read from disk.
/// [`ServerState::new`] turns the snapshot into the shared value it swaps on a
/// reload.
pub(crate) struct Startup {
    pub(crate) logic: LogicEngine,
    pub(crate) snapshot: ConfigSnapshot,
    pub(crate) ui_state: serde_json::Value,
}

impl Server {
    /// Loads the config and media state, starts the watcher and completes the
    /// initial update pass.
    pub async fn load(config_path: PathBuf) -> Result<Self> {
        let media = Arc::new(MediaEngine::new(config_path));
        let actor = LuaActor::start(Arc::clone(&media))?;

        let loader = Arc::clone(&media);
        let startup_actor = actor.clone();
        let startup = tokio::task::spawn_blocking(move || {
            let snapshot = startup_actor
                .reload()
                .context("Failed to load application configuration")?;
            create_directories(&snapshot.state.cache_root, &snapshot.state_root);

            let mut logic = LogicEngine::new(
                snapshot.state.config_path.clone(),
                snapshot.manifest.clone(),
            );
            for parsed in loader.scan_locks()? {
                crate::update::index_entity(&mut logic, &startup_actor, parsed);
            }
            logic.build_cache();
            let ui_state = load_state(&snapshot.state_root);

            Ok::<_, anyhow::Error>(Startup {
                logic,
                snapshot,
                ui_state,
            })
        })
        .await
        .context("config load task panicked")??;
        let shutdown = ShutdownSignal::default();
        let mpd_enabled = startup.snapshot.state.mpd().enabled;
        let (mpd_engine, mpd_status_tx) = if mpd_enabled {
            datamile_mpd::start_actor(
                startup.snapshot.state.mpd().addr(),
                shutdown.subscribe(),
            )
        } else {
            // A disabled MPD still needs a command sink; the receiver is
            // dropped, so every command is a no-op.
            let (tx, _rx) = tokio::sync::mpsc::channel(1);
            let (status_tx, _) = broadcast::channel(1);
            (datamile_mpd::MpdEngine::new(tx), status_tx)
        };

        let state = Arc::new(ServerState::new(
            startup,
            actor,
            Arc::clone(&media),
            mpd_engine,
            shutdown,
        ));

        if mpd_enabled {
            mpd_bridge::start_status_bridge(&mpd_status_tx, Arc::clone(&state));
        }

        // The first update writes the state files that list external
        // dependencies, so the watcher starts after it. The watcher then does
        // its first `sync_watches` before `load` returns, which is before the
        // listener accepts anything.
        match update::run_scope_update(
            &state,
            UpdateScope::All { media_type: None },
            ForceMode::Preserve,
            None,
            Vec::new(),
        )
        .await
        {
            Ok(outcome) => state.broadcast_update(outcome),
            Err(e) => log::error!("Startup auto-update error: {e}"),
        }

        watcher::start(Arc::clone(&state)).await;

        Ok(Self { state })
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
    pub async fn run_on(self, listener: tokio::net::TcpListener) -> Result<()> {
        let addr = listener.local_addr()?;
        let app = secured_router(Arc::clone(&self.state));
        log::info!("Datamile Server listening on http://{addr}");

        serve(listener, app, self.state.shutdown.clone()).await?;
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
const IPV4_PREFIX_MAX: u8 = 32;
const IPV6_PREFIX_MAX: u8 = 128;
const BITS_PER_BYTE: u8 = 8;
const LOOPBACK_HOST: &str = "localhost";

/// One parsed `server.allowed_origins` entry.
#[derive(Clone)]
enum AllowEntry {
    Host(String),
    Cidr(IpAddr, u8),
}

/// Everything a `Host` or `Origin` header may name. `ServerState` holds one
/// behind a lock so a config reload can replace it in place.
#[derive(Clone, Default)]
pub(crate) struct AllowList {
    bound: Option<IpAddr>,
    extra: Vec<AllowEntry>,
}

impl AllowList {
    pub(crate) fn from_config(host: &str, allowed_origins: &[String]) -> Self {
        Self {
            bound: host.parse().ok(),
            extra: allowed_origins
                .iter()
                .filter_map(|entry| parse_allow_entry(entry))
                .collect(),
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
                || self.cidr_allows(ip);
        }

        self.extra
            .iter()
            .any(|entry| matches!(entry, AllowEntry::Host(name) if name.eq_ignore_ascii_case(host)))
    }

    fn cidr_allows(&self, ip: IpAddr) -> bool {
        self.extra.iter().any(|entry| match entry {
            AllowEntry::Cidr(network, prefix) => cidr_contains(*network, *prefix, ip),
            AllowEntry::Host(_) => false,
        })
    }

    /// A full `Origin` value (`scheme://host[:port]`) names an allowed host.
    fn origin_allowed(&self, origin: &HeaderValue) -> bool {
        let Ok(origin) = origin.to_str() else {
            return false;
        };
        let Some((_, rest)) = origin.split_once("://") else {
            return false;
        };
        let host = rest.split('/').next().unwrap_or(rest);

        self.host_allowed(strip_port(host))
    }
}

/// A bare address is a one-address CIDR, so literals and ranges share the
/// matching code. An entry that parses as no address is a hostname.
fn parse_allow_entry(entry: &str) -> Option<AllowEntry> {
    let (address, prefix) = match entry.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (entry, None),
    };
    let address = address
        .strip_prefix('[')
        .and_then(|address| address.strip_suffix(']'))
        .unwrap_or(address);
    let Ok(address) = address.parse::<IpAddr>() else {
        return (prefix.is_none()).then(|| AllowEntry::Host(entry.to_string()));
    };
    let prefix = match prefix {
        Some(prefix) => prefix.parse::<u8>().ok()?,
        None if address.is_ipv4() => IPV4_PREFIX_MAX,
        None => IPV6_PREFIX_MAX,
    };

    Some(AllowEntry::Cidr(address, prefix))
}

const fn is_lan(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else {
        return false;
    };
    let octets = ip.octets();

    octets[0] == LAN_OCTETS.0 && octets[1] == LAN_OCTETS.1
}

fn cidr_contains(network: IpAddr, prefix: u8, ip: IpAddr) -> bool {
    match (network, ip) {
        (IpAddr::V4(network), IpAddr::V4(ip)) => {
            prefix <= IPV4_PREFIX_MAX
                && masked(u32::from(network), prefix) == masked(u32::from(ip), prefix)
        }
        (IpAddr::V6(network), IpAddr::V6(ip)) => {
            prefix <= IPV6_PREFIX_MAX
                && masked_bytes(&network.octets(), prefix)
                    == masked_bytes(&ip.octets(), prefix)
        }
        _ => false,
    }
}

fn masked(value: u32, prefix: u8) -> u32 {
    if prefix == 0 {
        return 0;
    }

    value & (u32::MAX << (u32::BITS - u32::from(prefix)))
}

fn masked_bytes(value: &[u8], prefix: u8) -> Vec<u8> {
    let mut out = value.to_vec();
    let full = usize::from(prefix / BITS_PER_BYTE);
    let bits = prefix % BITS_PER_BYTE;

    if full < out.len() {
        if bits == 0 {
            out[full..].fill(0);
        } else {
            out[full] &= 0xFF << (BITS_PER_BYTE - bits);
            out[full + 1..].fill(0);
        }
    }

    out
}

/// `[::1]:8000` becomes `[::1]`; `127.0.0.1:8000` becomes `127.0.0.1`.
fn strip_port(value: &str) -> &str {
    if value.starts_with('[') {
        return value.find(']').map_or(value, |end| &value[..=end]);
    }

    match value.rsplit_once(':') {
        Some((host, port))
            if !host.contains(':')
                && !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            host
        }
        _ => value,
    }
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
    if !allow.host_allowed(strip_port(host)) {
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
