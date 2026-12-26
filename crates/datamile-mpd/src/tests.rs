use serde_json::json;

use crate::actor::MpdEngine;
use crate::commands::MpdCommand;
use crate::config::MpdConfig;

/// Every field has a sane default, and MPD starts disabled.
#[test]
fn mpd_config_defaults_point_at_localhost() {
    let config = MpdConfig::default();

    assert!(!config.enabled);
    assert_eq!(config.host, "127.0.0.1");
    assert_eq!(config.port, 6600);
    assert_eq!(config.music_directory, None);
    assert_eq!(config.addr(), "127.0.0.1:6600");
}

/// Partial declarations keep the defaults for the omitted fields.
#[test]
fn mpd_config_partial_keeps_defaults() {
    let config: MpdConfig = serde_json::from_str(r#"{ "port": 7000 }"#).expect("parse");

    assert_eq!(config.host, "127.0.0.1");
    assert_eq!(config.port, 7000);
    assert!(!config.enabled);
}

/// The block round-trips, including an explicit music directory.
#[test]
fn mpd_config_round_trips() {
    let config = MpdConfig {
        enabled: false,
        host: "mpd.local".to_string(),
        port: 6601,
        music_directory: Some("~/library".to_string()),
    };

    let json = serde_json::to_value(&config).expect("serialize");
    let back: MpdConfig = serde_json::from_value(json).expect("deserialize");

    assert_eq!(config, back);
}

/// Enabled MPD requires an existing absolute music directory and the error
/// names the key and path.
#[test]
fn mpd_music_directory_validation_names_the_key() {
    let root = tempfile::TempDir::new().expect("temp dir");
    let dir = root.path().join("music");
    std::fs::create_dir_all(&dir).expect("music dir");

    let missing = MpdConfig {
        enabled: true,
        ..MpdConfig::default()
    };
    let error = missing
        .music_directory_path()
        .expect_err("missing directory must fail");
    assert!(error.contains("mpd.music_directory"), "{error}");

    let relative = MpdConfig {
        enabled: true,
        music_directory: Some("../library".to_string()),
        ..MpdConfig::default()
    };
    let error = relative
        .music_directory_path()
        .expect_err("relative directory must fail");
    assert!(error.contains("mpd.music_directory"), "{error}");
    assert!(error.contains("../library"), "{error}");

    let absent = MpdConfig {
        enabled: true,
        music_directory: Some(root.path().join("gone").display().to_string()),
        ..MpdConfig::default()
    };
    let error = absent
        .music_directory_path()
        .expect_err("missing path must fail");
    assert!(error.contains("mpd.music_directory"), "{error}");
    assert!(error.contains("gone"), "{error}");

    let mut absolute = MpdConfig {
        enabled: true,
        music_directory: Some(dir.display().to_string()),
        ..MpdConfig::default()
    };
    absolute
        .canonicalize_music_directory()
        .expect("canonical directory");
    assert_eq!(
        absolute.music_directory.as_deref(),
        dir.canonicalize().expect("canonical").to_str()
    );

    let mut disabled = MpdConfig {
        music_directory: Some("../library".to_string()),
        ..MpdConfig::default()
    };
    disabled
        .canonicalize_music_directory()
        .expect("disabled MPD ignores the directory rule");
}

/// A malformed host is refused whether MPD is enabled or disabled, and names
/// the host value.
#[test]
fn mpd_host_validation_always_runs() {
    for enabled in [false, true] {
        for host in ["", "bad host", "box_lan", "[::1]", "host:6600"] {
            let mut config = MpdConfig {
                enabled,
                host: host.to_string(),
                music_directory: (enabled).then(|| "/".to_string()),
                ..MpdConfig::default()
            };
            let error = config
                .canonicalize_music_directory()
                .expect_err("bad host must fail");
            assert!(error.contains("mpd.host"), "{error}");
            assert!(error.contains(&format!("'{host}'")), "{error}");
        }
    }

    for host in ["mpd.local", "127.0.0.1", "fd00::1"] {
        let mut config = MpdConfig {
            host: host.to_string(),
            ..MpdConfig::default()
        };
        config
            .canonicalize_music_directory()
            .expect("valid host must pass");
    }
}

/// An IPv6 host is bracketed in the dial address.
#[test]
fn an_ipv6_host_is_bracketed_in_the_dial_address() {
    let config = MpdConfig {
        host: "fd00::1".to_string(),
        port: 6600,
        ..MpdConfig::default()
    };

    assert_eq!(config.addr(), "[fd00::1]:6600");
}

/// A detached engine fails each command with the operation name.
#[test]
fn unavailable_engine_errors_name_the_operation() {
    let engine = MpdEngine::unavailable();

    let error = engine
        .execute(MpdCommand::Clear)
        .expect_err("a detached engine has no connection");
    assert!(error.contains("clear"), "{error}");

    let error = engine
        .execute(MpdCommand::Remove { id: 7 })
        .expect_err("a detached engine has no connection");
    assert!(error.contains("remove"), "{error}");
}

/// Each `d.mpd` command names its operation for connection-down errors.
#[test]
fn command_operations_are_stable() {
    let cases = [
        (MpdCommand::Clear, "clear"),
        (MpdCommand::Shuffle, "shuffle"),
        (MpdCommand::Remove { id: 7 }, "remove"),
        (MpdCommand::Move { id: 7, position: 2 }, "move"),
    ];

    for (command, name) in cases {
        assert_eq!(command.operation(), name);
    }
}

/// The `single` mode serialization stays lowercase for the session object.
#[test]
fn single_mode_serializes_lowercase() {
    assert_eq!(
        serde_json::to_value(crate::SingleMode::Disabled).expect("serialize"),
        json!("disabled")
    );
    assert_eq!(
        serde_json::to_value(crate::SingleMode::Oneshot).expect("serialize"),
        json!("oneshot")
    );
}

/// Connection loss clears the stored sample so no stale session remains.
///
/// The failure this catches is a sample cache that keeps the last value after
/// the connection closes.
#[tokio::test]
async fn connection_loss_clears_the_sample() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake MPD");
    let addr = listener.local_addr().expect("fake MPD address");
    let (close_tx, close_rx) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);
        write_half
            .write_all(b"OK MPD 0.23.3\n")
            .await
            .expect("greeting");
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
                let mut status = false;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        break;
                    }
                    if line.trim() == "command_list_end" {
                        break;
                    }
                    status |= line.trim() == "status";
                }
                if status {
                    write_half
                        .write_all(
                            b"volume: 80\nrepeat: 0\nrandom: 0\nsingle: 0\nconsume: 0\nplaylist: 1\nplaylistlength: 1\nstate: play\nsong: 0\nsongid: 7\nelapsed: 0.000\nduration: 100.000\nxfade: 0\nlist_OK\nfile: A/01.flac\nduration: 100.000\nPos: 0\nId: 7\nTitle: One\nlist_OK\nOK\n",
                        )
                        .await
                        .expect("sample");
                    close_rx.await.expect("fake server close signal");
                    return;
                }
                write_half.write_all(b"OK\n").await.expect("ok");
            } else {
                write_half.write_all(b"OK\n").await.expect("ok");
            }
        }
    });

    let (shutdown, shutdown_rx) = tokio::sync::watch::channel(false);
    let (engine, _samples) = crate::start_actor(addr.to_string(), shutdown_rx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while engine.latest_sample().is_none() {
        assert!(std::time::Instant::now() < deadline, "no first sample");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let _ = close_tx.send(());
    while engine.latest_sample().is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "connection loss kept the old sample"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    let _ = shutdown.send(true);
    server.await.expect("fake server task");
}
