use std::path::Path;

use anyhow::Result;
use datamile_media::load_config_only;
use serde_json::json;

pub fn execute(config_path: &Path, name: Option<String>) -> Result<()> {
    let raw_name = name.unwrap_or_else(|| "default".to_string());
    let name = raw_name.replace('-', "_");

    let loaded = load_config_only(config_path)?;
    if !loaded.interfaces.contains_key(&name) {
        anyhow::bail!("Interface '{raw_name}' is not declared in configuration.");
    }

    let server = &loaded.config.server;
    let authority = datamile_server::client_authority(&server.host, server.port);

    let ctx = json!({
        "server": {
            "host": server.host,
            "port": datamile_server::default_port(server.port),
            "url": format!("http://{authority}"),
            "ws_url": format!("ws://{authority}/ws")
        }
    });

    loaded.vm.execute_interface(&name, &ctx)
}
