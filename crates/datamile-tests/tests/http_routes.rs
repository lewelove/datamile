//! HTTP routes against a real daemon: the init snapshot, identity, reset,
//! the NDJSON update stream, and the `Host`/`Origin`/CORS guard.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket};
use serde_json::{Value, json};

async fn json_error(
    response: reqwest::Response,
) -> Result<(reqwest::StatusCode, String)> {
    let status = response.status();
    let body: Value = response.json().await?;
    let error = body["error"].as_str().expect("error field").to_string();
    Ok((status, error))
}

async fn update_events(server: &TestServer, body: &Value) -> Result<Vec<Value>> {
    let response = server.post_json("/api/update", body).await?;
    let status = response.status();
    assert_eq!(status, reqwest::StatusCode::OK, "{body}");
    let text = response.text().await?;
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(Into::into))
        .collect()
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

/// `GET /api/init` returns the same snapshot fields as the socket bootstrap.
/// This catches missing fields or entity data in the HTTP snapshot.
#[tokio::test]
async fn init_route_returns_the_snapshot() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let body: Value = server.get("/api/init").await?.json().await?;
    assert!(body["revision"].is_u64());
    assert_eq!(body["media"], json!(["album"]));
    assert_eq!(body["filters"], json!(["owned"]));
    assert_eq!(body["orders"], json!(["alpha"]));
    assert_eq!(body["facets"], json!({ "genre": ["Rock"] }));
    assert_eq!(body["presets"], json!({}));
    assert_eq!(
        body["actions"],
        json!(["fail", "open_album", "open_folder", "record"])
    );
    assert!(body.get("type").is_none());

    server.shutdown().await
}

/// `/api/identity` names the served config and its version, which is what the
/// CLI compares before it delegates.
#[tokio::test]
async fn identity_reports_the_config_and_version() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let body: Value = server.get("/api/identity").await?.json().await?;
    let expected = env.config_path().canonicalize()?;

    assert_eq!(
        body["config_path"].as_str().expect("config path"),
        expected.to_string_lossy()
    );
    assert!(
        body["version"]
            .as_str()
            .is_some_and(|version| !version.is_empty())
    );
    assert_eq!(body["reload_error"], json!(null));

    server.shutdown().await
}

/// `POST /api/reset` rebuilds the index from the stored Locks.
/// This catches a reset that leaves the old index serving.
#[tokio::test]
async fn reset_rebuilds_the_index() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let response = server.post_json("/api/reset", &json!({})).await?;
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    assert_eq!(
        server
            .view_targets(&json!({ "media": "album" }))
            .await?
            .len(),
        1
    );

    server.shutdown().await
}

/// The update route runs one forced pass over every discovered root across
/// Media types, and an empty body is a clean pass.
///
/// The failure this catches is a pass that drops a root of another Media type
/// or reports a failure on a clean pass.
#[tokio::test]
async fn update_route_covers_every_discovered_root() -> Result<()> {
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

    let events = update_events(&server, &json!({ "force": true })).await?;
    assert_eq!(
        compiled_roots(&events),
        vec![
            ("album".to_string(), dir_a.clone()),
            ("album".to_string(), dir_b.clone()),
            ("book".to_string(), dir_a),
        ]
    );

    let events = update_events(&server, &json!({})).await?;
    assert_eq!(events.last().expect("finished")["event"], json!("finished"));
    assert_eq!(events.last().expect("finished")["failed"], json!(0));

    server.shutdown().await
}

/// The update body carries only `force` and `jobs`. An unknown body field is
/// a wrong shape and fails 422 with a JSON error naming the field.
///
/// The failure this catches is a rejected valid body or an unknown field with
/// the wrong status or error text.
#[tokio::test]
async fn update_route_accepts_force_and_jobs_and_refuses_unknown_fields() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let accepted = server
        .post_json("/api/update", &json!({ "force": true, "jobs": 1 }))
        .await?;
    assert_eq!(accepted.status(), reqwest::StatusCode::OK);
    let stream = accepted.text().await?;
    assert!(stream.contains("\"finished\""), "{stream}");

    let refused = server
        .post_json("/api/update", &json!({ "extra": true, "force": true }))
        .await?;
    let (status, error) = json_error(refused).await?;
    assert_eq!(status, reqwest::StatusCode::UNPROCESSABLE_ENTITY);
    assert!(error.contains("extra"), "{error}");

    server.shutdown().await
}

/// Missing or non-JSON content types, malformed JSON, and wrong shapes keep
/// the standard JSON rejection codes with a JSON error body.
///
/// The failure this catches is a route that accepts a non-JSON body or returns
/// the wrong status for a body shape error.
#[tokio::test]
async fn update_route_keeps_standard_json_rejection_codes() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let missing_type = server
        .client()
        .post(server.url("/api/update"))
        .body("{}")
        .send()
        .await?;
    let (status, _) = json_error(missing_type).await?;
    assert_eq!(status, reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let non_json = server
        .client()
        .post(server.url("/api/update"))
        .header(reqwest::header::CONTENT_TYPE, "text/plain")
        .body("{}")
        .send()
        .await?;
    let (status, _) = json_error(non_json).await?;
    assert_eq!(status, reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let malformed = server
        .client()
        .post(server.url("/api/update"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body("{")
        .send()
        .await?;
    let (status, _) = json_error(malformed).await?;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);

    for body in [json!({ "jobs": "two" }), json!({ "force": "yes" })] {
        let wrong_shape = server.post_json("/api/update", &body).await?;
        let (status, _) = json_error(wrong_shape).await?;
        assert_eq!(status, reqwest::StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }

    server.shutdown().await
}

/// A forced pass streams one `Finished` line and leaves the lock on disk.
#[tokio::test]
async fn update_stream_runs_a_forced_pass() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let events = server
        .post_ndjson("/api/update", &json!({ "force": true }))
        .await?;

    assert!(
        events
            .iter()
            .any(|event| event["event"] == json!("started"))
    );
    assert_eq!(events.last().expect("finished")["event"], json!("finished"));
    assert!(env.read_lock("A", "album").is_ok());

    server.shutdown().await
}

/// The guard rejects a `Host` that could only come from DNS rebinding.
#[tokio::test]
async fn mutating_routes_require_an_allowed_host() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let evil = server
        .client()
        .post(server.url("/api/reset"))
        .header("host", "evil.com:8000")
        .send()
        .await?;
    assert_eq!(evil.status(), reqwest::StatusCode::FORBIDDEN);

    let allowed = server
        .client()
        .post(server.url("/api/reset"))
        .header("host", "localhost:8000")
        .send()
        .await?;
    assert_eq!(allowed.status(), reqwest::StatusCode::OK);

    server.shutdown().await
}

/// `server.allowed_origins` extends both the `Host` guard and the CORS policy.
#[tokio::test]
async fn configured_origins_reach_the_guard_and_the_cors_policy() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    let mut server = TestServer::start(&env).await?;

    let response = server
        .client()
        .post(server.url("/api/reset"))
        .header("host", "box.lan:8000")
        .header("origin", "https://box.lan:5173")
        .send()
        .await?;

    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .expect("cors header"),
        "https://box.lan:5173"
    );

    server.shutdown().await
}

/// Bare IPv4 and IPv6 literals in `server.allowed_origins` admit the Host
/// that names them and reach the CORS policy.
#[tokio::test]
async fn bare_address_literals_reach_the_guard_and_the_cors_policy() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    let init = std::fs::read_to_string(env.config_path())?.replace(
        "allowed_origins = { \"box.lan\", \"10.0.0.0/8\" }",
        "allowed_origins = { \"10.0.0.5\", \"[fd00::1]\" }",
    );
    env.write_config(&init)?;
    let mut server = TestServer::start(&env).await?;

    for host in ["10.0.0.5:8000", "[fd00::1]:8000"] {
        let response = server
            .client()
            .post(server.url("/api/reset"))
            .header("host", host)
            .send()
            .await?;
        assert_eq!(response.status(), reqwest::StatusCode::OK, "host {host}");
    }

    let response = server
        .client()
        .post(server.url("/api/reset"))
        .header("host", "10.0.0.5:8000")
        .header("origin", "http://10.0.0.5:5173")
        .send()
        .await?;
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .expect("cors header"),
        "http://10.0.0.5:5173"
    );

    server.shutdown().await
}

/// `Origin: null` and public origins are rejected on mutating routes.
#[tokio::test]
async fn mutating_routes_require_an_allowed_origin() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    for origin in ["null", "https://example.com"] {
        let response = server
            .client()
            .post(server.url("/api/reset"))
            .header("origin", origin)
            .send()
            .await?;
        assert_eq!(
            response.status(),
            reqwest::StatusCode::FORBIDDEN,
            "origin {origin}"
        );
    }

    server.shutdown().await
}

/// The same id under two media types resolves to each type's own lock.
#[tokio::test]
async fn same_id_resolves_per_media_type() -> Result<()> {
    let env = TestEnv::new("images")?;
    env.write("library/A/album.toml", "album = \"Dune\"\n")?;
    env.write("library/B/book.toml", "title = \"Dune\"\n")?;
    let mut server = TestServer::start(&env).await?;

    let album = server
        .post_view(&json!({
            "predicate": { "media": "album", "id": "Dune" },
            "branches": []
        }))
        .await?;
    assert_eq!(
        album["trees"]["album"]["Dune"]["album"]["id"],
        json!("Dune")
    );

    let book = server
        .post_view(&json!({
            "predicate": { "media": "book", "id": "Dune" },
            "branches": []
        }))
        .await?;
    assert_eq!(book["trees"]["book"]["Dune"]["book"]["id"], json!("Dune"));

    server.shutdown().await
}

/// `POST /api/reset` broadcasts a `CONFIG_UPDATE` with a higher revision, so
/// an open client knows to refresh its snapshot and actions.
/// This catches a reset that does not publish the snapshot or revision.
#[tokio::test]
async fn reset_broadcasts_the_snapshot_actions() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;

    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert!(
        init["actions"]
            .as_array()
            .expect("actions")
            .contains(&json!("open_folder"))
    );
    let revision = init["revision"].as_u64().expect("revision");

    let response = server.post_json("/api/reset", &json!({})).await?;
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let event: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(event["type"], json!("CONFIG_UPDATE"));
    assert!(event["revision"].as_u64().expect("revision") > revision);
    let snapshot: Value = server.get("/api/init").await?.json().await?;
    assert!(
        snapshot["actions"]
            .as_array()
            .expect("actions")
            .contains(&json!("open_album"))
    );
    assert!(snapshot.get("logic").is_none());

    drop(socket);
    server.shutdown().await
}
