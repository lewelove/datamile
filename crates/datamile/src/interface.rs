//! The `interface` subcommand: run one declared interface in this process.

use std::path::Path;

use anyhow::Result;
use clap::Args;
use datamile_domain::load_config_only;
use serde_json::json;

#[derive(Args)]
pub(crate) struct InterfaceArgs {
    #[arg(value_name = "NAME")]
    name: Option<String>,
}

impl InterfaceArgs {
    /// Loads the config only, because an interface does not need the entity
    /// index. The name uses `_` in place of `-`, the same as actions.
    pub(crate) fn run(self, config_path: &Path) -> Result<()> {
        let raw_name = self.name.unwrap_or_else(|| "default".to_string());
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
}
