use std::path::Path;

use anyhow::Result;
use datamile_media::media_vm;
use serde_json::json;

pub fn execute(config_path: &Path, name: Option<String>) -> Result<()> {
    let raw_name = name.unwrap_or_else(|| "default".to_string());
    let name = raw_name.replace('-', "_");

    let engine = media_vm()?;
    let evaluated = engine.evaluate_config(config_path)?;
    if !evaluated.interfaces.contains_key(&name) {
        anyhow::bail!("Interface '{raw_name}' is not declared in configuration.");
    }

    let server = &evaluated.config.server;
    let authority = datamile_server::client_authority(&server.host, server.port);

    let ctx = json!({
        "server": {
            "host": server.host,
            "port": datamile_server::default_port(server.port),
            "url": format!("http://{authority}"),
            "ws_url": format!("ws://{authority}/ws")
        }
    });

    engine.execute_interface(&name, &ctx)
}
