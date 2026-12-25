//! Helpers shared by the CLI integration tests.
#![allow(
    dead_code,
    reason = "each CLI test target uses a different subset of the shared helpers"
)]

use std::net::TcpListener;
use std::path::Path;
use std::process::Output;

/// A daemon child that kills itself when the test ends, even on a panic.
pub struct Daemon {
    child: tokio::process::Child,
}

impl Daemon {
    #[must_use]
    pub fn new(child: tokio::process::Child) -> Self {
        Self { child }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// Writes one file, creating its parent directories.
pub fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("mk dir");
    }
    std::fs::write(path, content).expect("write file");
}

/// Binds a free loopback port for the test daemon.
pub fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind probe");
    let port = listener.local_addr().expect("probe addr").port();
    drop(listener);
    port
}

/// Standard error of one finished child process.
pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
