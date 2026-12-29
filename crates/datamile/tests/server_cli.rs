//! `datamile server` process results: a graceful stop exits zero.

use std::process::Stdio;
use std::time::Duration;

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_datamile");

fn free_port() -> u16 {
    let listener =
        std::net::TcpListener::bind("127.0.0.1:0").expect("bind free port probe");
    listener.local_addr().expect("probe addr").port()
}

fn write_server_config(root: &TempDir, port: u16) -> std::path::PathBuf {
    let config_dir = root.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    std::fs::create_dir_all(root.path().join("cache")).expect("cache dir");
    std::fs::create_dir_all(root.path().join("home")).expect("home dir");
    let config_path = config_dir.join("init.lua");
    std::fs::write(
        &config_path,
        format!(
            r#"
d.config({{
    storage = {{ cache = "{}" }},
    server = {{ host = "127.0.0.1", port = {port} }},
    mpd = {{ enabled = false }},
}})
"#,
            root.path().join("cache").display()
        ),
    )
    .expect("write config");
    config_path
}

async fn wait_ready(port: u16) {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let url = format!("http://127.0.0.1:{port}/api/init");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);

    while tokio::time::Instant::now() < deadline {
        if let Ok(response) = client.get(&url).send().await
            && response.status().is_success()
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    panic!("the daemon on port {port} never answered /api/init");
}

/// A graceful stop lets the server exit with status 0.
///
/// The failure this catches is a server command that reports a graceful stop
/// as a failed run.
#[tokio::test]
async fn graceful_reload_stop_exits_zero() {
    let root = TempDir::new().expect("temp dir");
    let port = free_port();
    let config_path = write_server_config(&root, port);
    let home = root.path().join("home");

    let child = tokio::process::Command::new(BIN)
        .arg("server")
        .arg("--config")
        .arg(config_path.parent().expect("config dir"))
        .env("HOME", &home)
        .env_remove("DATAMILE_CONFIG_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn server");
    wait_ready(port).await;

    let new_port = free_port();
    let _ = write_server_config(&root, new_port);
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let response = client
        .post(format!("http://127.0.0.1:{port}/api/reload"))
        .send()
        .await
        .expect("reload request");
    assert_eq!(response.status(), reqwest::StatusCode::OK);

    let output = tokio::time::timeout(Duration::from_secs(30), child.wait_with_output())
        .await
        .expect("server did not stop")
        .expect("wait for server");
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "a graceful stop must exit 0: {stderr}"
    );
    assert!(
        stderr.contains("Datamile Server stopped"),
        "the graceful stop log line is missing: {stderr}"
    );
}
