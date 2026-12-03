//! `POST /api/x` against a real daemon: target resolution, action scope and
//! the per-run error contract.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use reqwest::StatusCode;
use serde_json::{Value, json};

/// One `POST /api/x` call, with its status and body.
async fn run_action(server: &TestServer, body: &Value) -> Result<(StatusCode, Value)> {
    let response = server.post_json("/api/x", body).await?;
    let status = response.status();
    let body = response.json().await?;

    Ok((status, body))
}

fn dir_string(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A generic action with no target runs once with no lock and no media, in both
/// the execute and the delegate mode.
#[tokio::test]
async fn generic_action_runs_targetless() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    for execute in [true, false] {
        let (status, body) = run_action(
            &server,
            &json!({ "name": "open_folder", "execute": execute }),
        )
        .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["runs"][0]["media"], json!(null));
        assert_eq!(body["runs"][0]["dir"], json!(null));
        assert!(body["runs"][0].get("lock").is_none());
    }

    assert_eq!(env.marker("open_folder")?, "-|\n");

    server.shutdown().await
}

/// A generic action with an explicit media type in a shared dir returns that
/// type's lock.
#[tokio::test]
async fn explicit_media_type_in_a_shared_dir() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    env.add_album("Shared", &["01.flac"])?;
    env.add_book("Shared", "Dune")?;
    let mut server = TestServer::start(&env).await?;
    let dir = dir_string(&env.path("library/Shared"));

    for (media, id) in [("album", "Artist - Shared"), ("book", "Dune")] {
        let (status, body) = run_action(
            &server,
            &json!({
                "name": "open_folder",
                "dirs": [dir],
                "media": media,
                "execute": false
            }),
        )
        .await?;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["runs"].as_array().expect("runs").len(), 1);
        assert_eq!(body["runs"][0]["media"], json!(media));
        assert_eq!(body["runs"][0]["lock"][media]["id"], json!(id));
    }

    server.shutdown().await
}

/// A generic action with no media type infers the one indexed type at the dir.
#[tokio::test]
async fn generic_action_infers_the_media_type() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "dirs": [dir_string(&env.path("library/A"))],
            "execute": true
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["runs"][0]["media"], json!("album"));
    assert!(body["runs"][0].get("lock").is_none());
    assert_eq!(env.marker("open_folder")?, "album|\n");

    server.shutdown().await
}

/// Two indexed types at one dir are ambiguous for a generic action: the run
/// fails and names `--media` instead of running targetless.
#[tokio::test]
async fn generic_action_reports_ambiguity() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    env.add_album("Shared", &["01.flac"])?;
    env.add_book("Shared", "Dune")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "dirs": [dir_string(&env.path("library/Shared"))],
            "execute": false
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["runs"][0]["media"], json!(null));
    assert!(body["runs"][0].get("lock").is_none());
    let error = body["runs"][0]["error"].as_str().expect("error");
    assert!(error.contains("ambiguous"), "{error}");
    assert!(error.contains("--media"), "{error}");

    server.shutdown().await
}

/// A generic action over a dir with no indexed entity runs targetless.
#[tokio::test]
async fn generic_action_on_an_unindexed_dir_is_targetless() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.write("library/loose/file.txt", "nothing")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "dirs": [dir_string(&env.path("library/loose"))],
            "execute": true
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["runs"][0]["media"], json!(null));
    assert_eq!(body["runs"][0]["dir"], json!(null));
    assert_eq!(env.marker("open_folder")?, "-|\n");

    server.shutdown().await
}

/// A scoped action refuses an explicit media type outside its scope before it
/// resolves a target or runs anything.
#[tokio::test]
async fn scoped_action_rejects_an_out_of_scope_media_type() -> Result<()> {
    // Both types must be registered, or the guard rejects `book` as unknown
    // before it can reject it as out of scope.
    let env = TestEnv::new("multi_type")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_album",
            "dirs": [dir_string(&env.path("library/A"))],
            "media": "book",
            "execute": true
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    let error = body["error"].as_str().expect("error");
    assert!(error.contains("open_album"), "{error}");
    assert!(error.contains("book"), "{error}");
    assert!(error.contains("album"), "{error}");
    assert!(
        env.marker("open_album").is_err(),
        "a rejected request starts no run"
    );

    server.shutdown().await
}

/// A scoped action runs when the explicit media type is in scope.
#[tokio::test]
async fn scoped_action_runs_in_scope() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_album",
            "dirs": [dir_string(&env.path("library/A"))],
            "media": "album",
            "execute": true
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["runs"][0]["media"], json!("album"));
    assert_eq!(env.marker("open_album")?, "album|\n");

    server.shutdown().await
}

/// A generic action keeps the explicitly named media type's lock.
#[tokio::test]
async fn generic_action_keeps_an_explicit_media_type() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    env.add_book("B", "Dune")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "dirs": [dir_string(&env.path("library/B"))],
            "media": "book",
            "execute": true
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["runs"][0]["media"], json!("book"));
    assert_eq!(env.marker("open_folder")?, "book\n");

    server.shutdown().await
}

/// Two dirs with one media type produce one run per dir, in argument order,
/// each with the lock read from disk.
#[tokio::test]
async fn several_dirs_with_one_media_type() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    env.add_album("A", &["01.flac"])?;
    env.add_album("B", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_album",
            "dirs": [
                dir_string(&env.path("library/A")),
                dir_string(&env.path("library/B"))
            ],
            "media": "album",
            "execute": false
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["runs"][0]["lock"]["album"]["id"], json!("Artist - A"));
    assert_eq!(body["runs"][1]["lock"]["album"]["id"], json!("Artist - B"));

    server.shutdown().await
}

/// A lock that is missing or names another media type fails one run, not the
/// whole request.
#[tokio::test]
async fn missing_or_invalid_lock_fails_the_run() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let dir = dir_string(&env.path("library/A"));

    env.remove("library/A/album.lock.json")?;
    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "dirs": [dir],
            "media": "album",
            "execute": false
        }),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["runs"][0]["error"]
            .as_str()
            .expect("error")
            .contains("missing or invalid")
    );

    env.write(
        "library/A/album.lock.json",
        &json!({ "book": { "id": "x" } }).to_string(),
    )?;
    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "dirs": [dir],
            "media": "album",
            "execute": false
        }),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["runs"][0]["error"]
            .as_str()
            .expect("error")
            .contains("missing or invalid")
    );

    server.shutdown().await
}

/// A failing `run(ctx)` is reported per run and does not fail the request.
#[tokio::test]
async fn per_run_action_error_is_reported() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "fail",
            "dirs": [dir_string(&env.path("library/A"))],
            "execute": true
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    let error = body["runs"][0]["error"].as_str().expect("error");
    assert!(error.contains("the action raised"), "{error}");

    server.shutdown().await
}

/// Every request-shape failure maps to its documented status.
#[tokio::test]
async fn bad_requests_map_to_status_codes() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let cases = [
        (json!({ "name": "open_album" }), StatusCode::BAD_REQUEST),
        (
            json!({ "name": "open_folder", "dirs": ["relative"] }),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({ "name": "open_folder", "media": "movie" }),
            StatusCode::BAD_REQUEST,
        ),
        (json!({ "name": "missing" }), StatusCode::NOT_FOUND),
    ];

    for (body, expected) in cases {
        let (status, _) = run_action(&server, &body).await?;
        assert_eq!(status, expected, "{body}");
    }

    server.shutdown().await
}

/// `media` is one optional media type, so an array fails at the extractor.
#[tokio::test]
async fn a_media_array_is_rejected() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let (status, _) = run_action(
        &server,
        &json!({ "name": "open_folder", "media": ["album", "book"] }),
    )
    .await?;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    server.shutdown().await
}

/// `execute: false` is a CLI-only mode; a browser marker rejects it.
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

/// A missing or unindexed target is a run error, not a request error.
#[tokio::test]
async fn unresolved_targets_are_run_errors() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.write("library/loose/file.txt", "nothing")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_album",
            "dirs": [dir_string(&env.path("library/loose"))],
            "execute": false
        }),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["runs"][0]["error"]
            .as_str()
            .expect("error")
            .contains("run 'datamile update'")
    );

    let missing = dir_string(&env.path("library/gone"));
    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "dirs": [missing],
            "execute": false
        }),
    )
    .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["runs"][0]["error"]
            .as_str()
            .expect("error")
            .contains("does not exist")
    );

    server.shutdown().await
}

/// A dir indexed only outside a scoped action's media types reports the
/// mismatch instead of suggesting a `--media` the guard would reject.
#[tokio::test]
async fn scoped_action_reports_a_media_mismatch() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    env.add_book("B", "Dune")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(
        &server,
        &json!({
            "name": "open_album",
            "dirs": [dir_string(&env.path("library/B"))],
            "execute": false
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    let error = body["runs"][0]["error"].as_str().expect("error");
    assert!(error.contains("book"), "{error}");
    assert!(error.contains("album"), "{error}");
    assert!(!error.contains("pass --media"), "{error}");

    server.shutdown().await
}
