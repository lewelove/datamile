//! The `interface` subcommand: run one declared interface in this process.

use anyhow::Result;
use clap::Args;
use datamile_domain::load_config_only;
use serde_json::json;

use crate::ConfigOption;

#[derive(Args)]
pub(crate) struct InterfaceArgs {
    #[command(flatten)]
    config: ConfigOption,
    /// Interface name. A `-` and a `_` name the same interface.
    #[arg(value_name = "NAME")]
    name: Option<String>,
}

impl InterfaceArgs {
    /// Loads the config only, because an interface does not need the entity
    /// index. A `-` in the name becomes `_` before the lookup, as `x` does.
    pub(crate) fn run(self) -> Result<()> {
        let config_path = self.config.resolve()?;
        let name = self
            .name
            .unwrap_or_else(|| "default".to_string())
            .replace('-', "_");

        let loaded = load_config_only(&config_path)?;
        if !loaded.interfaces.contains_key(&name) {
            anyhow::bail!("Interface '{name}' is not declared in configuration.");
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
