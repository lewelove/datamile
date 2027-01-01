//! Helpers shared by the CLI integration tests.
#![allow(
    dead_code,
    reason = "each CLI test target uses a different subset of the shared helpers"
)]

use std::net::TcpListener;
use std::path::Path;
use std::process::Output;
use std::time::Duration;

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

/// Polls the control socket until `open_session` rejects the last reload.
pub async fn wait_for_reload_error(socket_path: &Path) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(stream) = tokio::net::UnixStream::connect(socket_path).await {
            let mut reader = BufReader::new(stream);
            let request = format!(
                "{{\"method\":\"open_session\",\"version\":\"{}\"}}\n",
                env!("CARGO_PKG_VERSION")
            );
            if reader.get_mut().write_all(request.as_bytes()).await.is_ok() {
                let mut line = String::new();
                if reader.read_line(&mut line).await.is_ok()
                    && let Ok(answer) = serde_json::from_str::<serde_json::Value>(&line)
                    && answer["ok"] == false
                    && answer["error"]
                        .as_str()
                        .is_some_and(|error| error.contains("reload_error"))
                {
                    return;
                }
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "reload error did not appear at {}",
            socket_path.display()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}
