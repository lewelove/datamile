//! Target resolution over the live control socket.
//!
//! These tests drive the real daemon and control socket under one temporary
//! home, checking validation order, error identifiers, and the shared result.

use std::time::Duration;

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const ALBUM_A: &str = "Artist - A";
const ALBUM_B: &str = "Artist - B";

struct ControlClient {
    reader: BufReader<UnixStream>,
}

impl ControlClient {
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

    async fn answer(&mut self) -> Result<Value> {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(5), self.reader.read_line(&mut line))
            .await
            .expect("control answer timeout")?;
        Ok(serde_json::from_str(&line)?)
    }

    async fn open(&mut self) -> Result<()> {
        self.send(&json!({
            "method": "open_session",
            "version": VERSION
        }))
        .await?;
        let answer = self.answer().await?;
        anyhow::ensure!(answer["ok"] == true, "open_session failed: {answer}");
        Ok(())
    }

    async fn error(&mut self, request: &Value) -> Result<String> {
        self.send(request).await?;
        let answer = self.answer().await?;
        anyhow::ensure!(answer["ok"] == false, "{answer}");
        let object = answer.as_object().expect("JSON object");
        anyhow::ensure!(object.len() == 2, "error has extra keys: {answer}");
        Ok(answer["error"].as_str().expect("error text").to_string())
    }
}

async fn fixture() -> Result<(TestEnv, TestServer)> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    let server = TestServer::start(&env).await?;
    Ok((env, server))
}

/// A valid request returns distinct locks in first-reference order and targets
/// in request order with duplicates, 1-based lock indexes, and steps present
/// only when the request sent them.
///
/// This catches a resolver that drops duplicates, reorders locks, shifts
/// `lock_index`, or invents an empty `steps` field.
#[tokio::test]
async fn resolve_targets_returns_locks_and_targets_in_request_order() -> Result<()> {
    let (env, mut server) = fixture().await?;
    let mut client = ControlClient::connect(&env).await?;
    client.open().await?;

    client
        .send(&json!({
            "method": "resolve_targets",
            "name": "open_folder",
            "targets": [
                { "media": "album", "id": ALBUM_A },
                { "media": "album", "id": ALBUM_A, "steps": ["tags", "album"] },
                { "media": "album", "id": ALBUM_B, "steps": [] },
                { "media": "album", "id": ALBUM_A, "steps": [] },
            ]
        }))
        .await?;
    let answer = client.answer().await?;
    assert_eq!(answer["ok"], true, "{answer}");
    let locks = answer["locks"].as_array().expect("locks");
    assert_eq!(locks.len(), 2);
    assert_eq!(locks[0]["album"]["id"], json!(ALBUM_A));
    assert_eq!(locks[1]["album"]["id"], json!(ALBUM_B));
    assert_eq!(
        answer["targets"],
        json!([
            { "media": "album", "id": ALBUM_A, "lock_index": 1 },
            { "media": "album", "id": ALBUM_A, "steps": ["tags", "album"], "lock_index": 1 },
            { "media": "album", "id": ALBUM_B, "steps": [], "lock_index": 2 },
            { "media": "album", "id": ALBUM_A, "steps": [], "lock_index": 1 },
        ])
    );

    server.shutdown().await
}

/// Shape, action, media, target, and entity errors use their documented
/// identifiers and keep the session open.
///
/// This catches a control error that leaks HTTP status text, names the wrong
/// field, or closes a healthy session.
#[tokio::test]
async fn resolve_targets_errors_name_identifiers_and_keep_the_session() -> Result<()> {
    let (env, mut server) = fixture().await?;
    let mut client = ControlClient::connect(&env).await?;
    client.open().await?;

    let cases = [
        (
            json!({ "method": "resolve_targets", "targets": [] }),
            "name",
        ),
        (
            json!({ "method": "resolve_targets", "name": "missing", "targets": [] }),
            "missing",
        ),
        (
            json!({
                "method": "resolve_targets",
                "name": "open_folder",
                "targets": [{ "media": "movie", "id": ALBUM_A }]
            }),
            "movie",
        ),
        (
            json!({
                "method": "resolve_targets",
                "name": "open_folder",
                "targets": [{ "media": "album", "id": ALBUM_A, "steps": [0] }]
            }),
            "steps",
        ),
        (
            json!({
                "method": "resolve_targets",
                "name": "open_folder",
                "targets": [{ "media": "album", "id": "no-such-id" }]
            }),
            "no-such-id",
        ),
    ];

    for (request, expected) in cases {
        let error = client.error(&request).await?;
        assert!(error.contains(expected), "{request}: {error}");
        assert!(!error.contains("404"), "{request}: {error}");
    }

    // The session is still usable after every error.
    client
        .send(&json!({
            "method": "resolve_targets",
            "name": "open_folder",
            "targets": []
        }))
        .await?;
    let answer = client.answer().await?;
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["locks"], json!([]));
    assert_eq!(answer["targets"], json!([]));

    server.shutdown().await
}

/// A session keeps reading its pinned generation while a reload waits, and the
/// pinned request does not queue behind the pending writer.
///
/// This catches a session request that takes the commit gate again and waits
/// behind a reload that is waiting for the session to close.
#[tokio::test]
async fn resolve_targets_uses_the_pinned_generation_during_a_pending_reload() -> Result<()>
{
    let (env, mut server) = fixture().await?;
    let mut client = ControlClient::connect(&env).await?;
    client.open().await?;

    let mut config = std::fs::read_to_string(env.config_path())?;
    config.push_str("\nd.action(\"new_action\", { run = function(_ctx) end })\n");
    env.write_config(&config)?;
    let http = server.client().clone();
    let url = server.url("/api/reload");
    let reload = tokio::spawn(async move { http.post(url).send().await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    anyhow::ensure!(!reload.is_finished(), "reload must wait for the session");

    // The session still sees its old generation: the new action is unknown.
    let error = client
        .error(&json!({
            "method": "resolve_targets",
            "name": "new_action",
            "targets": []
        }))
        .await?;
    anyhow::ensure!(error.contains("new_action"), "{error}");

    client
        .send(&json!({
            "method": "resolve_targets",
            "name": "open_folder",
            "targets": [{ "media": "album", "id": ALBUM_A }]
        }))
        .await?;
    let answer = tokio::time::timeout(Duration::from_secs(5), client.answer())
        .await
        .expect("resolve_targets timed out behind the reload")?;
    anyhow::ensure!(answer["ok"] == true, "{answer}");

    drop(client);
    let response = tokio::time::timeout(Duration::from_secs(5), reload)
        .await
        .expect("reload timeout")??;
    anyhow::ensure!(response.status().is_success(), "reload failed");

    let mut fresh = ControlClient::connect(&env).await?;
    fresh.open().await?;
    fresh
        .send(&json!({
            "method": "resolve_targets",
            "name": "new_action",
            "targets": []
        }))
        .await?;
    let answer = fresh.answer().await?;
    anyhow::ensure!(answer["ok"] == true, "{answer}");

    server.shutdown().await
}
