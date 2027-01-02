//! Blocking work of the offline CLI commands runs off the async runtime.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::{CommandFactory, FromArgMatches};
use tempfile::TempDir;

use super::{Cli, init_logger};

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(path, content).expect("write fixture");
}

async fn run_cli(args: &[&str]) -> ExitCode {
    let matches = Cli::command()
        .try_get_matches_from(args)
        .expect("parse arguments");
    let cli = Cli::from_arg_matches(&matches).expect("build cli");

    cli.command.execute(None).await.expect("command result")
}

async fn assert_tick_runs_during_slow_command(args: &[&str]) {
    let ticked = Arc::new(AtomicBool::new(false));
    let tick_flag = Arc::clone(&ticked);
    let tick_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(10)).await;
        tick_flag.store(true, Ordering::SeqCst);
    });

    let start = std::time::Instant::now();
    let code = run_cli(args).await;
    let elapsed = start.elapsed();

    assert_eq!(code, ExitCode::SUCCESS);
    assert!(
        elapsed >= Duration::from_millis(150),
        "fixture was not slow"
    );
    assert!(
        ticked.load(Ordering::SeqCst),
        "the command blocked the async runtime"
    );
    tick_task.await.expect("tick task");
}

/// `compile` and `interface` leave the async runtime free while a slow config
/// load runs on the blocking pool.
///
/// This catches a command runner that calls blocking filesystem or Lua work on
/// the async worker thread.
#[tokio::test(flavor = "current_thread")]
async fn compile_and_interface_run_on_the_blocking_pool() {
    let root = TempDir::new().expect("temp dir");
    let config_dir = root.path().join("config");
    let library = root.path().join("library");
    let cache = root.path().join("cache");
    write(
        &library.join("A/album.toml"),
        "album = \"A\"\nalbumartist = \"Artist\"\n",
    );

    let compile_config = format!(
        r#"
d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
d.system({{ "sleep", "0.2" }})
local album = d.media("album", {{
    init = "{}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.album end,
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
"#,
        cache.display(),
        library.display()
    );
    write(&config_dir.join("init.lua"), &compile_config);
    let compile_args = [
        "datamile",
        "compile",
        "--config",
        config_dir.to_str().expect("config path"),
        library.to_str().expect("library path"),
    ];
    assert_tick_runs_during_slow_command(&compile_args).await;

    let interface_config = format!(
        r#"
d.config({{ storage = {{ cache = "{}" }}, mpd = {{ enabled = false }} }})
d.system({{ "sleep", "0.2" }})
d.interface("probe", {{
    run = function(_ctx) print("ready") end,
}})
"#,
        cache.display()
    );
    write(&config_dir.join("init.lua"), &interface_config);
    let interface_args = [
        "datamile",
        "interface",
        "--config",
        config_dir.to_str().expect("config path"),
        "probe",
    ];
    assert_tick_runs_during_slow_command(&interface_args).await;
}

/// A duplicate logger initialization returns the startup error.
///
/// The failure this catches is a logger setup failure that is dropped while
/// the command keeps running.
#[test]
fn logger_initialization_failure_returns_an_error() {
    init_logger(log::LevelFilter::Off).expect("the first logger setup succeeds");

    let error =
        init_logger(log::LevelFilter::Off).expect_err("a second logger setup must fail");

    assert!(
        error
            .to_string()
            .contains("Failed to initialize the logger"),
        "{error}"
    );
}
