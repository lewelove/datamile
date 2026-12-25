//! Empty playback sessions, disabled MPD behavior, and update session frames
//! at the socket seam.

use std::net::TcpListener;
use std::time::Duration;

use anyhow::Result;
use datamile_tests::{TestEnv, TestHandshake, TestServer, TestSocket};
use reqwest::StatusCode;
use serde_json::{Value, json};

const QUIET_WAIT: Duration = Duration::from_millis(300);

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
    let response = server
        .post_json("/api/update", &json!({ "force": true }))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);

    let frames = read_until_quiet(&mut socket).await?;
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

/// A minimal MPD server that answers the actor's first sample with one queue
/// item at `<music_directory>/A/01.flac`.
async fn fake_mpd_server() -> (
    u16,
    tokio::task::JoinHandle<()>,
    tokio::sync::oneshot::Receiver<()>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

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

                    if names_status {
                        write_half
                            .write_all(
                                b"volume: 80\nrepeat: 0\nrandom: 0\nsingle: 0\n\
                                  consume: 0\nplaylist: 1\nplaylistlength: 1\n\
                                  state: play\nsong: 0\nsongid: 7\nelapsed: 0.000\n\
                                  duration: 100.000\nxfade: 0\nlist_OK\n\
                                  file: A/01.flac\nduration: 100.000\nPos: 0\n\
                                  Id: 7\nTitle: One\nlist_OK\nOK\n",
                            )
                            .await
                            .expect("write fake MPD sample");
                        if let Some(sampled) = sampled.take() {
                            let _ = sampled.send(());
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
    let response = server
        .post_json("/api/update", &json!({ "force": true }))
        .await?;
    assert_eq!(response.status(), StatusCode::OK);

    let frames = read_until_quiet(&mut socket).await?;
    let session_at = frames
        .iter()
        .position(|frame| {
            frame["type"] == json!("SESSIONS") || frame["type"] == json!("SESSIONS_DELTA")
        })
        .expect("changed owners must send a session frame");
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

/// A new socket on a daemon with MPD enabled and no MPD server gets the empty
/// stopped session in the full `SESSIONS` frame after `INIT`. This catches a
/// missing or mis-shaped session object before the first sample.
#[tokio::test]
async fn new_socket_gets_the_empty_stopped_session_before_the_first_sample() -> Result<()>
{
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

    let mpd = &sessions["mpd"];
    assert_eq!(mpd["state"], json!("stopped"));
    assert_eq!(mpd["volume"], json!(0));
    assert_eq!(mpd["repeat"], json!(false));
    assert_eq!(mpd["random"], json!(false));
    assert_eq!(mpd["single"], json!("disabled"));
    assert_eq!(mpd["consume"], json!(false));
    assert_eq!(mpd["crossfade"], json!(0.0));
    assert_eq!(mpd["elapsed"], json!(0.0));
    assert_eq!(mpd["duration"], Value::Null);
    assert_eq!(mpd["current"], Value::Null);
    assert_eq!(mpd["items"], json!([]));

    drop(socket);
    server.shutdown().await
}

/// With MPD disabled, the full `SESSIONS` frame keeps `mpd: null`. This catches
/// a disabled daemon that sends a session object instead of null.
#[tokio::test]
async fn disabled_mpd_sends_a_null_session() -> Result<()> {
    let env = TestEnv::blank()?;
    env.write_config(&config(&env, "{ enabled = false }"))?;
    let mut server = TestServer::start(&env).await?;
    let TestHandshake {
        socket,
        init: _,
        sessions,
    } = TestSocket::connect_with_frames(&server).await?;

    assert_eq!(sessions["mpd"], Value::Null);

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
