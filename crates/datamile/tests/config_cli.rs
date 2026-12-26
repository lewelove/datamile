//! The daemon reads MPD settings from the config file and its log level from
//! the CLI flags.
//!
//! These tests spawn the real binary under a temporary `$HOME`, so an
//! environment value cannot leak between test cases.

use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

mod common;

use common::{free_port, write};

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");

/// The config file owns the MPD port and the default info log level is on.
///
/// This catches a daemon that dials another port than the configured one, or
/// that suppresses the info listening line.
#[test]
fn server_uses_config_mpd_port_and_default_info_logging() {
    let root = TempDir::new().expect("temp dir");
    let config_dir = root.path().join("config");
    let music = root.path().join("music");
    let home = root.path().join("home");
    for dir in [&config_dir, &music, &home] {
        std::fs::create_dir_all(dir).expect("dir");
    }

    let mpd_listener = TcpListener::bind("127.0.0.1:0").expect("bind fake MPD");
    let mpd_port = mpd_listener.local_addr().expect("fake MPD addr").port();
    mpd_listener
        .set_nonblocking(true)
        .expect("nonblocking fake MPD");
    let http_port = free_port();

    write(
        &config_dir.join("init.lua"),
        &format!(
            r#"
d.config({{
    storage = {{ cache = "{}" }},
    server = {{ host = "127.0.0.1", port = {http_port} }},
    mpd = {{ enabled = true, host = "127.0.0.1", port = {mpd_port}, music_directory = "{}" }},
}})
"#,
            root.path().join("cache").display(),
            music.display(),
        ),
    );

    let mut child = Command::new(BIN)
        .arg("server")
        .arg("--config")
        .arg(&config_dir)
        .env("HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn datamile server");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut connected = false;
    while Instant::now() < deadline {
        match mpd_listener.accept() {
            Ok(_) => {
                connected = true;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("fake MPD accept failed: {error}"),
        }
    }

    std::thread::sleep(Duration::from_millis(200));
    let _ = child.kill();
    let output = child.wait_with_output().expect("wait for datamile server");
    let error = String::from_utf8_lossy(&output.stderr).into_owned();

    assert!(
        connected,
        "the daemon did not connect to the configured MPD port: {error}"
    );
    assert!(
        error.contains("Datamile Server listening"),
        "the default info log line is missing: {error}"
    );
}
