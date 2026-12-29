//! Hot reload against a real daemon: edits inside a root, external
//! dependencies, a config reload, removals and the refused-entity retry.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use datamile_tests::{
    ControlUpdate, TestEnv, TestServer, TestSocket, WAIT, action_status,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

const NO_EVENT_WAIT: Duration = Duration::from_millis(500);

/// Adds a compile marker hook that appends the album directory name.
fn append_compile_probe(config: &mut String) {
    config.push_str(
        r#"
album.tag("compile_probe", function(ctx)
    local file = assert(io.open(
        d.fs.joinpath(REGISTRY.config_dir, "../cache/compile_probe.txt"), "a"))
    file:write(d.fs.basename(ctx.path) .. "\n")
    file:close()
    return "ok"
end)
"#,
    );
}

fn compile_probe_marker(env: &TestEnv) -> PathBuf {
    env.path("cache/compile_probe.txt")
}

/// The album count the daemon reports.
async fn album_count(server: &TestServer) -> Result<u64> {
    Ok(server
        .view_targets(&json!({ "media": "album" }))
        .await?
        .len() as u64)
}

async fn wait_for_albums(server: &TestServer, expected: u64) -> Result<()> {
    server
        .wait_until(WAIT, || async {
            album_count(server).await.unwrap_or(u64::MAX) == expected
        })
        .await
}

fn lock_bytes(env: &TestEnv, dir: &str) -> Result<Vec<u8>> {
    Ok(std::fs::read(
        env.path(&format!("library/{dir}/album.lock.json")),
    )?)
}

/// An edit inside a known root recompiles that root and refreshes the lock.
#[tokio::test]
async fn track_edit_recompiles_the_ancestor_root() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    let before = env.read_lock("A", "album")?;
    let before_size = before["album"]["nodes"]["track"][0]["location"]["byte_size"]
        .as_u64()
        .unwrap_or(0);

    env.write("library/A/01.flac", "a much longer audio payload")?;

    server
        .wait_until(WAIT, || async {
            let lock = env.read_lock("A", "album").unwrap_or(Value::Null);
            lock["album"]["nodes"]["track"][0]["location"]["byte_size"]
                .as_u64()
                .unwrap_or(0)
                > before_size
        })
        .await?;

    server.shutdown().await
}

/// Adding a non-lock file under a known album root makes the watcher
/// recompile that album. This catches a watcher that ignores new files such
/// as lyric files written after the first pass.
#[tokio::test]
async fn added_non_lock_file_recompiles_the_album() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    let mut config = std::fs::read_to_string(env.config_path())?;
    append_compile_probe(&mut config);
    env.write_config(&config)?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    let marker = compile_probe_marker(&env);
    assert_eq!(
        std::fs::read_to_string(&marker)?,
        "A\n",
        "the startup pass compiles album A"
    );
    std::fs::write(&marker, "")?;
    env.write("library/A/Lyrics/01 - Song.txt", "words")?;

    server
        .wait_until(WAIT, || async {
            std::fs::read_to_string(&marker).is_ok_and(|text| text == "A\n")
        })
        .await?;

    server.shutdown().await
}

/// Writes under the configured cache root cause no reload, update, revision
/// change, or socket frame, while outside config and media edits keep working.
/// This catches a watcher that classifies daemon-owned files as edits.
#[tokio::test]
async fn cache_root_writes_are_ignored() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    let mut config = std::fs::read_to_string(env.config_path())?;
    config = config.replace(
        r#"storage = { cache = "../cache" },"#,
        r#"storage = { cache = "cache" },"#,
    );
    append_compile_probe(&mut config);
    env.write_config(&config)?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;
    let mut socket = TestSocket::connect(&server).await?;
    let init: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(init["type"], json!("INIT"));
    let sessions: Value = serde_json::from_str(&socket.next_text().await?)?;
    assert_eq!(sessions["type"], json!("SESSIONS"));
    let revision = init["revision"].as_u64().expect("revision");

    let marker = compile_probe_marker(&env);
    assert_eq!(
        std::fs::read_to_string(&marker)?,
        "A\n",
        "the startup pass compiles album A"
    );
    std::fs::write(&marker, "")?;

    env.write("config/cache/objects/item.json", "{}")?;
    let next = tokio::time::timeout(NO_EVENT_WAIT, socket.next_text()).await;
    assert!(next.is_err(), "cache-root writes sent a frame: {next:?}");
    assert_eq!(std::fs::read_to_string(&marker)?, "");
    let after: Value = server.get("/api/init").await?.json().await?;
    assert_eq!(after["revision"].as_u64(), Some(revision));

    env.write("library/A/01.flac", "a much longer audio payload")?;
    server
        .wait_until(WAIT, || async {
            std::fs::read_to_string(&marker).is_ok_and(|text| text == "A\n")
        })
        .await?;

    let mut init = std::fs::read_to_string(env.config_path())?;
    init.push_str(
        "\nd.action(\"reload_probe\", { run = function(_ctx) return true end })\n",
    );
    env.write("config/init.lua", &init)?;
    server
        .wait_until(WAIT, || async {
            action_status(&server, "reload_probe")
                .await
                .unwrap_or(StatusCode::NOT_FOUND)
                != StatusCode::NOT_FOUND
        })
        .await?;

    server.shutdown().await
}

/// An edit the schema never reads keeps the lock unchanged.
#[tokio::test]
async fn unrelated_edit_keeps_the_lock_unchanged() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    env.write("library/A/notes.txt", "first")?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    let before = lock_bytes(&env, "A")?;
    env.write("library/A/notes.txt", "nothing the schema reads")?;

    // The walk includes `notes.txt`, so the edit makes the root dirty and the
    // pass recompiles it. The compile reads only `.flac` files, so the lock
    // bytes stay identical, the outcome is `Unchanged`, and the pass reports
    // no add and no update. This is the same resolution the watcher runs.
    let events = server.control_update(ControlUpdate::preserving()).await?;
    assert!(
        !events.iter().any(|event| event["event"] == json!("added")
            || event["event"] == json!("updated")),
        "{events:?}"
    );
    assert_eq!(lock_bytes(&env, "A")?, before);

    server.shutdown().await
}

/// A vanished marker drops the entity and its state entry, never its lock.
#[tokio::test]
async fn deleting_the_marker_removes_the_root_and_keeps_its_lock() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    env.remove("library/A/album.toml")?;
    wait_for_albums(&server, 0).await?;

    assert!(
        env.path("library/A/album.lock.json").exists(),
        "the lock is never deleted"
    );

    server.shutdown().await
}

/// Removing the whole entity dir removes the entity from the index.
#[tokio::test]
async fn deleting_the_whole_root_removes_the_entity() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    env.remove("library/A")?;
    wait_for_albums(&server, 0).await?;

    server.shutdown().await
}

/// A pasted album is discovered and added.
#[tokio::test]
async fn pasted_album_is_discovered_and_added() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    env.add_album("B", &["01.flac"])?;
    wait_for_albums(&server, 2).await?;
    assert!(env.path("library/B/album.lock.json").exists());

    server.shutdown().await
}

/// The first Entity created in an Init directory that was empty at startup is
/// discovered and indexed, so the daemon watches every declared Init.
#[tokio::test]
async fn first_entity_in_an_empty_init_is_discovered() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 0).await?;

    env.add_album("A", &["01.flac"])?;
    wait_for_albums(&server, 1).await?;
    assert!(env.path("library/A/album.lock.json").exists());

    server.shutdown().await
}

/// A config change reloads the snapshot and actions but never recompiles locks.
#[tokio::test]
async fn config_change_reloads_without_recompiling_locks() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    assert_eq!(
        action_status(&server, "new_action").await?,
        StatusCode::NOT_FOUND
    );
    let before = lock_bytes(&env, "A")?;

    let mut init = std::fs::read_to_string(env.config_path())?;
    init.push_str(
        "\nalbum.tag(\"extra\", function(_ctx) return \"x\" end)\n\
         d.action(\"new_action\", { run = function(_ctx) return true end })\n",
    );
    env.write("config/init.lua", &init)?;

    server
        .wait_until(WAIT, || async {
            action_status(&server, "new_action")
                .await
                .unwrap_or(StatusCode::NOT_FOUND)
                != StatusCode::NOT_FOUND
        })
        .await?;

    assert_eq!(
        lock_bytes(&env, "A")?,
        before,
        "a config reload must not compile"
    );

    server.shutdown().await
}

/// A change in an external dependency recompiles only the root that reads it.
#[tokio::test]
async fn external_dependency_change_recompiles_its_root() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    env.write("external/genre.toml", "genre = \"Jazz\"\n")?;

    server
        .wait_until(WAIT, || async {
            let lock = env.read_lock("A", "album").unwrap_or(Value::Null);
            lock["album"]["tags"]["genre"] == json!("Jazz")
        })
        .await?;

    server.shutdown().await
}

/// A reload that changes the bound address stops the server, so the next start
/// can bind the new address.
#[tokio::test]
async fn a_reload_that_moves_the_bind_stops_the_server() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    let init = std::fs::read_to_string(env.config_path())?.replace(
        "server = { host = \"127.0.0.1\", port = 0 },",
        "server = { host = \"0.0.0.0\", port = 9001 },",
    );
    env.write("config/init.lua", &init)?;

    server.wait_stopped(WAIT).await
}

/// An entity the index refuses is reported and retried on the next pass.
#[tokio::test]
async fn a_refused_entity_is_reported_and_retried() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    // Same tags, so the second dir collides on the id.
    env.add_album("B", &["01.flac"])?;
    env.write(
        "library/B/album.toml",
        "album = \"A\"\nalbumartist = \"Artist\"\n",
    )?;
    let mut server = TestServer::start(&env).await?;

    let first = server.control_update(ControlUpdate::preserving()).await?;
    let refused = first
        .iter()
        .find(|event| event["event"] == json!("failed"))
        .expect("a Failed event");
    assert_eq!(refused["media_type"], json!("album"), "{refused}");
    assert!(
        refused["dir"]
            .as_str()
            .is_some_and(|dir| dir.ends_with("library/B")),
        "{refused}"
    );
    assert!(
        refused["error"]
            .as_str()
            .expect("error")
            .contains("Duplicate media id"),
        "{refused}"
    );
    assert_eq!(
        first.last().expect("finished")["failed"],
        json!(1),
        "{first:?}"
    );

    let second = server.control_update(ControlUpdate::preserving()).await?;
    let retried = second
        .iter()
        .find(|event| event["event"] == json!("failed"))
        .expect("the retry reports the same failure");
    assert_eq!(retried["error"], refused["error"]);

    server.shutdown().await
}

/// A duplicate node path in one media type fails the update pass and keeps the
/// previous index serving.
#[tokio::test]
async fn a_duplicate_path_fails_the_pass_and_keeps_the_previous_index() -> Result<()> {
    let env = TestEnv::blank()?;
    let shared = env.library().join("shared.flac");
    env.write_config(&format!(
        r#"
d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})

local item = d.node("item", {{
    select = function(_ctx) return {{ "{shared}" }} end,
}})

local album = d.media("album", {{
    init = "{library}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx)
        return d.fs.read_toml(ctx.path .. "/album.toml").album
    end,
    nodes = {{ "item" }},
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
"#,
        cache = env.cache().display(),
        library = env.library().display(),
        shared = shared.display(),
    ))?;
    env.write("library/shared.flac", "audio")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    assert_eq!(album_count(&server).await?, 1);

    env.add_album("B", &["01.flac"])?;
    let events = server.control_update(ControlUpdate::preserving()).await?;
    let failed = events
        .iter()
        .find(|event| event["event"] == json!("failed"))
        .expect("a Failed event");
    assert_eq!(failed["media_type"], json!("-"), "{failed}");
    assert_eq!(failed["dir"], Value::Null, "{failed}");
    let error = failed["error"].as_str().expect("error");
    assert!(error.contains("media type 'album'"), "{error}");
    assert!(error.contains("shared.flac"), "{error}");
    assert!(error.contains("is owned by"), "{error}");
    let finished = events.last().expect("finished");
    assert_eq!(finished["event"], json!("finished"), "{finished}");
    assert_eq!(finished["failed"], json!(1), "{finished}");

    assert_eq!(
        album_count(&server).await?,
        1,
        "the previous index stays active"
    );

    server.shutdown().await
}

/// A root the watcher already compiled is clean on the next pass.
#[tokio::test]
async fn watcher_discovered_root_is_clean_on_the_next_pass() -> Result<()> {
    let env = TestEnv::new("hot_reload")?;
    env.add_album("A", &["01.flac"])?;
    let mut server = TestServer::start(&env).await?;
    wait_for_albums(&server, 1).await?;

    env.add_album("B", &["01.flac"])?;
    wait_for_albums(&server, 2).await?;

    let events = server.control_update(ControlUpdate::preserving()).await?;
    assert!(
        !events.iter().any(|event| event["event"] == json!("added")
            || event["event"] == json!("updated")),
        "{events:?}"
    );

    server.shutdown().await
}

/// A config reload replaces the allowed origins in place, and a bare address
/// literal in `server.allowed_origins` admits the Host that names it.
#[tokio::test]
async fn config_reload_refreshes_allowed_origins() -> Result<()> {
    let env = TestEnv::new("multi_type")?;
    let mut server = TestServer::start(&env).await?;

    let before = server
        .client()
        .post(server.url("/api/reset"))
        .header("host", "box.lan:8000")
        .send()
        .await?;
    assert_eq!(before.status(), StatusCode::OK);

    let init = std::fs::read_to_string(env.config_path())?.replace(
        "allowed_origins = { \"box.lan\", \"10.0.0.0/8\" }",
        "allowed_origins = { \"10.0.0.5\", \"[fd00::1]\" }",
    );
    let init = format!(
        "{init}\nd.action(\"reload_probe\", {{ run = function(_ctx) return true end }})\n"
    );
    env.write("config/init.lua", &init)?;

    // The new action is the signal that the reload finished.
    server
        .wait_until(WAIT, || async {
            action_status(&server, "reload_probe")
                .await
                .unwrap_or(StatusCode::NOT_FOUND)
                != StatusCode::NOT_FOUND
        })
        .await?;

    let removed = server
        .client()
        .post(server.url("/api/reset"))
        .header("host", "box.lan:8000")
        .send()
        .await?;
    assert_eq!(removed.status(), StatusCode::FORBIDDEN);

    for host in ["10.0.0.5:8000", "[fd00::1]:8000"] {
        let response = server
            .client()
            .post(server.url("/api/reset"))
            .header("host", host)
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::OK, "host {host}");
    }

    server.shutdown().await
}
