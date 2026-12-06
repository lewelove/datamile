//! The daemon runs one Lua VM. A config reload, a hot-reload event and a batch
//! of action targets all reuse it, so the top-level config is not evaluated
//! again for every entity, event or target.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use serde_json::{Value, json};

const WAIT: Duration = Duration::from_secs(5);

/// The schema every test in this file boots.
///
/// `INIT_RUNS` counts how often the top-level config ran on the VM that serves
/// actions. `RUNS` counts action runs on that same VM. Both reach the caller
/// through the error the action raises.
const INIT: &str = r#"
d.config({
    storage = { cache = "../cache", state = "../state" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})

INIT_RUNS = (INIT_RUNS or 0) + 1
RUNS = 0

local album = d.media.root("album", {
    init = "../library",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.albumartist .. " - " .. ctx.tags.album end,
})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
album.tag("albumartist", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").albumartist
end)

d.action("probe", {
    run = function(_ctx)
        RUNS = RUNS + 1
        error("runs " .. RUNS .. " init " .. INIT_RUNS)
    end
})
"#;

/// Runs `probe` over `dirs` on the daemon and returns each target's error.
async fn probe(server: &TestServer, dirs: &[PathBuf]) -> Result<Vec<String>> {
    let dirs: Vec<String> = dirs
        .iter()
        .map(|dir| dir.to_string_lossy().into_owned())
        .collect();

    let response = server
        .post_json(
            "/api/x",
            &json!({
                "name": "probe",
                "media": "album",
                "dirs": dirs,
                "execute": true,
            }),
        )
        .await?;
    let body: Value = response.json().await?;

    Ok(body["runs"]
        .as_array()
        .expect("runs")
        .iter()
        .map(|run| run["error"].as_str().unwrap_or("").to_string())
        .collect())
}

async fn album_count(server: &TestServer) -> Result<u64> {
    let types: Value = server.get("/api/media").await?.json().await?;
    Ok(types["types"]["album"].as_u64().unwrap_or(0))
}

async fn boot(env: &TestEnv) -> Result<TestServer> {
    env.write_config(INIT)?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    env.add_album("C", &["01.flac"])?;
    TestServer::start(env).await
}

/// One `POST /api/x` batch runs every target on the one VM, so the action's
/// own counter climbs across the targets. A fresh VM per target would report
/// `runs 1` every time.
#[tokio::test]
async fn a_multi_dir_batch_runs_on_one_vm() -> Result<()> {
    let env = TestEnv::blank()?;
    let mut server = boot(&env).await?;

    let dirs = ["A", "B", "C"].map(|name| env.library().join(name));
    let errors = probe(&server, &dirs).await?;

    assert_eq!(errors.len(), 3, "one result per target");
    for (index, error) in errors.iter().enumerate() {
        let expected = format!("runs {} init 1", index + 1);
        assert!(error.contains(&expected), "target {index}: {error}");
    }

    server.shutdown().await
}

/// A hot-reload event runs a pass, not a config reload, so the action VM and
/// its counter survive it. A VM opened per event would reset the counter.
#[tokio::test]
async fn a_watch_event_does_not_reload_the_action_vm() -> Result<()> {
    let env = TestEnv::blank()?;
    let mut server = boot(&env).await?;

    let first = probe(&server, &[env.library().join("A")]).await?;
    assert!(first[0].contains("runs 1"), "{}", first[0]);

    // A pasted album is the signal that the watcher's pass finished.
    env.add_album("D", &["01.flac"])?;
    server
        .wait_until(WAIT, || async {
            album_count(&server).await.unwrap_or(u64::MAX) == 4
        })
        .await?;

    let second = probe(&server, &[env.library().join("A")]).await?;
    assert!(second[0].contains("runs 2 init 1"), "{}", second[0]);

    server.shutdown().await
}

/// A config reload swaps the VM exactly once. The manifest is re-evaluated for
/// every indexed entity, and that must not evaluate the top-level config again,
/// so both counters read `1`.
#[tokio::test]
async fn a_config_reload_evaluates_the_config_once() -> Result<()> {
    let env = TestEnv::blank()?;
    let mut server = boot(&env).await?;

    let mut init = std::fs::read_to_string(env.config_path())?;
    init.push_str(
        "\nd.action(\"reload_probe\", { label = \"Probe\", run = function(_ctx) return true end })\n",
    );
    env.write_config(&init)?;

    // The new action is the signal that the reload finished.
    server
        .wait_until(WAIT, || async {
            server
                .post_json(
                    "/api/x",
                    &json!({ "name": "reload_probe", "execute": false }),
                )
                .await
                .is_ok_and(|response| response.status() != reqwest::StatusCode::NOT_FOUND)
        })
        .await?;

    let errors = probe(&server, &[env.library().join("A")]).await?;
    assert!(errors[0].contains("runs 1 init 1"), "{}", errors[0]);

    server.shutdown().await
}
