//! HTTP routes against a real daemon: media listing, lock depth, identity,
//! reset, the NDJSON update stream, and the `Host`/`Origin`/CORS guard.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer, TestSocket};
use serde_json::{Value, json};

/// `GET /api/media` counts each indexed type, and `GET /api/media/{type}`
/// filters by id.
#[tokio::test]
async fn lists_media_types_and_items() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let types: Value = server.get("/api/media").await?.json().await?;
    assert_eq!(types["types"]["album"], json!(1));

    let items: Value = server
        .get("/api/media/album?q=Artist")
        .await?
        .json()
        .await?;
    assert_eq!(items[0]["id"], json!("Artist - A"));

    server.shutdown().await
}

/// `depth=0` drops the root's nodes, `depth=1` keeps track nodes, and `depth=2`
/// keeps their chapter children.
#[tokio::test]
async fn media_by_id_truncates_to_the_requested_depth() -> Result<()> {
    let env = TestEnv::new("nested_nodes")?;
    env.write("library/A/album.toml", "album = \"A\"\n")?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    env.copy_image("rgb_8x8.png", "library/A/disc1/cover.png")?;
    env.copy_image("rgb_8x8.png", "library/A/disc1/chapter1/art.png")?;
    let mut server = TestServer::start(&env).await?;

    let full: Value = server.get("/api/media/album/A").await?.json().await?;
    assert_eq!(
        full["album"]["nodes"]["track"][0]["nodes"]["chapter"][0]["tags"]["title"],
        json!("chapter1")
    );

    let depth_zero: Value = server
        .get("/api/media/album/A?depth=0")
        .await?
        .json()
        .await?;
    assert!(depth_zero["album"].get("nodes").is_none());

    let depth_one: Value = server
        .get("/api/media/album/A?depth=1")
        .await?
        .json()
        .await?;
    assert_eq!(
        depth_one["album"]["nodes"]["track"][0]["tags"]["title"],
        json!("disc1")
    );
    assert!(
        depth_one["album"]["nodes"]["track"][0]
            .get("nodes")
            .is_none()
    );

    let depth_two: Value = server
        .get("/api/media/album/A?depth=2")
        .await?
        .json()
        .await?;
    assert_eq!(
        depth_two["album"]["nodes"]["track"][0]["nodes"]["chapter"][0]["tags"]["title"],
        json!("chapter1")
    );

    server.shutdown().await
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
    assert_eq!(body["ui_state"], json!({}));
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

    let types: Value = server.get("/api/media").await?.json().await?;
    assert_eq!(types["types"]["album"], json!(1));

    server.shutdown().await
}

/// A scope that matches no entity fails the pass, and the stream still ends
/// with `Finished` so the CLI reports the failure.
#[tokio::test]
async fn update_stream_reports_a_failing_scope() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let events = server
        .post_ndjson(
            "/api/update",
            &json!({ "path": env.path("library/missing").to_string_lossy() }),
        )
        .await?;

    assert_eq!(events[0]["event"], json!("failed"));
    assert_eq!(events.last().expect("finished")["event"], json!("finished"));
    assert_eq!(events.last().expect("finished")["failed"], json!(1));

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

/// A malformed playback parameter is refused at the HTTP boundary.
///
/// Before, a value that did not parse became "no value", so `start=nope`
/// played the whole album without a word.
#[tokio::test]
async fn playback_slice_parameters_are_validated() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    for (endpoint, query) in [
        ("play", "start=nope"),
        ("play", "count=nope"),
        ("play", "offset=nope"),
        ("queue", "start=nope"),
        ("queue", "count=nope"),
        ("queue", "offset=nope"),
    ] {
        let response = server
            .client()
            .post(server.url(&format!("/api/media/album/{endpoint}/a?{query}")))
            .send()
            .await?;

        assert_eq!(
            response.status(),
            reqwest::StatusCode::BAD_REQUEST,
            "{endpoint} with '{query}' must be refused"
        );
    }

    let valid = server
        .client()
        .post(server.url("/api/media/album/play/a?start=0&count=1&offset=0"))
        .send()
        .await?;
    assert_eq!(valid.status(), reqwest::StatusCode::OK);

    server.shutdown().await
}

/// `/api/playback/current` is empty before MPD reports a file.
#[tokio::test]
async fn current_playback_is_empty_without_mpd() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let body: Value = server.get("/api/playback/current").await?.json().await?;
    assert_eq!(body["file"], json!(""));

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

    let album: Value = server.get("/api/media/album/Dune").await?.json().await?;
    assert_eq!(album["album"]["id"], json!("Dune"));

    let book: Value = server.get("/api/media/book/Dune").await?.json().await?;
    assert_eq!(book["book"]["id"], json!("Dune"));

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
