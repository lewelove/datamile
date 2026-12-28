//! Every `-j` flag refuses a worker count this machine cannot run.
//!
//! The alternative is a quiet reduction: the command runs at the machine's
//! limit while the flag says otherwise, and only timing shows the difference.
//! The check runs before the config is loaded, so a refusal needs no library.

use std::path::PathBuf;
use std::process::{Command, Output};

use tempfile::TempDir;

mod common;

use common::stderr;

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");

/// One more worker than this machine can run.
fn too_many() -> String {
    let available =
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get);

    (available + 1).to_string()
}

/// One temporary config directory and home for one CLI test.
struct Fixture {
    _root: TempDir,
    config_dir: PathBuf,
    home: PathBuf,
}

impl Fixture {
    /// Writes the smallest `init.lua` that resolves inside a temporary config
    /// directory and gives the command its own empty home.
    fn new() -> Self {
        let root = TempDir::new().expect("temp");
        let config_dir = root.path().join("config");
        let home = root.path().join("home");
        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::create_dir_all(&home).expect("home dir");
        std::fs::write(
            config_dir.join("init.lua"),
            "d.config({ mpd = { enabled = false } })\n",
        )
        .expect("write init.lua");

        Self {
            _root: root,
            config_dir,
            home,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        let (subcommand, rest) = args.split_first().expect("subcommand");

        Command::new(BIN)
            .arg(subcommand)
            .arg("--config")
            .arg(&self.config_dir)
            .args(rest)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .output()
            .expect("run datamile")
    }
}

/// `compile -j` refuses a count above this machine's threads, and the message
/// names both the count and the limit, so the user can fix the flag without
/// guessing which machine limit was hit.
#[test]
fn compile_refuses_a_worker_count_this_machine_cannot_run() {
    let fixture = Fixture::new();
    let too_many = too_many();
    let output = fixture.run(&["compile", "-j", &too_many, "."]);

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
    let fixture = Fixture::new();
    let too_many = too_many();
    let output = fixture.run(&["update", "-j", &too_many]);

    assert!(!output.status.success(), "jobs above the limit must fail");
    assert!(stderr(&output).contains(&too_many), "{}", stderr(&output));
}

/// A zero or negative worker count fails with the shared jobs rule naming the
/// value and the available thread count.
#[test]
fn compile_and_update_refuse_count_below_one() {
    let fixture = Fixture::new();
    let available =
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get);

    for value in ["0", "-2"] {
        for (subcommand, extra) in [("compile", Some(".")), ("update", None)] {
            let mut args = vec![subcommand, "-j", value];
            if let Some(path) = extra {
                args.push(path);
            }

            let output = fixture.run(&args);
            assert!(
                !output.status.success(),
                "{subcommand} -j {value} must fail"
            );

            let error = stderr(&output);
            assert!(error.contains(&format!("jobs is {value}")), "{error}");
            assert!(error.contains(&available.to_string()), "{error}");
        }
    }
}
