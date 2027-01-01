//! Control-socket update requests against a live daemon.
//!
//! These tests check the update protocol shapes, job failures, config path
//! checks, queue isolation, and the release of the commit gate.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use datamile_tests::{ControlUpdate, TestEnv, TestServer, WAIT};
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

    async fn send(&mut self, value: &impl serde::Serialize) -> Result<()> {
        let mut bytes = serde_json::to_vec(value)?;
        bytes.push(b'\n');
        self.reader.get_mut().write_all(&bytes).await?;
        self.reader.get_mut().flush().await?;
        Ok(())
    }

    async fn send_update(&mut self, update: ControlUpdate) -> Result<()> {
        self.send(&update).await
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

fn remove_optional_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

async fn snapshot_has_action(server: &TestServer, action: &str) -> bool {
    let Ok(response) = server.get("/api/init").await else {
        return false;
    };
    let Ok(body) = response.json::<Value>().await else {
        return false;
    };
    body["actions"]
        .as_array()
        .is_some_and(|actions| actions.contains(&json!(action)))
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

    client.send_update(ControlUpdate::forcing()).await?;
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

/// Integer jobs outside the machine range answer one error object, start no
/// pass, and close the connection.
///
/// The failure this catches is a range error that starts a pass or closes
/// without one error object.
#[tokio::test]
async fn control_update_jobs_range_sends_error_objects() -> Result<()> {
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
            .send_update(ControlUpdate::preserving().with_jobs(jobs.parse::<i64>()?))
            .await?;
        let error = client.error().await?;
        assert!(error.contains("jobs"), "{error}");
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
        .send_update(
            ControlUpdate::preserving().with_config_path(other.display().to_string()),
        )
        .await?;
    let error = mismatched.error().await?;
    assert!(error.contains(&committed.display().to_string()), "{error}");
    assert!(error.contains(&other.display().to_string()), "{error}");
    mismatched.expect_closed().await?;

    let config = std::fs::read_to_string(env.config_path())?;
    env.write_config(&format!(
        "{config}\nd.action(\"gate_probe\", {{ run = function(_ctx) end }})\n"
    ))?;
    server
        .wait_until(WAIT, || async {
            snapshot_has_action(&server, "gate_probe").await
        })
        .await?;

    let mut matched = RawClient::connect(&env).await?;
    matched
        .send_update(
            ControlUpdate::forcing().with_config_path(committed.display().to_string()),
        )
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
    server.wait_for_reload_error(WAIT).await?;

    let mut client = RawClient::connect(&env).await?;
    client.send_update(ControlUpdate::preserving()).await?;
    let error = client.error().await?;
    assert!(error.contains("reload_error"), "{error}");
    client.expect_closed().await?;

    env.write_config(&good)?;
    server
        .wait_until(WAIT, || async {
            server
                .control_update(ControlUpdate::preserving())
                .await
                .is_ok()
        })
        .await?;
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
    remove_optional_file(&marker)?;

    let mut first = RawClient::connect(&env).await?;
    first.send_update(ControlUpdate::forcing()).await?;
    wait_for_file(&marker).await?;

    let mut failing = RawClient::connect(&env).await?;
    failing
        .send_update(
            ControlUpdate::forcing()
                .with_jobs(1)
                .with_config_path(env.path("wrong/init.lua").display().to_string()),
        )
        .await?;
    let mut valid = RawClient::connect(&env).await?;
    valid.send_update(ControlUpdate::preserving()).await?;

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

    let first_events = first.events().await?;
    assert_eq!(
        first_events.last().expect("first finished")["event"],
        json!("finished"),
        "{first_events:?}"
    );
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
    remove_optional_file(&started)?;
    remove_optional_file(&ended)?;

    let mut client = RawClient::connect(&env).await?;
    client.send_update(ControlUpdate::forcing()).await?;

    wait_for_file(&started).await?;

    server.shutdown().await?;
    assert!(
        ended.exists(),
        "shutdown returned before the update pass finished"
    );
    Ok(())
}

fn slow_album_env(sleep: &str) -> Result<(TestEnv, std::path::PathBuf)> {
    let env = TestEnv::blank()?;
    let log = env.path("pass-sequence.txt");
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
local function mark(text)
    local file = assert(io.open("{log}", "a"))
    file:write(text .. "\n")
    file:close()
end
local album = d.media("album", {{
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(_ctx)
        mark("start")
        d.system({{ "sleep", "{sleep}" }})
        mark("end")
        return "A"
    end,
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
album.tag("albumartist", function() return "Artist" end)
"#,
        log = log.display(),
    );
    env.write_config(&init)?;
    Ok((env, log))
}

/// Two queued passes run one after the other, each with its own callback and
/// force mode; the slow compile hook never overlaps another pass.
///
/// The failure this catches is a second pass entering the slot while the first
/// pass still runs.
#[tokio::test]
async fn control_updates_use_one_slot_without_overlapping() -> Result<()> {
    let (env, log) = slow_album_env("0.4")?;
    let mut server = TestServer::start(&env).await?;
    remove_optional_file(&log)?;

    let mut first = RawClient::connect(&env).await?;
    first.send_update(ControlUpdate::forcing()).await?;
    wait_for_file(&log).await?;

    let mut second = RawClient::connect(&env).await?;
    second.send_update(ControlUpdate::forcing()).await?;

    let first_events = first.events().await?;
    let second_events = second.events().await?;
    assert_eq!(first_events[0]["event"], json!("started"));
    assert_eq!(
        first_events.last().expect("first finished")["event"],
        json!("finished")
    );
    assert_eq!(second_events[0]["event"], json!("started"));
    assert_eq!(
        second_events.last().expect("second finished")["event"],
        json!("finished")
    );
    assert_eq!(
        std::fs::read_to_string(&log)?,
        "start\nend\nstart\nend\n",
        "passes must not overlap"
    );

    server.shutdown().await
}

/// A control client that closes its connection does not stop the pass or the
/// daemon log.
///
/// The failure this catches is a pass that stops or leaves the daemon unable
/// to serve after its client goes away.
#[tokio::test]
async fn control_client_close_does_not_stop_the_pass() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let mut client = RawClient::connect(&env).await?;
    client.send_update(ControlUpdate::forcing()).await?;
    drop(client);

    server
        .wait_until(Duration::from_secs(5), || async {
            env.path("library/A/album.lock.json").exists()
        })
        .await?;
    server
        .wait_until(Duration::from_secs(5), || async {
            server
                .client()
                .get(server.url("/api/init"))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success())
        })
        .await?;
    server.shutdown().await
}

/// A watcher pass that waits before a later control request takes the single
/// pass slot first, so the later request sees the clean state it produced.
///
/// The failure this catches is a waiting control request that jumps ahead of
/// an earlier watcher pass.
#[tokio::test]
async fn watcher_pass_waiting_before_control_update_runs_first() -> Result<()> {
    let (env, log) = slow_album_env("0.7")?;
    let mut server = TestServer::start(&env).await?;
    std::fs::write(&log, "")?;

    let mut first = RawClient::connect(&env).await?;
    first.send_update(ControlUpdate::forcing()).await?;
    server
        .wait_until(Duration::from_secs(5), || async {
            std::fs::read_to_string(&log).is_ok_and(|text| text.contains("start"))
        })
        .await?;

    env.write(
        "library/A/album.toml",
        "album = \"A changed\"\nalbumartist = \"Artist\"\n",
    )?;
    tokio::time::sleep(Duration::from_millis(350)).await;

    let mut second = RawClient::connect(&env).await?;
    second.send_update(ControlUpdate::preserving()).await?;

    let first_events = first.events().await?;
    let second_events = second.events().await?;
    assert_eq!(
        first_events.last().expect("first finished")["event"],
        json!("finished"),
        "{first_events:?}"
    );
    let started = &second_events[0];
    assert_eq!(started["event"], json!("started"), "{second_events:?}");
    assert_eq!(
        started["dirty"],
        json!(0),
        "the watcher pass must run before the later control request: {second_events:?}"
    );

    server.shutdown().await
}

fn compiled_roots(events: &[Value]) -> Vec<(String, String)> {
    let mut roots: Vec<(String, String)> = events
        .iter()
        .filter_map(|event| {
            let kind = event["event"].as_str()?;
            if !matches!(kind, "added" | "updated" | "unchanged") {
                return None;
            }
            Some((
                event["media_type"].as_str()?.to_string(),
                event["dir"].as_str()?.to_string(),
            ))
        })
        .collect();
    roots.sort();
    roots
}

/// A control update pass covers every discovered root across Media types, and
/// a later preserving pass is clean.
///
/// The failure this catches is a pass that drops a root of another Media type
/// or reports a failure on a clean pass.
#[tokio::test]
async fn control_update_covers_every_discovered_root() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    env.write(
        "library/A/album.toml",
        "album = \"Album A\"\nalbumartist = \"Artist\"\n",
    )?;
    env.write("library/A/book.toml", "title = \"Book A\"\n")?;
    env.write(
        "library/B/album.toml",
        "album = \"Album B\"\nalbumartist = \"Artist\"\n",
    )?;
    let dir_a = env
        .path("library/A")
        .canonicalize()?
        .to_string_lossy()
        .into_owned();
    let dir_b = env
        .path("library/B")
        .canonicalize()?
        .to_string_lossy()
        .into_owned();
    let mut server = TestServer::start(&env).await?;

    let events = server.control_update(ControlUpdate::forcing()).await?;
    assert_eq!(
        compiled_roots(&events),
        vec![
            ("album".to_string(), dir_a.clone()),
            ("album".to_string(), dir_b.clone()),
            ("book".to_string(), dir_a),
        ]
    );

    let events = server.control_update(ControlUpdate::preserving()).await?;
    assert_eq!(events.last().expect("finished")["event"], json!("finished"));
    assert_eq!(events.last().expect("finished")["failed"], json!(0));

    server.shutdown().await
}

/// A control update streams every root event and `finished` when one pass
/// emits more events than a small bounded queue would hold.
///
/// The failure this catches is a control stream that drops events or closes
/// early under a fast pass.
#[tokio::test]
async fn control_update_streams_more_events_than_queue_capacity() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    for index in 0..150 {
        env.add_album(&format!("A{index:03}"), &["01.flac"])?;
    }
    let mut server = TestServer::start(&env).await?;

    let events = server.control_update(ControlUpdate::forcing()).await?;

    assert_eq!(
        events
            .iter()
            .filter(|event| event["event"] == json!("unchanged"))
            .count(),
        150,
        "{events:?}"
    );
    let last = events.last().expect("finished event");
    assert_eq!(last["event"], json!("finished"), "{last}");

    server.shutdown().await
}
