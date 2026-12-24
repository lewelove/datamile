//! Every `-j` flag refuses a worker count this machine cannot run.
//!
//! The alternative is a quiet reduction: the command runs at the machine's
//! limit while the flag says otherwise, and only timing shows the difference.
//! The check runs before the config is loaded, so a refusal needs no library.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");

/// One more worker than this machine can run.
fn too_many() -> String {
    let available =
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get);

    (available + 1).to_string()
}

/// A config directory holding the smallest `init.lua` that resolves.
fn config_dir() -> TempDir {
    let dir = TempDir::new().expect("temp");
    std::fs::write(
        dir.path().join("init.lua"),
        "d.config({ mpd = { enabled = false } })\n",
    )
    .expect("write init.lua");

    dir
}

fn run(config: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg("--config")
        .arg(config)
        .args(args)
        .output()
        .expect("run datamile")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// `compile -j` refuses a count above this machine's threads, and the message
/// names both the count and the limit, so the user can fix the flag without
/// guessing which machine limit was hit.
#[test]
fn compile_refuses_a_worker_count_this_machine_cannot_run() {
    let config = config_dir();
    let too_many = too_many();
    let output = run(config.path(), &["compile", "-j", &too_many, "."]);

    assert!(!output.status.success(), "jobs above the limit must fail");

    let error = stderr(&output);
    assert!(error.contains(&too_many), "{error}");
    assert!(
        error.contains(
            &std::thread::available_parallelism()
                .map_or(1, std::num::NonZero::get)
                .to_string()
        ),
        "{error}"
    );
}

/// `update -j` refuses the same count with the same message, before it touches
/// the library or the daemon.
#[test]
fn update_refuses_a_worker_count_this_machine_cannot_run() {
    let config = config_dir();
    let too_many = too_many();
    let output = run(config.path(), &["update", "-j", &too_many]);

    assert!(!output.status.success(), "jobs above the limit must fail");
    assert!(stderr(&output).contains(&too_many), "{}", stderr(&output));
}
