//! Empty playback sessions, disabled MPD behavior, and update session frames
//! at the socket seam.

use std::ffi::OsString;
use std::net::TcpListener;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::symlink;
use std::time::Duration;

use anyhow::Result;
use datamile_tests::{
    ControlUpdate, TestEnv, TestHandshake, TestServer, TestSocket, WAIT,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

const FRAME_WAIT: Duration = Duration::from_secs(5);

fn unused_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind probe");
    let port = listener.local_addr().expect("probe addr").port();
    drop(listener);
    port
}

fn config(env: &TestEnv, mpd: &str) -> String {
    format!(
        r#"
d.config({{
    storage = {{ cache = "{cache}" }},
    server = {{ host = "127.0.0.1", port = 0 }},
    mpd = {mpd},
}})
"#,
        cache = env.cache().display(),
    )
}

const ALBUM_MEDIA: &str = include_str!("../fixtures/album_media.lua");

fn album_config(env: &TestEnv, mpd: &str) -> String {
    format!("{}\n{ALBUM_MEDIA}", config(env, mpd))
}

async fn read_until_frame(
    socket: &mut TestSocket,
    mut done: impl FnMut(&Value) -> bool,
) -> Result<Vec<Value>> {
    let mut frames = Vec::new();
    loop {
        let text = tokio::time::timeout(FRAME_WAIT, socket.next_text())
            .await
            .expect("socket frame timeout")?;
        let frame: Value = serde_json::from_str(&text)?;
        let finished = done(&frame);
        frames.push(frame);
        if finished {
            return Ok(frames);
        }
    }
}

async fn update_sends_no_session_frame(env: &TestEnv) -> Result<()> {
    let mut server = TestServer::start(env).await?;
    let TestHandshake {
        mut socket,
        init,
        sessions: _,
    } = TestSocket::connect_with_frames(&server).await?;
    let init_revision = init["revision"].as_u64().expect("revision");

    env.write(
        "library/A/album.toml",
        "album = \"A2\"\nalbumartist = \"Artist\"\n",
    )?;
    let _events = server.control_update(ControlUpdate::forcing()).await?;

    env.write(
        "library/A/album.toml",
        "album = \"A3\"\nalbumartist = \"Artist\"\n",
    )?;
    let _events = server.control_update(ControlUpdate::forcing()).await?;
    let frames = read_until_frame(&mut socket, |frame| {
        frame["type"] == json!("MEDIA_UPDATE")
            && frame["changed"].as_array().is_some_and(|changed| {
                changed
                    .iter()
                    .any(|id| id.as_str().is_some_and(|id| id.contains("A3")))
            })
    })
    .await?;
    assert!(!frames.is_empty(), "the update must publish frames");
    assert!(
        frames.iter().all(|frame| {
            frame["type"] != json!("SESSIONS") && frame["type"] != json!("SESSIONS_DELTA")
        }),
        "an update with unchanged owners sent a session frame: {frames:?}"
    );
    assert!(
        frames.iter().any(|frame| {
            frame["revision"]
                .as_u64()
                .is_some_and(|revision| revision > init_revision)
        }),
        "the update must advance the revision: {frames:?}"
    );

    drop(socket);
    server.shutdown().await
}

async fn write_fake_mpd_sample(write_half: &mut OwnedWriteHalf, volume: u8) {
    let sample = format!(
        "volume: {volume}\nrepeat: 0\nrandom: 0\nsingle: 0\nconsume: 0\nplaylist: 1\nplaylistlength: 1\nstate: play\nsong: 0\nsongid: 7\nelapsed: 0.000\nduration: 100.000\nxfade: 0\nlist_OK\nfile: A/01.flac\nduration: 100.000\nPos: 0\nId: 7\nTitle: One\nlist_OK\nOK\n"
    );
    write_half
        .write_all(sample.as_bytes())
        .await
        .expect("write fake MPD sample");
}

async fn read_fake_mpd_command_list(reader: &mut BufReader<OwnedReadHalf>) -> bool {
    let mut line = String::new();
    let mut names_status = false;
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let command = line.trim();
        if command == "command_list_end" {
            break;
        }
        names_status |= command == "status";
    }
    names_status
}

/// A minimal MPD server that answers the actor's first sample with one queue
/// item at `<music_directory>/A/01.flac`.
async fn fake_mpd_server() -> (
    u16,
    tokio::task::JoinHandle<()>,
    tokio::sync::oneshot::Receiver<()>,
) {
    fake_mpd_server_with_hold(None).await
}

async fn fake_mpd_server_with_hold(
    hold: Option<Duration>,
) -> (
    u16,
    tokio::task::JoinHandle<()>,
    tokio::sync::oneshot::Receiver<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake MPD");
    let addr = listener.local_addr().expect("fake MPD address");
    let (sampled, sampled_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        write_half
            .write_all(b"OK MPD 0.23.3\n")
            .await
            .expect("write fake MPD greeting");
        let mut line = String::new();
        let mut sampled = Some(sampled);

        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }

            match line.trim() {
                "idle" => {}
                "command_list_ok_begin" | "command_list_begin" => {
                    if read_fake_mpd_command_list(&mut reader).await {
                        write_fake_mpd_sample(&mut write_half, 80).await;
                        if let Some(sampled) = sampled.take() {
                            let _ = sampled.send(());
                        }
                        if let Some(delay) = hold {
                            tokio::time::sleep(delay).await;
                            return;
                        }
                    } else {
                        write_half
                            .write_all(b"OK\n")
                            .await
                            .expect("write fake MPD command list OK");
                    }
                }
                _ => {
                    write_half
                        .write_all(b"OK\n")
                        .await
                        .expect("write fake MPD OK");
                }
            }
        }
    });

    (addr.port(), task, sampled_rx)
}

struct FakeReconnect {
    port: u16,
    task: tokio::task::JoinHandle<()>,
    sampled: tokio::sync::oneshot::Receiver<()>,
    release: tokio::sync::oneshot::Sender<()>,
}

async fn fake_mpd_reconnect_server() -> FakeReconnect {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake MPD");
    let port = listener.local_addr().expect("fake MPD address").port();
    let (sampled_tx, sampled) = tokio::sync::oneshot::channel();
    let (release, release_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let mut sampled = Some(sampled_tx);
        let mut release = Some(release_rx);
        for (index, volume) in [80_u8, 55].into_iter().enumerate() {
            let (stream, _) = listener.accept().await.expect("fake MPD accept");
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            write_half
                .write_all(b"OK MPD 0.23.3\n")
                .await
                .expect("fake MPD greeting");
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                if line.trim() == "idle" {
                    continue;
                }
                if matches!(line.trim(), "command_list_ok_begin" | "command_list_begin") {
                    if read_fake_mpd_command_list(&mut reader).await {
                        write_fake_mpd_sample(&mut write_half, volume).await;
                        if index == 0 {
                            if let Some(tx) = sampled.take() {
                                let _ = tx.send(());
                            }
                            if let Some(rx) = release.take() {
                                rx.await.expect("fake MPD release");
                            }
                            break;
                        }
                    } else {
                        write_half.write_all(b"OK\n").await.expect("fake MPD OK");
                    }
                } else {
                    write_half.write_all(b"OK\n").await.expect("fake MPD OK");
                }
            }
        }
    });
    FakeReconnect {
        port,
        task,
        sampled,
        release,
    }
}

async fn wait_for_session_frame(
    socket: &mut TestSocket,
    state: &str,
    volume: Option<u8>,
) -> Result<Value> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), socket.next_text()).await {
            Ok(Ok(text)) => {
                let frame: Value = serde_json::from_str(&text)?;
                if frame["type"] == json!("SESSIONS")
                    && frame["mpd"]["state"] == json!(state)
                    && volume.is_none_or(|value| frame["mpd"]["volume"] == json!(value))
                {
                    return Ok(frame);
                }
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => {}
        }
    }
    anyhow::bail!("timed out waiting for session state {state}")
}

/// Waits for one session frame whose text contains `needle`.
async fn wait_for_session_path(socket: &mut TestSocket, needle: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), socket.next_text()).await {
            Ok(Ok(text)) => {
                let frame: Value = serde_json::from_str(&text)?;
                if matches!(frame["type"].as_str(), Some("SESSIONS" | "SESSIONS_DELTA"))
                    && text.contains(needle)
                {
                    return Ok(());
                }
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => {}
        }
    }
    anyhow::bail!("timed out waiting for a session frame with {needle}")
}

/// An index publish with changed item owners sends one session frame after
/// the update frames with the same revision and stores the new owners. This
/// catches a publish that compares item count instead of owner lists or sends
/// the session frame before the update frames.
#[tokio::test]
async fn index_publish_with_changed_owners_sends_one_session_frame() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let (port, fake, sampled) = fake_mpd_server().await;
    let config = std::fs::read_to_string(env.config_path())?.replace(
        "mpd = { enabled = false, music_directory = \"../library\" }",
        &format!(
            "mpd = {{ enabled = true, host = \"127.0.0.1\", port = {port}, music_directory = \"{}\" }}",
            env.library().display()
        ),
    );
    env.write_config(&config)?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), sampled)
        .await
        .expect("fake MPD sample timeout")
        .expect("fake MPD sample signal");

    let TestHandshake {
        mut socket,
        sessions: initial,
        ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(
        initial["mpd"]["items"][0]["owners"][0]["media"],
        json!("album")
    );

    env.remove("library/A")?;
    let _events = server.control_update(ControlUpdate::forcing()).await?;

    env.add_album("B", &["01.flac"])?;
    let _events = server.control_update(ControlUpdate::forcing()).await?;
    let frames = read_until_frame(&mut socket, |frame| {
        frame["type"] == json!("MEDIA_UPDATE")
            && frame["changed"].as_array().is_some_and(|changed| {
                changed
                    .iter()
                    .any(|id| id.as_str().is_some_and(|id| id.contains('B')))
            })
    })
    .await?;
    let is_session = |frame: &Value| {
        frame["type"] == json!("SESSIONS") || frame["type"] == json!("SESSIONS_DELTA")
    };
    let session_count = frames.iter().filter(|frame| is_session(frame)).count();
    assert_eq!(
        session_count, 1,
        "one owner change sends one session frame: {frames:?}"
    );
    let session_at = frames
        .iter()
        .position(is_session)
        .expect("session frame position");
    let session = &frames[session_at];
    assert_eq!(session["mpd"]["items"][0]["owners"], json!([]));
    let update_at = frames[..session_at]
        .iter()
        .rposition(|frame| {
            frame["type"] == json!("MEDIA_UPDATE")
                || frame["type"] == json!("CONFIG_UPDATE")
        })
        .expect("an update frame before the session frame");
    assert_eq!(frames[update_at]["revision"], session["revision"]);

    drop(socket);
    server.shutdown().await?;
    fake.abort();
    Ok(())
}

/// An enabled daemon with no MPD sample sends the unavailable lifecycle
/// object in the full `SESSIONS` frame after `INIT`.
/// This catches a fake stopped session or null before the first sample.
#[tokio::test]
async fn new_socket_gets_unavailable_before_the_first_sample() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(&config(
        &env,
        &format!(
            r#"{{ enabled = true, host = "127.0.0.1", port = {}, music_directory = "{}" }}"#,
            unused_port(),
            env.library().display()
        ),
    ))?;
    let mut server = TestServer::start(&env).await?;
    let TestHandshake {
        socket,
        init: _,
        sessions,
    } = TestSocket::connect_with_frames(&server).await?;

    assert_eq!(sessions["mpd"], json!({ "state": "unavailable" }));

    drop(socket);
    server.shutdown().await
}

/// With MPD disabled, the full `SESSIONS` frame carries the disabled lifecycle
/// object.
#[tokio::test]
async fn disabled_mpd_sends_disabled_session() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(&config(&env, "{ enabled = false }"))?;
    let mut server = TestServer::start(&env).await?;
    let TestHandshake {
        socket,
        init: _,
        sessions,
    } = TestSocket::connect_with_frames(&server).await?;

    assert_eq!(sessions["mpd"], json!({ "state": "disabled" }));

    drop(socket);
    server.shutdown().await
}

/// An update with MPD enabled and no sample sends no session frame but still
/// publishes its update frames and advances the revision. This catches an
/// index publish that always sends a session frame.
#[tokio::test]
async fn update_with_mpd_enabled_and_no_sample_sends_no_session_frame() -> Result<()> {
    let env = TestEnv::blank()?;
    env.add_album("A", &["01.flac"])?;
    env.write_config(&album_config(
        &env,
        &format!(
            r#"{{ enabled = true, host = "127.0.0.1", port = {}, music_directory = "{}" }}"#,
            unused_port(),
            env.library().display()
        ),
    ))?;

    update_sends_no_session_frame(&env).await
}

/// With MPD disabled, an update sends no session frame. This catches an index
/// publish that sends a session frame without an MPD actor.
#[tokio::test]
async fn update_with_mpd_disabled_sends_no_session_frame() -> Result<()> {
    let env = TestEnv::blank()?;
    env.add_album("A", &["01.flac"])?;
    env.write_config(&album_config(&env, "{ enabled = false }"))?;

    update_sends_no_session_frame(&env).await
}

fn write_album_basic_mpd(env: &TestEnv, mpd: &str) -> Result<()> {
    let config = std::fs::read_to_string(env.config_path())?;
    let next: Vec<String> = config
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("mpd = {") {
                format!("    mpd = {{ {mpd} }},")
            } else {
                line.to_string()
            }
        })
        .collect();
    env.write_config(&(next.join("\n") + "\n"))
}

fn enabled_mpd(port: u16, env: &TestEnv) -> String {
    format!(
        "enabled = true, host = \"127.0.0.1\", port = {port}, music_directory = \"{}\"",
        env.library().display()
    )
}

/// Enabling MPD on a reload starts the actor and connects to the fake server.
///
/// The failure this catches is a daemon that only starts the MPD actor at boot.
#[tokio::test]
async fn reload_enabling_mpd_connects_and_samples() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let (port, fake, sampled) = fake_mpd_server().await;
    let mut server = TestServer::start(&env).await?;
    let TestHandshake {
        mut socket,
        sessions,
        ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"], json!({ "state": "disabled" }));

    write_album_basic_mpd(&env, &enabled_mpd(port, &env))?;
    tokio::time::timeout(Duration::from_secs(5), sampled)
        .await
        .expect("MPD actor did not connect after reload")
        .expect("fake MPD sample signal");

    let frames = read_until_frame(&mut socket, |frame| {
        frame["type"] == json!("SESSIONS") && frame["mpd"]["state"] == json!("playing")
    })
    .await?;
    let states: Vec<Value> = frames
        .iter()
        .filter(|frame| frame["type"] == json!("SESSIONS"))
        .map(|frame| frame["mpd"]["state"].clone())
        .collect();
    assert_eq!(states.first(), Some(&json!("unavailable")));
    assert_eq!(states.last(), Some(&json!("playing")));

    let TestHandshake {
        socket, sessions, ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"]["volume"], json!(80));

    drop(socket);
    server.shutdown().await?;
    fake.abort();
    Ok(())
}

/// Disabling MPD on a reload stops the actor and closes its connection.
///
/// The failure this catches is a disabled daemon that keeps the old MPD
/// connection alive.
#[tokio::test]
async fn reload_disabling_mpd_closes_the_connection() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let (port, fake, sampled) = fake_mpd_server().await;
    write_album_basic_mpd(&env, &enabled_mpd(port, &env))?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), sampled)
        .await
        .expect("MPD sample timeout")
        .expect("fake MPD sample signal");
    let TestHandshake {
        mut socket,
        sessions,
        ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"]["volume"], json!(80));

    write_album_basic_mpd(&env, "enabled = false")?;
    let disabled = wait_for_session_frame(&mut socket, "disabled", None).await?;
    assert_eq!(disabled["mpd"], json!({ "state": "disabled" }));
    tokio::time::timeout(Duration::from_secs(5), fake)
        .await
        .expect("old MPD connection stayed open after disable")
        .expect("fake MPD task");

    drop(socket);
    server.shutdown().await
}

/// Changing the MPD address on reload closes the old connection and connects
/// the new address.
///
/// The failure this catches is an actor that stays on the startup address.
#[tokio::test]
async fn reload_changing_mpd_address_switches_connection() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let (port_a, fake_a, sampled_a) = fake_mpd_server().await;
    let (port_b, fake_b, sampled_b) = fake_mpd_server().await;
    write_album_basic_mpd(&env, &enabled_mpd(port_a, &env))?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), sampled_a)
        .await
        .expect("old MPD sample timeout")
        .expect("old fake MPD sample");

    write_album_basic_mpd(&env, &enabled_mpd(port_b, &env))?;
    tokio::time::timeout(Duration::from_secs(5), sampled_b)
        .await
        .expect("new MPD actor did not connect")
        .expect("new fake MPD sample");
    tokio::time::timeout(Duration::from_secs(5), fake_a)
        .await
        .expect("old MPD connection stayed open after address change")
        .expect("old fake MPD task");

    server.shutdown().await?;
    fake_b.abort();
    Ok(())
}

/// Changing only `music_directory` keeps the connection and the current
/// sample.
///
/// The failure this catches is a base update that restarts the MPD actor.
#[tokio::test]
async fn reload_changing_music_directory_keeps_connection_and_sample() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    env.write("other/keep", "")?;
    let (port, fake, sampled) = fake_mpd_server().await;
    write_album_basic_mpd(&env, &enabled_mpd(port, &env))?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), sampled)
        .await
        .expect("MPD sample timeout")
        .expect("fake MPD sample signal");

    let TestHandshake {
        mut socket,
        sessions,
        ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"]["volume"], json!(80));

    write_album_basic_mpd(
        &env,
        &format!(
            "enabled = true, host = \"127.0.0.1\", port = {port}, music_directory = \"{}\"",
            env.path("other").display()
        ),
    )?;
    let new_path = env.path("other/A/01.flac").display().to_string();
    wait_for_session_path(&mut socket, &new_path).await?;
    assert!(!fake.is_finished(), "the connection must stay open");

    drop(socket);
    server.shutdown().await?;
    fake.abort();
    Ok(())
}

/// Connection loss clears the sample and publishes an unavailable session.
///
/// The failure this catches is a stale player session after the MPD socket
/// closes.
#[tokio::test]
async fn connection_loss_publishes_unavailable_session() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let (port, fake, sampled) =
        fake_mpd_server_with_hold(Some(Duration::from_millis(500))).await;
    write_album_basic_mpd(&env, &enabled_mpd(port, &env))?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), sampled)
        .await
        .expect("MPD sample timeout")
        .expect("fake MPD sample signal");

    let TestHandshake {
        mut socket,
        sessions,
        ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"]["state"], json!("playing"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_unavailable = false;
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), socket.next_text()).await {
            Ok(Ok(text)) => {
                let frame: Value = serde_json::from_str(&text)?;
                if frame["type"] == json!("SESSIONS")
                    && frame["mpd"]["state"] == json!("unavailable")
                {
                    saw_unavailable = true;
                    break;
                }
            }
            Ok(Err(error)) => return Err(error),
            Err(_) => {}
        }
    }
    assert!(saw_unavailable, "connection loss must publish unavailable");

    drop(socket);
    server.shutdown().await?;
    fake.abort();
    Ok(())
}

/// A reconnect after connection loss publishes a full player session.
///
/// The failure this catches is a reconnect that leaves the session unavailable
/// or sends a partial frame after the lifecycle state.
#[tokio::test]
async fn reconnect_publishes_a_full_player_session() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let fake = fake_mpd_reconnect_server().await;
    let port = fake.port;
    write_album_basic_mpd(&env, &enabled_mpd(port, &env))?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), fake.sampled)
        .await
        .expect("MPD first sample timeout")
        .expect("fake MPD first sample signal");
    let TestHandshake {
        mut socket,
        sessions,
        ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"]["volume"], json!(80));

    fake.release
        .send(())
        .expect("release fake MPD first stream");
    wait_for_session_frame(&mut socket, "unavailable", None).await?;
    let reconnected = wait_for_session_frame(&mut socket, "playing", Some(55)).await?;
    assert_eq!(reconnected["type"], json!("SESSIONS"));

    drop(socket);
    server.shutdown().await?;
    fake.task.abort();
    Ok(())
}

/// A failed reload keeps the active MPD run and sample.
///
/// The failure this catches is a failed reload that stops or replaces the old
/// MPD actor before the new configuration validates.
#[tokio::test]
async fn failed_reload_keeps_mpd_run_and_sample() -> Result<()> {
    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &["01.flac"])?;
    let (port, fake, sampled) = fake_mpd_server().await;
    write_album_basic_mpd(&env, &enabled_mpd(port, &env))?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), sampled)
        .await
        .expect("MPD sample timeout")
        .expect("fake MPD sample signal");

    env.write_config("d.config({")?;
    server.wait_for_reload_error(WAIT).await?;
    assert!(!fake.is_finished(), "the old connection must stay open");

    let TestHandshake {
        socket, sessions, ..
    } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"]["volume"], json!(80));

    drop(socket);
    server.shutdown().await?;
    fake.abort();
    Ok(())
}

/// A session build failure publishes the unavailable object in the socket
/// frame, while a control `mpd_session` request raises the error naming the
/// path.
///
/// This catches a failed build that drops the frame or hides the path.
#[tokio::test]
async fn failed_session_build_frame_and_control_error_name_the_path() -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let env = TestEnv::new("album_basic")?;
    env.add_album("A", &[])?;
    let bad_target = env
        .library()
        .join(OsString::from_vec(b"bad\xff.flac".to_vec()));
    std::fs::write(&bad_target, "audio")?;
    symlink(&bad_target, env.library().join("A/01.flac"))?;
    let (port, fake, sampled) = fake_mpd_server().await;
    let config = std::fs::read_to_string(env.config_path())?.replace(
        "mpd = { enabled = false, music_directory = \"../library\" }",
        &format!(
            "mpd = {{ enabled = true, host = \"127.0.0.1\", port = {port}, music_directory = \"{}\" }}",
            env.library().display()
        ),
    );
    env.write_config(&config)?;
    let mut server = TestServer::start(&env).await?;
    tokio::time::timeout(Duration::from_secs(5), sampled)
        .await
        .expect("fake MPD sample timeout")
        .expect("fake MPD sample signal");

    let TestHandshake { sessions, .. } = TestSocket::connect_with_frames(&server).await?;
    assert_eq!(sessions["mpd"], json!({ "state": "unavailable" }));

    let stream = tokio::net::UnixStream::connect(env.control_socket_path()).await?;
    let mut client = BufReader::new(stream);
    let version = env!("CARGO_PKG_VERSION");
    let open = format!("{{\"method\":\"open_session\",\"version\":\"{version}\"}}\n");
    client.get_mut().write_all(open.as_bytes()).await?;
    let mut line = String::new();
    client.read_line(&mut line).await?;
    let open_answer: Value = serde_json::from_str(&line)?;
    assert_eq!(open_answer["ok"], true, "{open_answer}");

    client
        .get_mut()
        .write_all(b"{\"method\":\"mpd_session\"}\n")
        .await?;
    line.clear();
    client.read_line(&mut line).await?;
    let answer: Value = serde_json::from_str(&line)?;
    assert_eq!(answer["ok"], false, "{answer}");
    let error = answer["error"].as_str().expect("error text");
    assert!(
        error.contains(&bad_target.canonicalize()?.display().to_string()),
        "{error}"
    );

    drop(client);
    server.shutdown().await?;
    fake.abort();
    Ok(())
}
