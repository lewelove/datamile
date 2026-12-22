//! Grouper `groups` ordering against a real daemon: load, broadcast, View
//! output, and a failed pass that keeps the previous state.

use anyhow::{Context, Result};
use datamile_tests::{TestEnv, TestServer, TestSocket, WAIT};
use serde_json::{Value, json};

const CONFIG: &str = r#"
d.config({
    storage = { cache = "../cache", state = "../state" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})

local album = d.media("album", {
    init = "../library",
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

d.library("all", {
    media = "album",
    label = "All",
    match = function() return true end,
})

d.grouper("genre", {
    reads = "album.tags.genre",
    label = "Genre",
    groups = function(groups)
        local reversed = {}
        for index = #groups, 1, -1 do
            table.insert(reversed, groups[index])
        end
        return reversed
    end,
    select = function(genre) return genre end,
})
"#;

const FAILING_CONFIG: &str = r#"
d.config({
    storage = { cache = "../cache", state = "../state" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})

local album = d.media("album", {
    init = "../library",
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

d.library("all", {
    media = "album",
    label = "All",
    match = function() return true end,
})

d.grouper("genre", {
    reads = "album.tags.genre",
    label = "Genre",
    groups = function(groups)
        if #groups > 1 then
            return { groups[1] }
        end
        return groups
    end,
    select = function(genre) return genre end,
})
"#;

fn add_genre_album(env: &TestEnv, dir: &str, name: &str, genre: &str) -> Result<()> {
    env.write(
        &format!("library/{dir}/album.toml"),
        &format!("album = \"{name}\"\nalbumartist = \"Artist\"\ngenre = \"{genre}\"\n"),
    )?;
    env.write(&format!("library/{dir}/01.flac"), "audio")?;
    Ok(())
}

async fn next_message(socket: &mut TestSocket, wanted: &str) -> Result<Value> {
    loop {
        let text = tokio::time::timeout(WAIT, socket.next_text())
            .await
            .with_context(|| format!("timed out waiting for {wanted}"))??;
        let event: Value = serde_json::from_str(&text)?;
        if event["type"] == json!(wanted) {
            return Ok(event);
        }
    }
}

/// A changed group list broadcasts a logic update and reaches View output.
/// This catches a server that updates its cache without telling clients or
/// that leaves View buckets in natural order.
#[tokio::test]
async fn a_group_list_change_broadcasts_a_logic_update() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(CONFIG)?;
    add_genre_album(&env, "A", "A", "Rock")?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;

    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(
        init["manifest"]["groupers"]["genre"]["groups"],
        json!(["Rock"])
    );
    assert_eq!(
        init["logic"]["groupers"]["genre"]["groups"],
        json!(["Rock"])
    );

    // One request/response proves the socket has subscribed to broadcasts.
    socket
        .send_text(
            &json!({
                "type": "VIEW_REQUEST",
                "media_type": "album",
                "library": "all"
            })
            .to_string(),
        )
        .await?;
    let _view = next_message(&mut socket, "VIEW_DATA").await?;

    add_genre_album(&env, "B", "B", "Jazz")?;
    let _events = server.post_ndjson("/api/update", &json!({})).await?;

    let event = next_message(&mut socket, "LOGIC_UPDATE").await?;
    assert_eq!(event["type"], json!("LOGIC_UPDATE"));
    assert_eq!(
        event["manifest"]["groupers"]["genre"]["groups"],
        json!(["Rock", "Jazz"])
    );
    assert_eq!(
        event["logic"]["groupers"]["genre"]["groups"],
        json!(["Rock", "Jazz"])
    );

    socket
        .send_text(
            &json!({
                "type": "GROUP_REQUEST",
                "media_type": "album",
                "library": "all",
                "key": "genre"
            })
            .to_string(),
        )
        .await?;
    let response = next_message(&mut socket, "GROUP_RESULT").await?;
    let values: Vec<&str> = response["result"]
        .as_array()
        .expect("buckets")
        .iter()
        .map(|bucket| bucket["value"].as_str().expect("value"))
        .collect();
    assert_eq!(values, vec!["Rock", "Jazz"]);

    server.shutdown().await
}

/// A wrong groups result fails the pass and keeps the old index and groups.
/// This catches a failed pass that swaps half-built state into the daemon.
#[tokio::test]
async fn a_bad_groups_result_fails_the_pass_and_keeps_the_old_state() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(FAILING_CONFIG)?;
    add_genre_album(&env, "A", "A", "Rock")?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;
    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(
        init["logic"]["groupers"]["genre"]["groups"],
        json!(["Rock"])
    );

    add_genre_album(&env, "B", "B", "Jazz")?;
    let events = server.post_ndjson("/api/update", &json!({})).await?;
    assert!(
        events.iter().any(|event| event["event"] == json!("failed")),
        "{events:?}"
    );

    let types: Value = server.get("/api/media").await?.json().await?;
    assert_eq!(types["types"]["album"], json!(1));

    let mut fresh = TestSocket::connect(&server).await?;
    let init: Value = serde_json::from_str(&fresh.next_text().await?)?;
    assert_eq!(
        init["manifest"]["groupers"]["genre"]["groups"],
        json!(["Rock"])
    );
    assert_eq!(
        init["logic"]["groupers"]["genre"]["groups"],
        json!(["Rock"])
    );

    drop(fresh);
    drop(socket);
    server.shutdown().await
}
