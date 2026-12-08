//! `POST /api/x` against a real daemon: target resolution from the in-memory
//! index, the run/delegate split, and every error status.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use reqwest::StatusCode;
use serde_json::{Value, json};

const ALBUM_A: &str = "Artist - A";
const ALBUM_B: &str = "Artist - B";

/// One `POST /api/x` call, with its status and body.
async fn run_action(server: &TestServer, body: &Value) -> Result<(StatusCode, Value)> {
    let response = server.post_json("/api/x", body).await?;
    let status = response.status();
    let body = response.json().await?;

    Ok((status, body))
}

/// The target key that names one entity root.
fn root(id: &str) -> Value {
    json!([id, ["album"]])
}

/// `execute: true` runs `run(ctx)` once over every target, and each target
/// resolves against the stored lock. This catches a resolver that reads disk
/// instead of the index, and a path walk that stops at the media envelope.
#[tokio::test]
async fn runs_once_over_root_node_tag_object_and_image_targets() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    env.copy_image("rgb_8x8.png", "library/A/cover.png")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "record",
            "targets": [
                [ALBUM_A, ["album"]],
                [ALBUM_A, ["album", "nodes", "track", 1]],
                [ALBUM_A, ["album", "tags", "album"]],
                [ALBUM_A, ["album", "objects", "info", "owned"]],
                [ALBUM_A, ["album", "images", "main", 1]],
            ],
            "execute": true
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "ok" }));
    assert_eq!(
        env.marker("record")?,
        "album|Artist - A|album|true\n\
         album|Artist - A|album.nodes.track.1|true\n\
         album|Artist - A|album.tags.album|true\n\
         album|Artist - A|album.objects.info.owned|true\n\
         album|Artist - A|album.images.main.1|true\n"
    );

    server.shutdown().await
}

/// `options` accepts a string list, `null`, or an omitted field. This catches a
/// request type that rejects one of the three shapes the spec allows.
#[tokio::test]
async fn accepts_options_as_a_list_null_or_omitted() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    for body in [
        json!({ "name": "open_folder", "targets": [root(ALBUM_A)], "options": ["-f", "x"] }),
        json!({ "name": "open_folder", "targets": [root(ALBUM_A)], "options": null }),
        json!({ "name": "open_folder", "targets": [root(ALBUM_A)] }),
    ] {
        let (status, _) = run_action(&server, &body).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    assert_eq!(env.marker("open_folder")?, "album|-f,x\nalbum|\nalbum|\n");

    server.shutdown().await
}

/// A raw string is not a list of options, so the extractor rejects it.
#[tokio::test]
async fn rejects_raw_string_options() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let (status, _) =
        run_action(&server, &json!({ "name": "open_folder", "options": "-f" })).await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    server.shutdown().await
}

/// A target key needs an id, a non-empty path, and a positive first index. The
/// wire rejects a bad key before the handler sees it.
#[tokio::test]
async fn rejects_invalid_target_keys() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    for target in [
        json!(["", ["album"]]),
        json!([ALBUM_A, []]),
        json!([ALBUM_A, ["album", 0]]),
        json!([ALBUM_A, ["album", ""]]),
        json!([ALBUM_A, [1]]),
    ] {
        let (status, _) = run_action(
            &server,
            &json!({ "name": "open_folder", "targets": [target] }),
        )
        .await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{target}");
    }

    server.shutdown().await
}

/// The request body is closed: a field outside the four declared names is an
/// unknown key, not a second target model.
#[tokio::test]
async fn rejects_unknown_request_keys() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    for body in [
        json!({ "name": "open_folder", "dirs": ["/tmp"] }),
        json!({ "name": "open_folder", "media": "album" }),
        json!({ "name": "open_folder", "unknown": true }),
    ] {
        let (status, _) = run_action(&server, &body).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }

    server.shutdown().await
}

/// A browser may run an action, but it may not ask the daemon to hand locks
/// back to a caller.
#[tokio::test]
async fn browser_delegation_is_rejected() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    for (header, value) in [
        ("origin", "http://localhost:5173"),
        ("sec-fetch-site", "same-origin"),
    ] {
        let response = server
            .client()
            .post(server.url("/api/x"))
            .header("content-type", "application/json")
            .header(header, value)
            .json(&json!({ "name": "open_folder", "execute": false }))
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{header}");
    }

    server.shutdown().await
}

/// A target names a media type the config does not declare, so the daemon
/// refuses it before it reads any lock.
#[tokio::test]
async fn unknown_media_type_is_rejected() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({ "name": "open_folder", "targets": [[ALBUM_A, ["movie"]]] }),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().expect("error").contains("movie"));

    server.shutdown().await
}

/// A path that does not exist in the lock is a bad request, not a missing
/// entity. A bad index is refused the same way.
#[tokio::test]
async fn invalid_lock_paths_are_rejected() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    for path in [
        json!(["album", "missing"]),
        json!(["album", "nodes", "track", 2]),
        json!(["album", "tags", "album", "deeper"]),
    ] {
        let (status, _) = run_action(
            &server,
            &json!({ "name": "open_folder", "targets": [[ALBUM_A, path]] }),
        )
        .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
    }

    server.shutdown().await
}

/// An unknown action and an entity the index does not hold are both missing
/// resources.
#[tokio::test]
async fn missing_actions_and_entities_are_not_found() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, _) = run_action(&server, &json!({ "name": "missing" })).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The API is an exact match: the dash-to-underscore rewrite belongs to the
    // CLI, not the wire.
    let (status, _) = run_action(&server, &json!({ "name": "open-folder" })).await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = run_action(
        &server,
        &json!({ "name": "open_folder", "targets": [root("no-such-id")] }),
    )
    .await?;
    assert_eq!(status, StatusCode::NOT_FOUND);

    server.shutdown().await
}

/// A raising `run(ctx)` is a server error with the action's message.
#[tokio::test]
async fn a_raising_run_returns_500() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({ "name": "fail", "targets": [root(ALBUM_A)], "execute": true }),
    )
    .await?;

    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        body["error"]
            .as_str()
            .expect("error")
            .contains("the action raised")
    );

    server.shutdown().await
}

/// `execute: false` returns each referenced lock once, in first-reference
/// order, and each target carries the 1-based index of its lock.
#[tokio::test]
async fn delegate_returns_deduplicated_locks_and_targets() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "targets": [
                [ALBUM_A, ["album"]],
                [ALBUM_A, ["album", "tags", "album"]],
                [ALBUM_B, ["album"]],
            ],
            "execute": false
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["locks"].as_array().expect("locks").len(), 2);
    assert_eq!(body["locks"][0]["album"]["id"], json!(ALBUM_A));
    assert_eq!(body["locks"][1]["album"]["id"], json!(ALBUM_B));
    assert_eq!(
        body["targets"],
        json!([
            { "media": "album", "id": ALBUM_A, "path": ["album"], "lock_index": 1 },
            { "media": "album", "id": ALBUM_A, "path": ["album", "tags", "album"], "lock_index": 1 },
            { "media": "album", "id": ALBUM_B, "path": ["album"], "lock_index": 2 },
        ])
    );

    server.shutdown().await
}

/// No targets runs the action once with an empty target list, and a delegated
/// request returns empty lists.
#[tokio::test]
async fn targetless_requests_run_once() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) =
        run_action(&server, &json!({ "name": "open_folder", "execute": true })).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "ok" }));
    assert_eq!(env.marker("open_folder")?, "-|\n");

    let (status, body) =
        run_action(&server, &json!({ "name": "open_folder", "execute": false })).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "locks": [], "targets": [] }));

    server.shutdown().await
}

/// A body that is not JSON fails at the extractor, not in the handler.
#[tokio::test]
async fn non_json_body_is_rejected() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let text = server
        .client()
        .post(server.url("/api/x"))
        .header("content-type", "text/plain")
        .body("name=open_folder")
        .send()
        .await?;
    assert_eq!(text.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let broken = server
        .client()
        .post(server.url("/api/x"))
        .header("content-type", "application/json")
        .body("{")
        .send()
        .await?;
    assert_eq!(broken.status(), StatusCode::UNPROCESSABLE_ENTITY);

    server.shutdown().await
}
