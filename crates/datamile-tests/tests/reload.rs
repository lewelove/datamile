//! Configuration reload through the watcher.
//!
//! These tests edit `init.lua` and wait for the observable reload result.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket, WAIT, action_status};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// A config edit adds a new Action and Filter, and the open `/ws` client
/// receives `CONFIG_UPDATE` so it can fetch the new snapshot from `GET /api/init`.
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

    let text = tokio::time::timeout(WAIT, socket.next_text())
        .await
        .expect("CONFIG_UPDATE timeout")?;
    let event: Value = serde_json::from_str(&text)?;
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

/// An invalid `init.lua` records `reload_error` for control sessions and keeps
/// the previous configuration serving.
#[tokio::test]
async fn invalid_config_records_reload_error_and_keeps_the_old_config() -> Result<()> {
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
    server.wait_for_reload_error(WAIT).await?;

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

    server.wait_for_reload_error(WAIT).await?;
    assert_eq!(action_status(&server, "open_folder").await?, StatusCode::OK);

    server.shutdown().await
}
