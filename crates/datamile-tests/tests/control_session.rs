//! Session lease and shutdown behavior of the live control socket.
//!
//! These tests run an in-process daemon with one temporary home, so they can
//! observe reload waiting and shutdown cleanup without process races.

use std::time::Duration;

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");
const WAIT: Duration = Duration::from_secs(5);

fn config() -> &'static str {
    r#"
d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false },
})
d.action("probe", { run = function(_ctx) end })
"#
}

async fn open_session(env: &TestEnv) -> Result<BufReader<UnixStream>> {
    let stream = UnixStream::connect(env.control_socket_path()).await?;
    let mut reader = BufReader::new(stream);
    let request =
        format!("{{\"method\":\"open_session\",\"version\":\"{CLI_VERSION}\"}}\n");
    reader.get_mut().write_all(request.as_bytes()).await?;
    reader.get_mut().flush().await?;
    let mut line = String::new();
    let read = reader.read_line(&mut line).await?;
    anyhow::ensure!(read > 0, "no open_session answer");
    let answer: serde_json::Value = serde_json::from_str(&line)?;
    anyhow::ensure!(answer["ok"] == true, "open_session failed: {answer}");

    Ok(reader)
}

async fn snapshot_has_action(server: &TestServer, action: &str) -> bool {
    let Ok(response) = server.get("/api/init").await else {
        return false;
    };
    let Ok(body) = response.json::<serde_json::Value>().await else {
        return false;
    };
    body["actions"]
        .as_array()
        .is_some_and(|actions| actions.contains(&serde_json::json!(action)))
}

/// A watcher reload commits the new action after an open control session
/// closes.
///
/// This catches a closed session that leaves the commit gate held.
#[tokio::test]
async fn reload_commits_after_an_open_session_closes() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(config())?;
    let mut server = TestServer::start(&env).await?;
    let session = open_session(&env).await?;

    let next = format!(
        "{}\nd.action(\"reload_probe\", {{ run = function(_ctx) end }})\n",
        config()
    );
    env.write_config(&next)?;

    drop(session);
    server
        .wait_until(WAIT, || async {
            snapshot_has_action(&server, "reload_probe").await
        })
        .await?;

    server.shutdown().await
}

/// Shutdown closes an open session connection, waits for control work, and
/// unlinks the control socket.
///
/// This catches a shutdown that leaves the socket file or hangs on an idle
/// control connection.
#[tokio::test]
async fn shutdown_closes_sessions_and_unlinks_the_socket() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(config())?;
    let mut server = TestServer::start(&env).await?;
    let socket = env.control_socket_path();
    anyhow::ensure!(socket.exists(), "the control socket must exist at startup");
    let mut session = open_session(&env).await?;

    server.shutdown().await?;

    anyhow::ensure!(!socket.exists(), "shutdown must unlink the control socket");
    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(WAIT, session.read(&mut byte))
        .await
        .expect("client close timeout")?;
    anyhow::ensure!(read == 0, "shutdown must close the session socket");

    Ok(())
}
