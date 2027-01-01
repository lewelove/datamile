//! Facet `values` ordering against a real daemon: load, snapshot, buckets,
//! and a failed pass that keeps the previous state.

use anyhow::{Context, Result};
use datamile_tests::{ControlUpdate, TestEnv, TestServer, TestSocket, WAIT};
use serde_json::{Value, json};

const CONFIG: &str = r#"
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

d.facet("genre", {
    reads = "album.tags.genre",
    select = function(genre) return genre end,
    values = function(values)
        local reversed = {}
        for index = #values, 1, -1 do
            table.insert(reversed, values[index])
        end
        return reversed
    end,
})
"#;

const FAILING_CONFIG: &str = r#"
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

d.facet("genre", {
    reads = "album.tags.genre",
    select = function(genre) return genre end,
    values = function(values)
        if #values > 1 then
            return { "" }
        end
        return values
    end,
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

fn bucket_values(body: &Value) -> Vec<String> {
    body["buckets"]
        .as_array()
        .expect("buckets array")
        .iter()
        .map(|bucket| bucket["value"].as_str().expect("value").to_string())
        .collect()
}

/// Logic hooks resolve relative `d.fs` reads and child processes from the
/// canonical configuration directory.
///
/// This catches a Logic VM that keeps the directory the daemon started in.
#[tokio::test]
async fn logic_hooks_run_with_config_dir_as_working_dir() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write("config/logic-note.txt", "logic-note")?;
    env.write_config(
        r#"
d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 0 },
    mpd = { enabled = false, music_directory = "../library" },
})
local album = d.media("album", {
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.album end,
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
d.filter("cwd_ok", {
    reads = "album.tags.album",
    match = function(_)
        local note = d.fs.read("logic-note.txt")
        local cwd = d.str.trim(d.system({ "pwd" }).stdout)
        return note == "logic-note" and cwd == REGISTRY.config_dir
    end,
})
d.facet("note", {
    reads = "album.tags.album",
    select = function(_)
        local note = d.fs.read("logic-note.txt")
        local cwd = d.str.trim(d.system({ "pwd" }).stdout)
        return note .. "|" .. cwd
    end,
    values = function(values)
        local note = d.fs.read("logic-note.txt")
        local cwd = d.str.trim(d.system({ "pwd" }).stdout)
        if note ~= "logic-note" or cwd ~= REGISTRY.config_dir then
            error("facet values hook ran outside the config dir")
        end
        return values
    end,
})
"#,
    )?;
    add_genre_album(&env, "A", "A", "Rock")?;
    let mut server = TestServer::start(&env).await?;

    let filtered = server
        .post_view(&json!({ "predicate": { "filter": "cwd_ok" } }))
        .await?;
    assert_eq!(filtered["targets"].as_array().expect("targets").len(), 1);

    let config_dir = env.path("config").canonicalize()?;
    let split = server
        .post_view(&json!({ "split": [{ "facet": "note" }] }))
        .await?;
    assert_eq!(
        bucket_values(&split),
        vec![format!("logic-note|{}", config_dir.display())]
    );

    server.shutdown().await
}

/// A changed facet value list broadcasts a snapshot update and reaches View
/// bucket order.
/// This catches a facet change that misses the snapshot frame or bucket order.
#[tokio::test]
async fn a_facet_value_change_broadcasts_a_snapshot_update() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(CONFIG)?;
    add_genre_album(&env, "A", "A", "Rock")?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;

    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert!(init.get("logic").is_none());
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    assert_eq!(init["facets"]["genre"], json!(["Rock"]));

    let before: Value = server
        .post_json("/api/view", &json!({ "split": [{ "facet": "genre" }] }))
        .await?
        .json()
        .await?;
    assert_eq!(bucket_values(&before), vec!["Rock"]);

    add_genre_album(&env, "B", "B", "Jazz")?;
    let _events = server.control_update(ControlUpdate::preserving()).await?;

    let event = next_message(&mut socket, "CONFIG_UPDATE").await?;
    assert_eq!(event["type"], json!("CONFIG_UPDATE"));
    assert!(event["revision"].is_u64());
    let snapshot: Value = server.get("/api/init").await?.json().await?;
    assert!(snapshot.get("logic").is_none());
    assert_eq!(snapshot["facets"]["genre"], json!(["Rock", "Jazz"]));

    let after: Value = server
        .post_json("/api/view", &json!({ "split": [{ "facet": "genre" }] }))
        .await?
        .json()
        .await?;
    assert_eq!(bucket_values(&after), vec!["Rock", "Jazz"]);

    server.shutdown().await
}

/// A wrong facet values result fails the pass and keeps the old index and
/// facet value order.
/// This catches a failed pass that swaps half-built state into the daemon.
#[tokio::test]
async fn a_bad_facet_values_result_fails_the_pass_and_keeps_the_old_state() -> Result<()>
{
    let env = TestEnv::blank()?;
    env.write_config(FAILING_CONFIG)?;
    add_genre_album(&env, "A", "A", "Rock")?;
    let mut server = TestServer::start(&env).await?;
    let mut socket = TestSocket::connect(&server).await?;
    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(init["facets"]["genre"], json!(["Rock"]));
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));

    add_genre_album(&env, "B", "B", "Jazz")?;
    let events = server.control_update(ControlUpdate::preserving()).await?;
    assert!(
        events.iter().any(|event| event["event"] == json!("failed")),
        "{events:?}"
    );

    assert_eq!(
        server
            .view_targets(&json!({ "media": "album" }))
            .await?
            .len(),
        1
    );

    let mut fresh = TestSocket::connect(&server).await?;
    let init: Value = serde_json::from_str(&fresh.next_text().await?)?;
    assert_eq!(init["facets"]["genre"], json!(["Rock"]));
    let sessions: Value = serde_json::from_str(&fresh.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));

    drop(fresh);
    drop(socket);
    server.shutdown().await
}

const PARTIAL_FACET_CONFIG: &str = r#"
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

d.facet("genre", {
    reads = "album.tags.genre",
    select = function(genre) return genre end,
    values = { "Zed", "Jazz", "Jazz" },
})
"#;

/// A partial facet values priority list orders observed values, drops duplicate
/// and unobserved entries, and puts the remaining observed values in natural
/// tail order in the snapshot and View buckets.
/// This catches exact-permutation validation and a wrong tail order.
#[tokio::test]
async fn a_partial_facet_values_order_keeps_the_natural_tail() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(PARTIAL_FACET_CONFIG)?;
    add_genre_album(&env, "A", "A", "Rock")?;
    add_genre_album(&env, "B", "B", "Jazz")?;
    add_genre_album(&env, "C", "C", "Country")?;
    let mut server = TestServer::start(&env).await?;

    let snapshot: Value = server.get("/api/init").await?.json().await?;
    assert_eq!(
        snapshot["facets"]["genre"],
        json!(["Jazz", "Country", "Rock"])
    );

    let split = server
        .post_json("/api/view", &json!({ "split": [{ "facet": "genre" }] }))
        .await?
        .json()
        .await?;
    assert_eq!(bucket_values(&split), vec!["Jazz", "Country", "Rock"]);

    server.shutdown().await
}

const GATED_FACET_CONFIG: &str = r#"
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

d.facet("genre", {
    reads = "album.tags.genre",
    select = function(genre) return genre end,
    values = function(values)
        local gate = d.str.trim(d.fs.read(
            d.fs.joinpath(REGISTRY.config_dir, "../cache/facet_gate.txt")))
        if gate == "deny" and #values > 1 then
            return { "" }
        end
        return values
    end,
})
"#;

/// A new Entity missed by a failed facet values pass enters the index on the
/// next preserving pass after the external condition becomes valid.
/// This catches compile state that records a root before the index accepts it.
#[tokio::test]
async fn failed_pass_retries_a_new_entity_on_the_next_preserving_pass() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(GATED_FACET_CONFIG)?;
    env.write("cache/facet_gate.txt", "deny")?;
    add_genre_album(&env, "A", "A", "Rock")?;
    let mut server = TestServer::start(&env).await?;

    add_genre_album(&env, "B", "B", "Jazz")?;
    let failed = server.control_update(ControlUpdate::forcing()).await?;
    assert!(
        failed.iter().any(|event| event["event"] == json!("failed")),
        "{failed:?}"
    );
    assert_eq!(
        server
            .view_targets(&json!({ "media": "album" }))
            .await?
            .len(),
        1,
        "the failed pass keeps the old index"
    );

    env.write("cache/facet_gate.txt", "allow")?;
    let retried = server.control_update(ControlUpdate::preserving()).await?;
    assert_eq!(
        retried.last().expect("finished")["failed"],
        json!(0),
        "{retried:?}"
    );
    assert_eq!(
        server
            .view_targets(&json!({ "media": "album" }))
            .await?
            .len(),
        2,
        "the next preserving pass adds the missed Entity"
    );

    server.shutdown().await
}

/// A changed Entity missed by a failed facet values pass updates in the index
/// on the next preserving pass after the external condition becomes valid.
/// This catches compile state that records a tracked root before acceptance.
#[tokio::test]
async fn failed_pass_retries_an_updated_entity_on_the_next_preserving_pass() -> Result<()>
{
    let env = TestEnv::blank()?;
    env.write_config(GATED_FACET_CONFIG)?;
    env.write("cache/facet_gate.txt", "deny")?;
    add_genre_album(&env, "A", "A", "Rock")?;
    add_genre_album(&env, "B", "B1", "Rock")?;
    let mut server = TestServer::start(&env).await?;
    assert_eq!(album_ids(&server).await?, ["Artist - A", "Artist - B1"]);

    add_genre_album(&env, "B", "B2", "Jazz")?;
    let failed = server.control_update(ControlUpdate::forcing()).await?;
    assert!(
        failed.iter().any(|event| event["event"] == json!("failed")),
        "{failed:?}"
    );
    assert_eq!(album_ids(&server).await?, ["Artist - A", "Artist - B1"]);

    env.write("cache/facet_gate.txt", "allow")?;
    let retried = server.control_update(ControlUpdate::preserving()).await?;
    assert_eq!(
        retried.last().expect("finished")["failed"],
        json!(0),
        "{retried:?}"
    );
    assert_eq!(album_ids(&server).await?, ["Artist - A", "Artist - B2"]);

    server.shutdown().await
}

async fn album_ids(server: &TestServer) -> Result<Vec<String>> {
    let mut ids: Vec<String> = Vec::new();
    for target in server.view_targets(&json!({ "media": "album" })).await? {
        ids.push(target["id"].as_str().expect("album id").to_string());
    }
    ids.sort();
    Ok(ids)
}

/// A failed pass retries both a new Entity and a removed Entity on the next
/// preserving pass after the external condition becomes valid.
/// This catches fix logic that records removals before the index accepts them.
#[tokio::test]
async fn failed_pass_retries_removals_on_the_next_preserving_pass() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(GATED_FACET_CONFIG)?;
    env.write("cache/facet_gate.txt", "deny")?;
    add_genre_album(&env, "A", "A", "Rock")?;
    add_genre_album(&env, "C", "C", "Rock")?;
    let mut server = TestServer::start(&env).await?;
    assert_eq!(album_ids(&server).await?, ["Artist - A", "Artist - C"]);

    env.remove("library/C")?;
    add_genre_album(&env, "B", "B", "Jazz")?;
    let failed = server.control_update(ControlUpdate::forcing()).await?;
    assert!(
        failed.iter().any(|event| event["event"] == json!("failed")),
        "{failed:?}"
    );
    assert_eq!(album_ids(&server).await?, ["Artist - A", "Artist - C"]);

    env.write("cache/facet_gate.txt", "allow")?;
    let retried = server.control_update(ControlUpdate::preserving()).await?;
    assert_eq!(
        retried.last().expect("finished")["failed"],
        json!(0),
        "{retried:?}"
    );
    assert_eq!(album_ids(&server).await?, ["Artist - A", "Artist - B"]);

    server.shutdown().await
}

const HOOK_FAIL_CONFIG: &str = r#"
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

d.filter("safe", {
    reads = "album.tags.album",
    match = function(album)
        if album == "Bad" then
            error("logic exploded")
        end
        return true
    end,
})
"#;

/// A Logic hook failure emits one Failed event with the Entity Media type and
/// dir, leaves the Entity indexed, and does not stop the pass.
///
/// The failure this catches is a hook failure that becomes a whole-pass error,
/// drops the Entity, or reports no Media type and dir.
#[tokio::test]
async fn a_logic_hook_failure_emits_one_entity_failed_event() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(HOOK_FAIL_CONFIG)?;
    add_genre_album(&env, "A", "Good", "Rock")?;
    let mut server = TestServer::start(&env).await?;

    add_genre_album(&env, "B", "Bad", "Jazz")?;
    let events = server.control_update(ControlUpdate::preserving()).await?;

    let failed = events
        .iter()
        .find(|event| event["event"] == json!("failed"))
        .expect("a Failed event");
    assert_eq!(failed["media_type"], json!("album"), "{failed}");
    let dir = failed["dir"].as_str().expect("an Entity dir");
    assert!(dir.ends_with("library/B"), "{failed}");
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|error| error.contains("logic exploded")),
        "{failed}"
    );
    assert!(!events.iter().any(|event| {
        event["event"] == json!("failed") && event["media_type"] == json!("-")
    }));
    let finished = events.last().expect("finished");
    assert_eq!(finished["failed"], json!(1), "{finished}");
    assert_eq!(
        server
            .view_targets(&json!({ "media": "album" }))
            .await?
            .len(),
        2,
        "the Entity stays indexed with an empty evaluation"
    );

    server.shutdown().await
}
