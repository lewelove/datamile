//! An empty `init.lua` with no media roots boots and serves an empty INIT
//! skeleton. Queries that name no media type return empty results instead of
//! guessing one.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket};
use serde_json::{Value, json};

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
    env.write_config("")?;
    let server = TestServer::start(&env).await?;
    let socket = TestSocket::connect(&server).await?;

    Ok(EmptyServer {
        env,
        server,
        socket,
    })
}

/// A config with no `d.media.root` still starts the daemon and answers `/ws`.
#[tokio::test]
async fn empty_config_boots_and_serves_an_empty_init_skeleton() -> Result<()> {
    let mut boot = empty_server().await?;

    let init: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    assert_eq!(init["media"], json!({}));
    assert_eq!(init["shelves"], json!({}));
    assert_eq!(init["manifest"]["libraries"], json!({}));

    drop(boot.socket);
    boot.server.shutdown().await
}

/// A query that omits `media_type` against a config with no matching library
/// or shelf returns an empty result and names no media type.
#[tokio::test]
async fn queries_without_a_media_type_return_empty_results() -> Result<()> {
    let mut boot = empty_server().await?;

    // The server sends INIT before it answers any request.
    let init: Value = serde_json::from_str(&boot.socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));

    let requests = [
        json!({ "type": "VIEW_REQUEST", "library": "library" }),
        json!({ "type": "SHELF_REQUEST", "shelf": "recent" }),
        json!({ "type": "GROUP_REQUEST", "library": "library", "key": "genre" }),
    ];

    for request in requests {
        boot.socket.send_text(&request.to_string()).await?;
        let response: Value = serde_json::from_str(&boot.socket.next_text().await?)?;

        assert_eq!(response["media_type"], Value::Null, "{request}");
        let empty = match response["type"].as_str() {
            Some("VIEW_DATA" | "SHELF_DATA") => response["ids"] == json!([]),
            Some("GROUP_RESULT") => response["result"] == json!([]),
            other => panic!("unexpected response type: {other:?}"),
        };
        assert!(empty, "{request}: {response}");
    }

    drop(boot.socket);
    boot.server.shutdown().await
}
