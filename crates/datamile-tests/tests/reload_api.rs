//! `POST /api/reload` reloads the configuration and manifest on demand.
//!
//! These tests edit `init.lua` and call the route directly, so they never wait
//! for the filesystem watcher's debounce.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket, WAIT, action_status};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// A reload adds a new Action and Filter, and the open `/ws` client receives
/// `CONFIG_UPDATE` so it can fetch the new snapshot from `GET /api/init`.
#[tokio::test]
async fn reload_adds_an_action_and_filter() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;

    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert_eq!(sessions["mpd"], json!({ "state": "disabled" }));
    assert!(
        !init["filters"]
            .as_array()
            .expect("filters")
            .contains(&json!("reload_filter"))
    );
    assert_eq!(
        action_status(&server, "reload_probe").await?,
        StatusCode::NOT_FOUND
    );

    let mut config = std::fs::read_to_string(env.config_path())?;
    config.push_str(
        "\nd.action(\"reload_probe\", { run = function(_ctx) return true end })\n\
         d.filter(\"reload_filter\", { reads = \"album.tags\", match = function(_tags) return true end })\n",
    );
    env.write_config(&config)?;

    let response = server.post_json("/api/reload", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await?;
    assert_eq!(body["status"], json!("ok"));

    let event: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(event["type"], json!("CONFIG_UPDATE"));
    assert!(event["revision"].as_u64().expect("revision") > 0);
    let snapshot: Value = server.get("/api/init").await?.json().await?;
    assert!(
        snapshot["actions"]
            .as_array()
            .expect("actions")
            .contains(&json!("reload_probe"))
    );
    assert!(snapshot.get("logic").is_none());
    assert!(
        snapshot["filters"]
            .as_array()
            .expect("filters")
            .contains(&json!("reload_filter"))
    );

    assert_ne!(
        action_status(&server, "reload_probe").await?,
        StatusCode::NOT_FOUND
    );

    drop(socket);
    server.shutdown().await
}

/// An invalid `init.lua` answers `500`, records `reload_error`, and keeps the
/// previous configuration serving.
#[tokio::test]
async fn invalid_config_returns_500_and_keeps_the_old_config() -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    assert_eq!(
        server
            .view_targets(&json!({ "media": "album" }))
            .await?
            .len(),
        1
    );
    assert_eq!(action_status(&server, "open_folder").await?, StatusCode::OK);

    env.write_config("d.config({")?;

    let response = server.post_json("/api/reload", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body: Value = response.json().await?;
    assert!(
        body["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "{body}"
    );

    let stream = tokio::net::UnixStream::connect(env.control_socket_path()).await?;
    let mut client = BufReader::new(stream);
    let open = format!(
        "{{\"method\":\"open_session\",\"version\":\"{}\"}}\n",
        env!("CARGO_PKG_VERSION")
    );
    client.get_mut().write_all(open.as_bytes()).await?;
    let mut line = String::new();
    client.read_line(&mut line).await?;
    let answer: Value = serde_json::from_str(&line)?;
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(
        answer["error"]
            .as_str()
            .is_some_and(|error| error.contains("reload_error")),
        "{answer}"
    );

    assert_eq!(
        server
            .view_targets(&json!({ "media": "album" }))
            .await?
            .len(),
        1
    );
    assert_eq!(action_status(&server, "open_folder").await?, StatusCode::OK);

    server.shutdown().await
}

/// A reload with an unusable MPD base keeps the old VM and config active.
///
/// The failure this catches is a reload that commits the new VM before the
/// MPD base resolves.
#[tokio::test]
async fn failed_mpd_base_reload_keeps_the_old_vm_and_config() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    env.write("library/blocker", "not a directory")?;
    let mut server = TestServer::start(&env).await?;
    let bad_dir = env.library().join("blocker").join("child");
    let config = std::fs::read_to_string(env.config_path())?
        .replace(
            "mpd = { enabled = false, music_directory = \"../library\" }",
            &format!(
                "mpd = {{ enabled = true, music_directory = \"{}\" }}",
                bad_dir.display()
            ),
        )
        .replace(
            "run = function(_ctx)\n        return true\n    end,",
            "run = function(_ctx)\n        error(\"new vm\")\n    end,",
        );
    env.write_config(&config)?;

    let response = server.post_json("/api/reload", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(action_status(&server, "open_folder").await?, StatusCode::OK);

    server.shutdown().await
}

/// A reload that changes the bound address answers `200` and stops the server.
/// The guard refuses an untrusted `Host` or `Origin` before the handler runs.
#[tokio::test]
async fn reload_guards_requests_and_stops_on_bind_change() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let denied_host = server
        .client()
        .post(server.url("/api/reload"))
        .header("host", "evil.example")
        .send()
        .await?;
    assert_eq!(denied_host.status(), StatusCode::FORBIDDEN);

    let denied_origin = server
        .client()
        .post(server.url("/api/reload"))
        .header("origin", "http://evil.example")
        .send()
        .await?;
    assert_eq!(denied_origin.status(), StatusCode::FORBIDDEN);

    let config = std::fs::read_to_string(env.config_path())?.replace(
        "server = { host = \"127.0.0.1\", port = 0 },",
        "server = { host = \"0.0.0.0\", port = 9001 },",
    );
    env.write_config(&config)?;

    let response = server.post_json("/api/reload", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await?;
    assert_eq!(body["status"], json!("ok"));

    server.wait_stopped(WAIT).await
}
