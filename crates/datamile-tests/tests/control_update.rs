//! Control-socket update requests against a live daemon.
//!
//! These tests check the update protocol shapes, job failures, config path
//! checks, queue isolation, and the release of the commit gate.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct RawClient {
    reader: BufReader<UnixStream>,
}

impl RawClient {
    async fn connect(env: &TestEnv) -> Result<Self> {
        let stream = UnixStream::connect(env.control_socket_path()).await?;
        Ok(Self {
            reader: BufReader::new(stream),
        })
    }

    async fn send(&mut self, value: &Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(value)?;
        bytes.push(b'\n');
        self.reader.get_mut().write_all(&bytes).await?;
        self.reader.get_mut().flush().await?;
        Ok(())
    }

    async fn line(&mut self) -> Result<Option<String>> {
        let mut line = String::new();
        let read = tokio::time::timeout(
            Duration::from_secs(10),
            self.reader.read_line(&mut line),
        )
        .await
        .expect("control line timeout")?;
        Ok((read > 0).then_some(line))
    }

    async fn error(&mut self) -> Result<String> {
        let line = self.line().await?.expect("error object line");
        let answer: Value = serde_json::from_str(&line)?;
        anyhow::ensure!(answer["ok"] == false, "{answer}");
        let object = answer.as_object().expect("object");
        anyhow::ensure!(object.len() == 2, "error object keys: {answer}");
        Ok(answer["error"].as_str().expect("error text").to_string())
    }

    async fn events(&mut self) -> Result<Vec<Value>> {
        let mut events = Vec::new();
        while let Some(line) = self.line().await? {
            events.push(serde_json::from_str(&line)?);
        }
        Ok(events)
    }

    async fn expect_closed(&mut self) -> Result<()> {
        let mut byte = [0u8; 1];
        let read =
            tokio::time::timeout(Duration::from_secs(5), self.reader.read(&mut byte))
                .await??;
        anyhow::ensure!(read == 0, "connection must close");
        Ok(())
    }
}

async fn wait_for_file(path: &Path) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !path.exists() {
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "file {} did not appear",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(())
}

/// A fresh connection runs one update pass, streams events ending with
/// `finished`, and closes after the stream.
///
/// This catches an update connection that needs a session first, drops the
/// final event, or stays open after the pass.
#[tokio::test]
async fn control_update_streams_events_and_finishes() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    env.remove("library/A/album.lock.json").ok();
    let mut client = RawClient::connect(&env).await?;

    client
        .send(&json!({
            "method": "update",
            "version": VERSION,
            "force": true
        }))
        .await?;
    let events = client.events().await?;

    assert!(
        events
            .iter()
            .any(|event| event["event"] == json!("started")),
        "{events:?}"
    );
    let last = events.last().expect("finished event");
    assert_eq!(last["event"], json!("finished"), "{last}");
    assert_eq!(last["failed"], json!(0), "{last}");
    assert!(env.path("library/A/album.lock.json").exists());
    server.shutdown().await
}

/// Shape, field type, and version errors answer one error object and close.
///
/// This catches a request that queues before checking its envelope or reports
/// a version error as an update event.
#[tokio::test]
async fn control_update_shape_type_and_version_errors_close() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let cases = [
        (
            json!({ "method": "update", "version": VERSION, "extra": 1 }),
            "extra",
        ),
        (json!({ "method": "update" }), "version"),
        (
            json!({ "method": "update", "version": VERSION, "jobs": "two" }),
            "jobs",
        ),
        (
            json!({ "method": "update", "version": VERSION, "jobs": 1.5 }),
            "jobs",
        ),
        (json!({ "method": "update", "version": "0.0.0" }), "version"),
    ];

    for (request, expected) in cases {
        let mut client = RawClient::connect(&env).await?;
        client.send(&request).await?;
        let error = client.error().await?;
        assert!(error.contains(expected), "{request}: {error}");
        client.expect_closed().await?;
    }

    server.shutdown().await
}

/// Integer jobs outside the machine range produce the failure event stream
/// and start no pass.
///
/// This catches a range error answered as an error object or queued into a
/// pass that changes pending fields.
#[tokio::test]
async fn control_update_jobs_range_sends_failure_events() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    env.remove("library/A/album.lock.json").ok();
    let too_many =
        (std::thread::available_parallelism().map_or(1, std::num::NonZero::get) + 1)
            .to_string();

    for jobs in ["0".to_string(), too_many] {
        let mut client = RawClient::connect(&env).await?;
        client
            .send(&json!({
                "method": "update",
                "version": VERSION,
                "jobs": jobs.parse::<i64>()?
            }))
            .await?;
        let events = client.events().await?;
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0]["event"], json!("failed"), "{events:?}");
        assert!(
            events[0]["error"]
                .as_str()
                .is_some_and(|error| error.contains("jobs")),
            "{events:?}"
        );
        assert_eq!(events[1]["event"], json!("finished"), "{events:?}");
        assert_eq!(events[1]["failed"], json!(1), "{events:?}");
        client.expect_closed().await?;
    }

    assert!(
        !env.path("library/A/album.lock.json").exists(),
        "an out-of-range jobs request must start no pass"
    );
    server.shutdown().await
}

/// A config path mismatch names both paths, starts no pass, and releases the
/// commit gate; a matching path streams a pass.
///
/// This catches a failed control check that leaks the gate or leaves the
/// pending request in the queue.
#[tokio::test]
async fn control_update_config_path_match_and_mismatch() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let committed = env.config_path().canonicalize()?;
    let other = env.path("other/init.lua");

    let mut mismatched = RawClient::connect(&env).await?;
    mismatched
        .send(&json!({
            "method": "update",
            "version": VERSION,
            "config_path": other
        }))
        .await?;
    let error = mismatched.error().await?;
    assert!(error.contains(&committed.display().to_string()), "{error}");
    assert!(error.contains(&other.display().to_string()), "{error}");
    mismatched.expect_closed().await?;

    let response = server.post_json("/api/reload", &json!({})).await?;
    assert!(
        response.status().is_success(),
        "a failed control check must release the commit gate"
    );

    let mut matched = RawClient::connect(&env).await?;
    matched
        .send(&json!({
            "method": "update",
            "version": VERSION,
            "force": true,
            "config_path": committed
        }))
        .await?;
    let events = matched.events().await?;
    assert_eq!(
        events.last().expect("finished")["event"],
        json!("finished"),
        "{events:?}"
    );
    server.shutdown().await
}

/// A recorded reload error fails the control update with `reload_error`
/// before any pass starts, and releases the gate.
///
/// This catches a control update that ignores the daemon reload state.
#[tokio::test]
async fn control_update_reports_reload_error() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;
    let good = std::fs::read_to_string(env.config_path())?;
    env.write_config("d.config({")?;
    let response = server.post_json("/api/reload", &json!({})).await?;
    assert!(!response.status().is_success());

    let mut client = RawClient::connect(&env).await?;
    client
        .send(&json!({
            "method": "update",
            "version": VERSION
        }))
        .await?;
    let error = client.error().await?;
    assert!(error.contains("reload_error"), "{error}");
    client.expect_closed().await?;

    env.write_config(&good)?;
    let response = server.post_json("/api/reload", &json!({})).await?;
    assert!(response.status().is_success());
    server.shutdown().await
}

/// A failing queued control update does not change the pending pass scope,
/// force, or jobs contributed by another request.
///
/// This catches a control request folded into the pending pass before its
/// pass-start check runs.
#[tokio::test]
async fn control_update_failure_does_not_change_the_pending_pass() -> Result<()> {
    let env = TestEnv::blank()?;
    let marker = env.path("hook-ran.txt");
    env.write(
        "library/A/album.toml",
        "album = \"A\"\nalbumartist = \"Artist\"\n",
    )?;
    env.write("library/A/01.flac", "audio")?;
    let init = format!(
        r#"
d.config({{
    storage = {{ cache = "../cache" }},
    server = {{ host = "127.0.0.1", port = 0 }},
    mpd = {{ enabled = false }},
}})
local album = d.media("album", {{
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(_ctx)
        d.system({{ "sh", "-c", "touch '{}' && sleep 0.5" }})
        return "A"
    end,
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
album.tag("albumartist", function() return "Artist" end)
"#,
        marker.display()
    );
    env.write_config(&init)?;
    let mut server = TestServer::start(&env).await?;
    std::fs::remove_file(&marker).ok();

    let http = server.client().clone();
    let url = server.url("/api/update");
    let first = tokio::spawn(async move {
        http.post(url).json(&json!({ "force": true })).send().await
    });
    wait_for_file(&marker).await?;

    let mut failing = RawClient::connect(&env).await?;
    failing
        .send(&json!({
            "method": "update",
            "version": VERSION,
            "force": true,
            "jobs": 1,
            "config_path": env.path("wrong/init.lua")
        }))
        .await?;
    let mut valid = RawClient::connect(&env).await?;
    valid
        .send(&json!({
            "method": "update",
            "version": VERSION,
            "force": false
        }))
        .await?;

    let error = failing.error().await?;
    assert!(error.contains("config_path"), "{error}");
    let events = valid.events().await?;
    let started = events
        .iter()
        .find(|event| event["event"] == json!("started"))
        .expect("started event");
    assert_eq!(started["dirty"], json!(0), "{events:?}");
    assert_eq!(
        events.last().expect("finished")["event"],
        json!("finished"),
        "{events:?}"
    );

    let response = first.await??;
    let _ = response.text().await?;
    server.shutdown().await
}

/// Shutdown closes the control connection and waits for an in-flight update
/// pass to finish before the server stops.
///
/// This catches a daemon that exits while a control update still writes state.
#[tokio::test]
async fn shutdown_waits_for_a_running_control_update() -> Result<()> {
    let env = TestEnv::blank()?;
    let started = env.path("update-started.txt");
    let ended = env.path("update-ended.txt");
    env.write(
        "library/A/album.toml",
        "album = \"A\"\nalbumartist = \"Artist\"\n",
    )?;
    env.write("library/A/01.flac", "audio")?;
    let init = format!(
        r#"
d.config({{
    storage = {{ cache = "../cache" }},
    server = {{ host = "127.0.0.1", port = 0 }},
    mpd = {{ enabled = false }},
}})
local album = d.media("album", {{
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(_ctx)
        d.system({{ "sh", "-c", "touch '{}' && sleep 0.6 && touch '{}'" }})
        return "A"
    end,
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
album.tag("albumartist", function() return "Artist" end)
"#,
        started.display(),
        ended.display()
    );
    env.write_config(&init)?;
    let mut server = TestServer::start(&env).await?;
    std::fs::remove_file(&started).ok();
    std::fs::remove_file(&ended).ok();

    let mut client = RawClient::connect(&env).await?;
    client
        .send(&json!({
            "method": "update",
            "version": VERSION,
            "force": true
        }))
        .await?;

    wait_for_file(&started).await?;

    server.shutdown().await?;
    assert!(
        ended.exists(),
        "shutdown returned before the update pass finished"
    );
    Ok(())
}
