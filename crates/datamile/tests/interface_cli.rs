//! `datamile interface` runs the declared interface in its own process with
//! one explicit execution working directory.

use std::process::{Command, Stdio};

use tempfile::TempDir;

mod common;

use common::{stderr, write};

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");

/// Interface `run` resolves relative `d.fs` reads and child processes from the
/// canonical configuration directory.
///
/// This catches an interface launch that leaves the VM working directory at
/// the CLI process directory.
#[test]
fn interface_runs_with_config_dir_as_working_dir() {
    let root = TempDir::new().expect("temp");
    let config_dir = root.path().join("config");
    let work = root.path().join("work");
    let home = root.path().join("home");
    for dir in [&config_dir, &work, &home] {
        std::fs::create_dir_all(dir).expect("dir");
    }

    write(&config_dir.join("note.txt"), "config-note");
    write(&work.join("note.txt"), "work-note");
    write(
        &config_dir.join("init.lua"),
        r#"
d.interface("probe", {
    run = function(_ctx)
        local note = d.fs.read("note.txt")
        local cwd = d.str.trim(d.system({ "pwd" }).stdout)
        print(note .. "|" .. cwd)
    end,
})
"#,
    );

    let output = Command::new(BIN)
        .arg("interface")
        .arg("--config")
        .arg(&config_dir)
        .arg("probe")
        .current_dir(&work)
        .env("HOME", &home)
        .env_remove("DATAMILE_CONFIG_PATH")
        .stdin(Stdio::null())
        .output()
        .expect("run datamile interface");

    assert!(output.status.success(), "{}", stderr(&output));
    let expected_dir = config_dir.canonicalize().expect("canonical config dir");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        stdout.trim(),
        format!("config-note|{}", expected_dir.display())
    );
}
