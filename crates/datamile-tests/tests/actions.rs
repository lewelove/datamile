//! `POST /api/x` against a real daemon: target resolution from the in-memory
//! index, the run/delegate split, and every error status.

use anyhow::Result;
use datamile_tests::{TestEnv, TestServer};
use reqwest::StatusCode;
use serde_json::{Value, json};

const ALBUM_A: &str = "Artist - A";

/// One `POST /api/x` call, with its status and body.
async fn run_action(server: &TestServer, body: &Value) -> Result<(StatusCode, Value)> {
    let response = server.post_json("/api/x", body).await?;
    let status = response.status();
    let body = response.json().await?;

    Ok((status, body))
}

/// One target that names one Entity root with an empty steps list.
fn root(id: &str) -> Value {
    json!({ "media": "album", "id": id, "steps": [] })
}

/// A daemon Action resolves relative `d.fs` reads and child processes from the
/// canonical configuration directory.
///
/// This catches an Action that inherits the directory the daemon started in.
#[tokio::test]
async fn action_runs_with_config_dir_as_working_dir() -> Result<()> {
    let env = TestEnv::blank()?;
    let marker = env.path("cache/action-cwd.txt");
    env.write("config/note.txt", "config-note")?;
    env.write_config(&format!(
        r#"
d.config({{
    storage = {{ cache = "../cache" }},
    server = {{ host = "127.0.0.1", port = 0 }},
    mpd = {{ enabled = false }},
}})
d.action("cwd_probe", {{
    run = function(_ctx)
        local note = d.fs.read("note.txt")
        local cwd = d.str.trim(d.system({{ "pwd" }}).stdout)
        local file = assert(io.open("{}", "w"))
        file:write(tostring(note) .. "|" .. cwd)
        file:close()
    end,
}})
"#,
        marker.display()
    ))?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(&server, &json!({ "name": "cwd_probe" })).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    let config_dir = env.path("config").canonicalize()?;
    assert_eq!(
        std::fs::read_to_string(&marker)?,
        format!("config-note|{}", config_dir.display())
    );

    server.shutdown().await
}

/// A request runs `run(ctx)` once over every target, and each target
/// resolves against the stored lock. This catches a resolver that reads disk
/// instead of the index, and a value walk that stops at the media envelope.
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
                { "media": "album", "id": ALBUM_A },
                { "media": "album", "id": ALBUM_A, "steps": [] },
                { "media": "album", "id": ALBUM_A, "steps": ["nodes", "track", 1] },
                { "media": "album", "id": ALBUM_A, "steps": ["tags", "album"] },
                { "media": "album", "id": ALBUM_A, "steps": ["objects", "info", "owned"] },
                { "media": "album", "id": ALBUM_A, "steps": ["images", "main", 1] },
            ]
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "ok" }));
    assert_eq!(
        env.marker("record")?,
        "album|Artist - A|nil|true\n\
         album|Artist - A||true\n\
         album|Artist - A|nodes.track.1|true\n\
         album|Artist - A|tags.album|true\n\
         album|Artist - A|objects.info.owned|true\n\
         album|Artist - A|images.main.1|true\n"
    );

    server.shutdown().await
}

/// A well-formed path that does not land gives `value = nil` and still reaches
/// the action.
#[tokio::test]
async fn a_path_that_does_not_land_gives_nil() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (status, _) = run_action(
        &server,
        &json!({
            "name": "record",
            "targets": [
                { "media": "album", "id": ALBUM_A, "steps": ["missing"] },
                { "media": "album", "id": ALBUM_A, "steps": ["nodes", "track", 2] },
            ]
        }),
    )
    .await?;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        env.marker("record")?,
        "album|Artist - A|missing|false\n\
         album|Artist - A|nodes.track.2|false\n"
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

/// A raw string is not a list of options, so the request shape is refused.
#[tokio::test]
async fn rejects_raw_string_options() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let (status, _) =
        run_action(&server, &json!({ "name": "open_folder", "options": "-f" })).await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    server.shutdown().await
}

/// Every invalid target shape is a `400`, including null and malformed steps.
#[tokio::test]
async fn rejects_invalid_target_shapes() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    for target in [
        json!({ "id": ALBUM_A }),
        json!({ "media": "", "id": ALBUM_A }),
        json!({ "media": 3, "id": ALBUM_A }),
        json!({ "media": "album" }),
        json!({ "media": "album", "id": "" }),
        json!({ "media": "album", "id": null }),
        json!({ "media": "album", "id": ALBUM_A, "steps": null }),
        json!({ "media": "album", "id": ALBUM_A, "steps": [""] }),
        json!({ "media": "album", "id": ALBUM_A, "steps": [0] }),
        json!({ "media": "album", "id": ALBUM_A, "steps": [9_007_199_254_740_992u64] }),
        json!({ "media": "album", "id": ALBUM_A, "path": ["album"] }),
    ] {
        let (status, _) = run_action(
            &server,
            &json!({ "name": "open_folder", "targets": [target] }),
        )
        .await?;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{target}");
    }

    server.shutdown().await
}

/// Every target shape is checked before any index lookup, so a malformed later
/// target answers `400` even when an earlier target is missing.
#[tokio::test]
async fn a_malformed_later_target_is_400_before_a_missing_earlier_entity() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let (status, _) = run_action(
        &server,
        &json!({
            "name": "open_folder",
            "targets": [
                root("no-such-id"),
                { "media": "album", "id": ALBUM_A, "steps": [0] },
            ],
        }),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);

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
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }

    server.shutdown().await
}

/// Every browser header combination reaches the same Action response.
///
/// This catches a route that answers a CORS or Origin variation differently
/// from the plain request.
#[tokio::test]
async fn browser_headers_reach_the_action_response() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let body = json!({
        "name": "open_folder",
        "targets": [root(ALBUM_A)]
    });

    let (status, plain) = run_action(&server, &body).await?;
    assert_eq!(status, StatusCode::OK);

    for (header, value) in [
        ("origin", "http://localhost:5173"),
        ("sec-fetch-site", "same-origin"),
    ] {
        let response = server
            .client()
            .post(server.url("/api/x"))
            .header("content-type", "application/json")
            .header(header, value)
            .json(&body)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::OK, "{header}");
        let with_header: Value = response.json().await?;
        assert_eq!(with_header, plain, "{header}");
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
        &json!({
            "name": "open_folder",
            "targets": [{ "media": "movie", "id": ALBUM_A }],
        }),
    )
    .await?;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body["error"].as_str().expect("error").contains("movie"));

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
        &json!({ "name": "fail", "targets": [root(ALBUM_A)] }),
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

/// No targets runs the action once with an empty target list.
#[tokio::test]
async fn targetless_requests_run_once() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;

    let (status, body) = run_action(&server, &json!({ "name": "open_folder" })).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "status": "ok" }));
    assert_eq!(env.marker("open_folder")?, "-|\n");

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
