//! `datamile update` runs one pass over every root from Lua in local mode and
//! through a running daemon.

use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

mod common;

use common::{Daemon, free_port, stderr, write};

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");
const ALBUM_MEDIA: &str = include_str!("../../datamile-tests/fixtures/album_media.lua");
const READY_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct Fixture {
    _root: TempDir,
    config_dir: PathBuf,
    lib: PathBuf,
    home: PathBuf,
    port: u16,
}

impl Fixture {
    fn new() -> Self {
        let root = TempDir::new().expect("temp");
        let config_dir = root.path().join("config");
        let lib = root.path().join("library");
        let home = root.path().join("home");
        let port = free_port();

        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::create_dir_all(lib.join("A")).expect("album dir");
        std::fs::create_dir_all(&home).expect("home");
        write(
            &lib.join("A/album.toml"),
            "album = \"Album A\"\nalbumartist = \"Artist\"\n",
        );
        write(&lib.join("A/book.toml"), "title = \"Book A\"\n");
        write(&config_dir.join("init.lua"), &config(root.path(), port));

        Self {
            _root: root,
            config_dir,
            lib,
            home,
            port,
        }
    }

    async fn update(&self, args: &[&str]) -> Output {
        tokio::process::Command::new(BIN)
            .arg("--config")
            .arg(&self.config_dir)
            .arg("--silent")
            .arg("update")
            .args(args)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(Stdio::null())
            .output()
            .await
            .expect("run datamile update")
    }

    async fn start_daemon(&self) -> Daemon {
        let child = tokio::process::Command::new(BIN)
            .arg("--config")
            .arg(&self.config_dir)
            .arg("--silent")
            .arg("server")
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn daemon");
        let daemon = Daemon::new(child);
        self.wait_ready().await;
        daemon
    }

    async fn wait_ready(&self) {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;
        let url = format!("http://127.0.0.1:{}/api/identity", self.port);

        while tokio::time::Instant::now() < deadline {
            if let Ok(response) = client.get(&url).send().await
                && response.status().is_success()
            {
                return;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        panic!("daemon on port {} never answered /api/identity", self.port);
    }
}

fn config(root: &Path, port: u16) -> String {
    format!(
        r#"
d.config({{
    storage = {{ cache = "{cache}" }},
    server = {{ port = {port} }},
    mpd = {{ enabled = false }},
}})
{ALBUM_MEDIA}
local book = d.media("book", {{
    init = "../library",
    select = function(dir) return d.fs.roots(dir, "book.toml") end,
    id = function(ctx) return ctx.tags.title end,
}})
book.tag("title", function(ctx)
    return d.fs.read_toml(ctx.path .. "/book.toml").title
end)
"#,
        cache = root.join("cache").display(),
        port = port,
    )
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("read lock"))
        .expect("lock json")
}

/// Runs a forced update and checks that both shared-directory roots have
/// their Lock files with the expected Entity ids.
async fn assert_force_compiles_both_roots(fixture: &Fixture) {
    let output = fixture.update(&["--force"]).await;

    assert!(output.status.success(), "{}", stderr(&output));
    let album = read_json(&fixture.lib.join("A/album.lock.json"));
    let book = read_json(&fixture.lib.join("A/book.lock.json"));
    assert_eq!(album["album"]["id"], json!("Artist - Album A"));
    assert_eq!(book["book"]["id"], json!("Book A"));
}

/// A forced local pass compiles every discovered root, including a root of
/// another Media type in the same directory.
///
/// The failure this catches is a pass that compiles only one Media type. A
/// missing or stale Lock for either root fails the assertions.
#[tokio::test]
async fn update_force_compiles_every_root_locally() {
    let fixture = Fixture::new();

    assert_force_compiles_both_roots(&fixture).await;
}

/// A forced pass through a running daemon compiles every discovered root,
/// including both Media types in the shared directory.
///
/// The failure this catches is a daemon request that narrows the pass to one
/// Media type. A missing or stale Lock for either root fails the assertions.
#[tokio::test]
async fn update_force_compiles_every_root_through_daemon() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    assert_force_compiles_both_roots(&fixture).await;
}
