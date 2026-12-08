//! The config reload step shared by the watcher and `POST /api/reload`.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use anyhow::Result;

use crate::default_port;
use crate::state::ServerState;

/// Reloads the config and manifest, then stops the server when the bound
/// address moved.
///
/// A failed configuration load keeps the old config and VM, and `ServerState` stores the
/// error for `GET /api/identity`.
pub(crate) async fn reload_config(server: &Arc<ServerState>) -> Result<()> {
    let (old_host, old_port) = server.bind_address().await;
    let snapshot = server.reload_config().await?;
    let (new_host, new_port) = (snapshot.server.host.clone(), snapshot.server.port);

    if let Some(message) = bind_change(&old_host, old_port, &new_host, new_port) {
        log::error!("{message}");
        server.shutdown.request();
    }

    Ok(())
}

/// The daemon cannot move its bound address in place, so a reload that changes
/// it must stop the server: a CLI reading the new config would find nothing
/// listening. Returns the log message that says why, or `None` when the bind is
/// unchanged.
pub(crate) fn bind_change(
    old_host: &str,
    old_port: u16,
    new_host: &str,
    new_port: u16,
) -> Option<String> {
    let bound = |host: &str, port: u16| {
        let port = default_port(port);
        let host = if host.is_empty() { "127.0.0.1" } else { host };

        match host.parse::<IpAddr>() {
            Ok(ip) => SocketAddr::new(ip, port).to_string(),
            Err(_) => format!("{host}:{port}"),
        }
    };
    let old = bound(old_host, old_port);
    let new = bound(new_host, new_port);

    (old != new).then(|| {
        format!(
            "bound address changed from {old} to {new}; stopping so the next start binds it"
        )
    })
}
