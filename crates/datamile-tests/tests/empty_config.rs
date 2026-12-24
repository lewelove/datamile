//! An empty `init.lua` with no media roots boots and serves an empty INIT
//! skeleton. Queries return empty results instead of guessing a Media type.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// A config with no media roots that still keeps every write inside the temp
/// tree, so a test never touches the real cache or state directory.
const EMPTY_CONFIG: &str = "
d.config({
    storage = { cache = \"../cache\", state = \"../state\" },
    server = { host = \"127.0.0.1\", port = 0 },
    mpd = { enabled = false },
})
";

/// An empty config, its server and one connected WebSocket client.
struct EmptyServer {
    /// Kept alive so the temp dirs outlive the server.
    #[allow(dead_code, reason = "the test env owns the temp dirs the server reads")]
    env: TestEnv,
    server: TestServer,
    socket: TestSocket,
}

/// Boots an empty config and connects one WebSocket client.
async fn empty_server() -> Result<EmptyServer> {
    let env = TestEnv::blank()?;
    env.write_config(EMPTY_CONFIG)?;
    let server = TestServer::start(&env).await?;
    let socket = TestSocket::connect(&server).await?;

    Ok(EmptyServer {
        env,
        server,
        socket,
    })
}

/// A config with no `d.media` still starts the daemon and answers `/ws`.
#[tokio::test]
async fn empty_config_boots_and_serves_an_empty_init_skeleton() -> Result<()> {
    let mut boot = empty_server().await?;

    let init: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    let sessions: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert_eq!(sessions["mpd"], Value::Null);
    assert_eq!(init["media"], json!([]));
    assert_eq!(init["filters"], json!([]));
    assert_eq!(init["orders"], json!([]));
    assert_eq!(init["facets"], json!({}));
    assert_eq!(init["presets"], json!({}));
    assert_eq!(init["actions"], json!([]));
    assert_eq!(init["ui_state"], json!({}));
    assert!(init["revision"].is_u64());
    assert!(init.get("logic").is_none());
    assert!(init.get("manifest").is_none());

    drop(boot.socket);
    boot.server.shutdown().await
}

/// A fresh state dir holds no `state.json`, so INIT carries `{}` and the web
/// app applies its own defaults. A saved update still lands on disk and comes
/// back on the next connection. This catches the server inventing a layout the
/// interface did not ask for, and a save that never reaches the next INIT.
#[tokio::test]
async fn a_fresh_boot_sends_an_empty_ui_state() -> Result<()> {
    let mut boot = empty_server().await?;

    let init: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(init["ui_state"], json!({}));
    let sessions: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert_eq!(sessions["mpd"], Value::Null);
    assert!(
        !boot.env.path("state/state.json").exists(),
        "booting must not write a state file"
    );

    let saved = boot
        .server
        .post_json("/api/state", &json!({ "sidebarWidth": 300 }))
        .await?;
    assert_eq!(saved.status(), StatusCode::OK);
    assert_eq!(
        boot.env.read_json("state/state.json")?["sidebarWidth"],
        json!(300)
    );

    let mut socket = TestSocket::connect(&boot.server).await?;
    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(init["ui_state"], json!({ "sidebarWidth": 300 }));
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert_eq!(sessions["mpd"], Value::Null);

    drop(socket);
    drop(boot.socket);
    boot.server.shutdown().await
}

/// `/api/state` merges one JSON object into the saved state. A body that is
/// not an object cannot be merged, so it is a `400` instead of a claim that it
/// was saved.
#[tokio::test]
async fn a_non_object_state_body_is_refused() -> Result<()> {
    let mut boot = empty_server().await?;

    let refused = boot.server.post_json("/api/state", &json!([1, 2])).await?;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);

    drop(boot.socket);
    boot.server.shutdown().await
}

/// A View against a config with no media returns no rows, and a set that
/// names an undeclared Media type is a `400`.
#[tokio::test]
async fn view_on_an_empty_config_returns_no_rows() -> Result<()> {
    let mut boot = empty_server().await?;

    // The server sends INIT before it answers any request.
    let init: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    let sessions: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert_eq!(sessions["mpd"], Value::Null);

    let response = boot.server.post_json("/api/view", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.json::<Value>().await?, json!({ "targets": [] }));

    let unknown = boot
        .server
        .post_json("/api/view", &json!({ "predicate": { "media": "album" } }))
        .await?;
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);

    drop(boot.socket);
    boot.server.shutdown().await
}
