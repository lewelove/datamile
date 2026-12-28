//! The `/ws` protocol against a real daemon: frames, revisions, View lifecycle,
//! deltas, errors, recomputation, and reconnect.

use std::time::Duration;

use anyhow::{Result, anyhow};
use datamile_tests::{TestEnv, TestHandshake, TestServer, TestSocket};
use reqwest::StatusCode;
use serde_json::{Value, json};

const FRAME_WAIT: Duration = Duration::from_secs(5);
const QUIET_WAIT: Duration = Duration::from_millis(250);

async fn next_json(socket: &mut TestSocket) -> Result<Value> {
    let text = tokio::time::timeout(FRAME_WAIT, socket.next_text())
        .await
        .map_err(|_| anyhow!("timed out waiting for a socket frame"))??;
    Ok(serde_json::from_str(&text)?)
}

async fn send_json(socket: &mut TestSocket, frame: Value) -> Result<()> {
    socket.send_text(&frame.to_string()).await
}

async fn expect_quiet(socket: &mut TestSocket) -> Result<()> {
    let result = tokio::time::timeout(QUIET_WAIT, socket.next_text()).await;
    if let Ok(frame) = result {
        anyhow::bail!("expected no frame, got {frame:?}");
    }
    Ok(())
}

async fn next_until(socket: &mut TestSocket, wanted_type: &str) -> Result<Value> {
    loop {
        let frame = next_json(socket).await?;
        if frame["type"] == json!(wanted_type) {
            return Ok(frame);
        }
    }
}

async fn read_until_quiet(socket: &mut TestSocket) -> Result<Vec<Value>> {
    let mut frames = Vec::new();
    loop {
        match tokio::time::timeout(QUIET_WAIT, socket.next_text()).await {
            Ok(Ok(text)) => frames.push(serde_json::from_str(&text)?),
            Ok(Err(error)) => return Err(error),
            Err(_) => return Ok(frames),
        }
    }
}

async fn connect_with_init(server: &TestServer) -> Result<(TestSocket, Value)> {
    let TestHandshake {
        socket,
        init,
        sessions,
    } = TestSocket::connect_with_frames(server).await?;
    assert_eq!(sessions["mpd"], json!({ "state": "disabled" }));
    Ok((socket, init))
}

fn view_request(view: &str, request: Value) -> Value {
    let mut frame = request;
    frame["type"] = json!("VIEW_REQUEST");
    frame["view"] = json!(view);
    frame
}

fn view_target(media: &str, id: &str) -> Value {
    json!({ "media": media, "id": id })
}

async fn assert_http_view_has_genre(
    server: &TestServer,
    changed: &[Value],
    genre: &str,
) -> Result<()> {
    let predicate: Vec<Value> = changed
        .iter()
        .map(|id| json!({ "media": "album", "id": id }))
        .collect();
    let response = server
        .post_json(
            "/api/view",
            &json!({
                "predicate": { "or": predicate },
                "branches": { "album": [["tags", "genre"]] }
            }),
        )
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await?;
    assert_eq!(
        body["targets"].as_array().expect("targets").len(),
        changed.len()
    );
    for id in changed {
        let id = id.as_str().expect("changed id");
        assert_eq!(body["trees"]["album"][id]["tags"]["genre"], json!(genre));
    }
    Ok(())
}

/// INIT is first, generic frame errors stay isolated, and View errors keep
/// the socket and other Views alive.
/// This catches dispatch by prefix or a bad frame killing the socket.
#[tokio::test]
async fn init_dispatch_and_generic_frame_errors() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let (mut socket, init) = connect_with_init(&server).await?;

    assert!(init["revision"].is_u64());
    assert_eq!(init["media"], json!(["album"]));
    assert!(init.get("filters").is_some());
    assert!(init.get("presets").is_some());
    assert!(init.get("dict").is_none());

    for bad in [
        "{".to_string(),
        "[1,2]".to_string(),
        "{}".to_string(),
        json!({ "type": 3 }).to_string(),
        json!({ "type": "play" }).to_string(),
        json!({ "type": "VIEW_REQUESTX", "view": "x" }).to_string(),
    ] {
        socket.send_text(&bad).await?;
        let error = next_json(&mut socket).await?;
        assert_eq!(error["type"], json!("ERROR"), "{error}");
        assert!(error.get("view").is_none(), "{error}");
        assert!(error["error"].as_str().is_some_and(|text| !text.is_empty()));
    }

    send_json(
        &mut socket,
        json!({ "type": "VIEW_REQUEST", "view": "grid", "split": [{ "facet": "nope" }] }),
    )
    .await?;
    let error = next_json(&mut socket).await?;
    assert_eq!(error["type"], json!("VIEW_ERROR"));
    assert_eq!(error["view"], json!("grid"));
    assert!(
        error["error"]
            .as_str()
            .expect("error")
            .contains("unknown facet 'nope'")
    );

    send_json(
        &mut socket,
        json!({ "type": "VIEW_REQUEST", "view": "grid", "predicate": 5 }),
    )
    .await?;
    let error = next_json(&mut socket).await?;
    assert_eq!(error["type"], json!("VIEW_ERROR"));
    assert_eq!(error.get("view"), Some(&json!("grid")));

    send_json(
        &mut socket,
        json!({ "type": "VIEW_REQUEST", "view": "grid", "unknown": true }),
    )
    .await?;
    let error = next_json(&mut socket).await?;
    assert_eq!(error["type"], json!("VIEW_ERROR"));
    assert_eq!(error["view"], json!("grid"));
    assert!(
        error["error"]
            .as_str()
            .expect("error")
            .contains("unknown field")
    );

    drop(socket);
    server.shutdown().await
}

/// A bad View id or extra close field returns a `VIEW_ERROR` and leaves the
/// socket open for later frames.
/// This catches missing or malformed View errors that close the socket.
#[tokio::test]
async fn view_frame_validation_errors_keep_the_socket() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;
    let (mut socket, _init) = connect_with_init(&server).await?;

    for bad in [
        json!({ "type": "VIEW_REQUEST" }),
        json!({ "type": "VIEW_REQUEST", "view": "" }),
        json!({ "type": "VIEW_REQUEST", "view": 4 }),
        json!({ "type": "VIEW_CLOSE", "view": "" }),
    ] {
        send_json(&mut socket, bad).await?;
        let error = next_json(&mut socket).await?;
        assert_eq!(error["type"], json!("VIEW_ERROR"), "{error}");
        assert!(error.get("view").is_none(), "{error}");
    }

    send_json(
        &mut socket,
        json!({ "type": "VIEW_CLOSE", "view": "grid", "extra": 1 }),
    )
    .await?;
    let error = next_json(&mut socket).await?;
    assert_eq!(error["type"], json!("VIEW_ERROR"));
    assert_eq!(error["view"], json!("grid"));
    assert!(
        error["error"]
            .as_str()
            .expect("error")
            .contains("unknown field")
    );

    send_json(
        &mut socket,
        view_request("after", json!({ "predicate": false })),
    )
    .await?;
    let after = next_json(&mut socket).await?;
    assert_eq!(after["type"], json!("VIEW"));
    assert_eq!(after["view"], json!("after"));

    drop(socket);
    server.shutdown().await
}

/// `VIEW` carries targets, trees, and buckets; replace resets the request; and
/// `VIEW_CLOSE` is silent and ignores unknown ids.
/// This catches a stale replace or a close that sends a reply.
#[tokio::test]
async fn view_open_replace_and_silent_close() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let (mut socket, _init) = connect_with_init(&server).await?;

    send_json(
        &mut socket,
        view_request(
            "grid",
            json!({
                "predicate": { "media": "album" },
                "sequence": { "order": "alpha" },
                "split": [{ "facet": "genre" }],
                "branches": { "album": [["tags", "album"]] }
            }),
        ),
    )
    .await?;
    let view = next_json(&mut socket).await?;
    assert_eq!(view["type"], json!("VIEW"));
    assert_eq!(view["view"], json!("grid"));
    assert_eq!(view["targets"], json!([view_target("album", "Artist - A")]));
    assert_eq!(
        view["trees"]["album"]["Artist - A"]["tags"]["album"],
        json!("A")
    );
    assert_eq!(view["buckets"][0]["value"], json!("Rock"));

    send_json(
        &mut socket,
        view_request(
            "grid",
            json!({ "predicate": false, "branches": { "album": [[]] } }),
        ),
    )
    .await?;
    let replaced = next_json(&mut socket).await?;
    assert_eq!(replaced["type"], json!("VIEW"));
    assert_eq!(replaced["view"], json!("grid"));
    assert_eq!(replaced["targets"], json!([]));
    assert_eq!(replaced["trees"], json!({}));
    assert!(replaced.get("buckets").is_none());

    send_json(
        &mut socket,
        json!({ "type": "VIEW_CLOSE", "view": "missing" }),
    )
    .await?;
    send_json(&mut socket, json!({ "type": "VIEW_CLOSE", "view": "grid" })).await?;
    send_json(
        &mut socket,
        view_request("after", json!({ "predicate": false })),
    )
    .await?;
    let after = next_json(&mut socket).await?;
    assert_eq!(after["type"], json!("VIEW"));
    assert_eq!(after["view"], json!("after"));

    drop(socket);
    server.shutdown().await
}

/// Sixteen Views fit; a seventeenth fails, replacing reuses a slot, and close
/// frees one for a new View.
/// This catches an off-by-one cap or replacement consuming a slot.
#[tokio::test]
async fn socket_enforces_the_sixteen_view_cap() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    let mut server = TestServer::start(&env).await?;
    let (mut socket, _init) = connect_with_init(&server).await?;

    for index in 0..16 {
        send_json(
            &mut socket,
            view_request(&format!("view-{index}"), json!({ "predicate": false })),
        )
        .await?;
        let view = next_json(&mut socket).await?;
        assert_eq!(view["type"], json!("VIEW"));
        assert_eq!(view["view"], json!(format!("view-{index}")));
    }

    send_json(
        &mut socket,
        view_request("view-16", json!({ "predicate": false })),
    )
    .await?;
    let error = next_json(&mut socket).await?;
    assert_eq!(error["type"], json!("VIEW_ERROR"));
    assert_eq!(error["view"], json!("view-16"));
    assert!(error["error"].as_str().expect("error").contains("16"));

    send_json(
        &mut socket,
        view_request("view-0", json!({ "predicate": false })),
    )
    .await?;
    let replaced = next_json(&mut socket).await?;
    assert_eq!(replaced["type"], json!("VIEW"));
    assert_eq!(replaced["view"], json!("view-0"));

    send_json(
        &mut socket,
        json!({ "type": "VIEW_CLOSE", "view": "view-1" }),
    )
    .await?;
    send_json(
        &mut socket,
        view_request("view-16", json!({ "predicate": false })),
    )
    .await?;
    let view = next_json(&mut socket).await?;
    assert_eq!(view["type"], json!("VIEW"));
    assert_eq!(view["view"], json!("view-16"));

    drop(socket);
    server.shutdown().await
}

/// An update sends config, media, and View frames in order with one revision;
/// media ids use natural order; a failed replace keeps the old View; and
/// targets and trees deltas follow membership changes.
/// This catches wrong frame order, revision drift, or stale delta bases.
#[tokio::test]
async fn update_frames_share_revision_and_views_delta() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A2", &["01.flac"])?;
    env.add_album("A10", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    let (mut socket, init) = connect_with_init(&server).await?;
    let init_revision = init["revision"].as_u64().expect("revision");

    send_json(
        &mut socket,
        view_request(
            "albums",
            json!({
                "predicate": { "media": "album" },
                "branches": { "album": [["tags", "genre"]] }
            }),
        ),
    )
    .await?;
    let opened = next_json(&mut socket).await?;
    assert_eq!(opened["type"], json!("VIEW"));
    assert_eq!(opened["targets"].as_array().expect("targets").len(), 2);

    send_json(
        &mut socket,
        view_request(
            "albums",
            json!({ "split": [{ "facet": "nope" }], "branches": { "album": [["tags"]] } }),
        ),
    )
    .await?;
    let error = next_json(&mut socket).await?;
    assert_eq!(error["type"], json!("VIEW_ERROR"));
    assert_eq!(error["view"], json!("albums"));

    env.write("external/genre.toml", "genre = \"Zebra\"\n")?;
    let response = server
        .post_json("/api/update", &json!({ "force": true }))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);

    let config = next_json(&mut socket).await?;
    assert_eq!(config["type"], json!("CONFIG_UPDATE"));
    let revision = config["revision"].as_u64().expect("revision");
    assert!(revision > init_revision);

    let media = next_json(&mut socket).await?;
    assert_eq!(media["type"], json!("MEDIA_UPDATE"));
    assert_eq!(media["revision"], json!(revision));
    assert_eq!(media["media_type"], json!("album"));
    assert_eq!(media["changed"], json!(["Artist - A2", "Artist - A10"]));
    assert_eq!(media["removed"], json!([]));

    let delta = next_json(&mut socket).await?;
    assert_eq!(delta["type"], json!("VIEW_DELTA"));
    assert_eq!(delta["view"], json!("albums"));
    assert!(delta.get("targets").is_none());
    assert!(delta.get("buckets").is_none());
    for id in ["Artist - A2", "Artist - A10"] {
        assert_eq!(
            delta["trees"]["album"][id]["tags"]["genre"],
            json!("Zebra"),
            "{delta}"
        );
    }

    let changed = media["changed"].as_array().expect("changed ids");
    assert_http_view_has_genre(&server, changed, "Zebra").await?;

    env.add_album("B", &["01.flac"])?;
    let response = server.post_json("/api/update", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);

    let media = next_json(&mut socket).await?;
    assert_eq!(media["type"], json!("MEDIA_UPDATE"));
    assert_eq!(media["changed"], json!(["Artist - B"]));
    assert_eq!(media["removed"], json!([]));

    let delta = next_json(&mut socket).await?;
    assert_eq!(delta["type"], json!("VIEW_DELTA"));
    let targets = delta["targets"].as_array().expect("targets");
    assert_eq!(targets.len(), 3);
    assert!(targets.contains(&view_target("album", "Artist - B")));
    let trees = delta["trees"]["album"].as_object().expect("album trees");
    assert_eq!(trees.len(), 1);
    assert!(trees.contains_key("Artist - B"));

    env.remove("library/A2")?;
    let response = server.post_json("/api/update", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);

    let media = next_json(&mut socket).await?;
    assert_eq!(media["type"], json!("MEDIA_UPDATE"));
    assert_eq!(media["changed"], json!([]));
    assert_eq!(media["removed"], json!(["Artist - A2"]));

    let delta = next_json(&mut socket).await?;
    assert_eq!(delta["type"], json!("VIEW_DELTA"));
    let targets = delta["targets"].as_array().expect("targets");
    assert_eq!(targets.len(), 2);
    assert!(!targets.contains(&view_target("album", "Artist - A2")));
    let trees = delta["trees"]["album"].as_object().expect("album trees");
    assert_eq!(trees.get("Artist - A2"), Some(&Value::Null));

    drop(socket);
    server.shutdown().await
}

const VIEW_CONFIG_HEAD: &str = r#"
d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})

local album = d.media("album", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.albumartist .. " - " .. ctx.tags.album end,
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
album.tag("albumartist", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).albumartist
end)
album.tag("genre", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).genre
end)
album.info("year", function(ctx)
    return tonumber(d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).year)
end)
"#;

const VIEW_CONFIG_FACET: &str = r#"
d.facet("genre", {
    reads = "album.tags.genre",
    select = function(genre) return genre end,
})
"#;

fn write_album(env: &TestEnv, genre: &str) -> Result<()> {
    env.write(
        "library/A/album.toml",
        &format!(
            "album = \"A\"\nalbumartist = \"Artist\"\ngenre = \"{genre}\"\nyear = 2001\n"
        ),
    )?;
    env.write("library/A/01.flac", "audio")
}

/// A View on the socket projects info values, returns empty trees for an empty
/// branch map, rejects invalid branch maps with `VIEW_ERROR`, and sends a
/// changed info value in a `VIEW_DELTA`.
/// This catches branches that skip validation or info projection that goes
/// stale.
#[tokio::test]
async fn view_projects_info_and_validates_branches() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(VIEW_CONFIG_HEAD)?;
    write_album(&env, "Rock")?;
    let mut server = TestServer::start(&env).await?;
    let (mut socket, _init) = connect_with_init(&server).await?;

    for (request, expected) in [
        (
            json!({ "branches": [["tags"]] }),
            "branches: expected an object",
        ),
        (
            json!({ "branches": { "album": "tags" } }),
            "branches.album: expected a list of steps lists",
        ),
        (
            json!({ "branches": { "film": [] } }),
            "branches: unknown media type 'film'",
        ),
    ] {
        send_json(&mut socket, view_request("grid", request)).await?;
        let error = next_json(&mut socket).await?;
        assert_eq!(error["type"], json!("VIEW_ERROR"), "{error}");
        assert_eq!(error["view"], json!("grid"));
        assert!(
            error["error"].as_str().expect("error").contains(expected),
            "expected '{expected}' in {error}"
        );
    }

    send_json(&mut socket, view_request("grid", json!({ "branches": {} }))).await?;
    let empty = next_json(&mut socket).await?;
    assert_eq!(empty["type"], json!("VIEW"));
    assert_eq!(empty["trees"], json!({}));

    send_json(
        &mut socket,
        view_request(
            "grid",
            json!({ "branches": { "album": [["info", "year"]] } }),
        ),
    )
    .await?;
    let view = next_json(&mut socket).await?;
    assert_eq!(view["type"], json!("VIEW"));
    assert_eq!(
        view["trees"]["album"]["Artist - A"]["info"]["year"],
        json!(2001)
    );

    env.write(
        "library/A/album.toml",
        "album = \"A\"\nalbumartist = \"Artist\"\ngenre = \"Rock\"\nyear = 2002\n",
    )?;
    let response = server
        .post_json("/api/update", &json!({ "force": true }))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let media = next_json(&mut socket).await?;
    assert_eq!(media["type"], json!("MEDIA_UPDATE"));
    let delta = next_json(&mut socket).await?;
    assert_eq!(delta["type"], json!("VIEW_DELTA"));
    assert_eq!(delta["view"], json!("grid"));
    assert_eq!(
        delta["trees"]["album"]["Artist - A"]["info"]["year"],
        json!(2002)
    );

    drop(socket);
    server.shutdown().await
}

/// A failed server recompute keeps the last-sent View, `CONFIG_UPDATE` comes
/// before the error, a matching recompute sends nothing, and Reset publishes
/// the snapshot.
/// This catches a failed recompute clearing state or a Reset missing the notice.
#[tokio::test]
async fn reload_recompute_failure_keeps_state_and_reset_notifies() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(&format!("{VIEW_CONFIG_HEAD}{VIEW_CONFIG_FACET}"))?;
    write_album(&env, "Rock")?;
    let mut server = TestServer::start(&env).await?;
    let (mut socket, _init) = connect_with_init(&server).await?;

    send_json(
        &mut socket,
        view_request("split", json!({ "split": [{ "facet": "genre" }] })),
    )
    .await?;
    let view = next_json(&mut socket).await?;
    assert_eq!(view["type"], json!("VIEW"));
    assert_eq!(view["buckets"][0]["value"], json!("Rock"));

    env.write_config(VIEW_CONFIG_HEAD)?;
    let response = server.post_json("/api/reload", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let config = next_json(&mut socket).await?;
    assert_eq!(config["type"], json!("CONFIG_UPDATE"));
    let error = next_until(&mut socket, "VIEW_ERROR").await?;
    assert_eq!(error["view"], json!("split"));
    assert!(
        error["error"]
            .as_str()
            .expect("error")
            .contains("unknown facet 'genre'")
    );

    env.write_config(&format!("{VIEW_CONFIG_HEAD}{VIEW_CONFIG_FACET}"))?;
    let response = server.post_json("/api/reload", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let frames = read_until_quiet(&mut socket).await?;
    assert!(
        !frames.is_empty(),
        "the reload must publish a config update"
    );
    assert!(
        frames
            .iter()
            .all(|frame| frame["type"] == json!("CONFIG_UPDATE")),
        "a matching recompute must send no View frame: {frames:?}"
    );

    write_album(&env, "Jazz")?;
    let response = server
        .post_json("/api/update", &json!({ "force": true }))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);
    let config = next_json(&mut socket).await?;
    assert_eq!(config["type"], json!("CONFIG_UPDATE"));
    let revision = config["revision"].as_u64().expect("revision");
    let media = next_json(&mut socket).await?;
    assert_eq!(media["type"], json!("MEDIA_UPDATE"));
    assert_eq!(media["revision"], json!(revision));
    assert_eq!(media["changed"], json!(["Artist - A"]));
    let delta = next_json(&mut socket).await?;
    assert_eq!(delta["type"], json!("VIEW_DELTA"));
    assert_eq!(delta["view"], json!("split"));
    assert!(delta.get("targets").is_none());
    assert_eq!(delta["buckets"][0]["value"], json!("Jazz"));

    let response = server.post_json("/api/reset", &json!({})).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let config = next_json(&mut socket).await?;
    assert_eq!(config["type"], json!("CONFIG_UPDATE"));
    expect_quiet(&mut socket).await?;

    drop(socket);
    server.shutdown().await
}

/// Removing an album name that no longer matches the View request and a
/// reconnect both rebuild cleanly: a reconnect gets a fresh `INIT` first and
/// answers `VIEW_REQUEST` with a full `VIEW`.
/// This catches reused connection state or a reconnect missing `INIT`.
#[tokio::test]
async fn reconnect_starts_with_init_and_rebuilds_views() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;

    let (mut first, _init) = connect_with_init(&server).await?;
    send_json(
        &mut first,
        view_request(
            "grid",
            json!({ "predicate": { "media": "album" }, "branches": { "album": [["tags"]] } }),
        ),
    )
    .await?;
    let view = next_json(&mut first).await?;
    assert_eq!(view["type"], json!("VIEW"));
    drop(first);

    let (mut second, init) = connect_with_init(&server).await?;
    assert_eq!(init["type"], json!("INIT"));
    send_json(
        &mut second,
        view_request(
            "grid",
            json!({ "predicate": { "media": "album" }, "branches": { "album": [["tags"]] } }),
        ),
    )
    .await?;
    let rebuilt = next_json(&mut second).await?;
    assert_eq!(rebuilt["type"], json!("VIEW"));
    assert_eq!(rebuilt["view"], json!("grid"));
    assert_eq!(
        rebuilt["targets"],
        json!([view_target("album", "Artist - A")])
    );

    drop(second);
    server.shutdown().await
}
