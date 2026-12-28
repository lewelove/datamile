//! The `eval` subcommand: run one Lua statement chunk in the committed
//! configuration VM through the daemon control session.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Result;
use clap::Args;
use datamile_domain::{MpdHost, load_config_only_matching_digest};

use crate::control_client::ControlClient;
use crate::control_host::ControlMpdHost;

#[derive(Args)]
pub(crate) struct EvalArgs {
    /// The Lua statement chunk to run.
    #[arg(value_name = "CODE", required = true)]
    code: String,
}

impl EvalArgs {
    pub(crate) async fn run(self) -> Result<ExitCode> {
        let code = self.code;

        tokio::task::spawn_blocking(move || run_eval(&code)).await?
    }
}

fn run_eval(code: &str) -> Result<ExitCode> {
    let working_dir = crate::process_working_dir()?;
    let mut client = ControlClient::connect()?;
    let session = client.open_session()?;
    let config_path = PathBuf::from(&session.config_path);
    let loaded = load_config_only_matching_digest(&config_path, &session.config_digest)?;

    let host: Arc<dyn MpdHost> = ControlMpdHost::new(client);
    match loaded.vm.execute_eval(code, &host, &working_dir) {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(error) => {
            eprintln!("error: {error:#}");
            Ok(ExitCode::FAILURE)
        }
    }
}
