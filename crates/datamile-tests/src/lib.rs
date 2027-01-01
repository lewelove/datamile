//! Fixture and live-server harness for the multi-crate tests.
//!
//! [`TestEnv`] copies one checked-in config into a fresh `TempDir` laid out as
//! sibling directories (`config/`, `library/`, `external/`, `cache/`). Because
//! `config/` is its own directory, a watcher edit under `library/` or
//! `external/` can never look like a config edit.
//!
//! [`TestServer`] loads the real `datamile-server` on a `127.0.0.1:0` listener
//! and talks to it over TCP with `reqwest`. It never touches port 8000, so
//! tests can run in parallel without a free-port race.

mod ws;

pub mod media;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use datamile_server::{ErrorResponse, Server, ShutdownSignal};
use reqwest::{Client, StatusCode};
use serde_json::Value;
use tempfile::TempDir;
pub use ws::{TestHandshake, TestSocket};

/// One typed control update request from a test.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ControlUpdate {
    method: &'static str,
    version: &'static str,
    force: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    jobs: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    config_path: Option<String>,
}

impl ControlUpdate {
    #[must_use]
    pub const fn preserving() -> Self {
        Self {
            method: "update",
            version: env!("CARGO_PKG_VERSION"),
            force: false,
            jobs: None,
            config_path: None,
        }
    }

    #[must_use]
    pub const fn forcing() -> Self {
        Self {
            method: "update",
            version: env!("CARGO_PKG_VERSION"),
            force: true,
            jobs: None,
            config_path: None,
        }
    }

    #[must_use]
    pub const fn with_jobs(mut self, jobs: i64) -> Self {
        self.jobs = Some(jobs);
        self
    }

    #[must_use]
    pub fn with_config_path(mut self, path: String) -> Self {
        self.config_path = Some(path);
        self
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum ControlReply {
    Error(ErrorResponse),
    Event(Value),
}

/// One isolated config tree copied from `fixtures/configs/<name>/`.
pub struct TestEnv {
    root: TempDir,
    config: PathBuf,
    cache: PathBuf,
    home: PathBuf,
}

impl TestEnv {
    /// Copies `fixtures/configs/<name>/init.lua` and the shared external file
    /// into a fresh tree.
    pub fn new(name: &str) -> Result<Self> {
        let env = Self::blank()?;
        fs::copy(
            fixtures_dir().join("configs").join(name).join("init.lua"),
            env.config.join("init.lua"),
        )
        .with_context(|| format!("copy fixture config '{name}'"))?;
        Ok(env)
    }

    /// A fresh tree with every standard directory and the shared external
    /// file, but no `init.lua`. The test writes its own schema.
    pub fn blank() -> Result<Self> {
        let root = TempDir::new().context("temp dir")?;
        let config = root.path().join("config");
        let library = root.path().join("library");
        let external = root.path().join("external");
        let cache = root.path().join("cache");
        let home = root.path().join("home");

        for dir in [&config, &library, &external, &cache, &home] {
            fs::create_dir_all(dir)
                .with_context(|| format!("create {}", dir.display()))?;
        }

        fs::copy(
            fixtures_dir().join("external").join("genre.toml"),
            external.join("genre.toml"),
        )
        .context("copy external genre")?;

        Ok(Self {
            root,
            config,
            cache,
            home,
        })
    }

    #[must_use]
    pub fn config_path(&self) -> PathBuf {
        self.config.join("init.lua")
    }

    /// The isolated home directory for the daemon state and control socket.
    #[must_use]
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The daemon control socket path inside this environment's home.
    #[must_use]
    pub fn control_socket_path(&self) -> PathBuf {
        self.home.join(".local/state/datamile/control.sock")
    }

    #[must_use]
    pub fn cache(&self) -> &Path {
        &self.cache
    }

    /// The media root directory the fixtures select their entities from.
    #[must_use]
    pub fn library(&self) -> PathBuf {
        self.path("library")
    }

    /// The directory that holds files a schema reads from outside its roots.
    #[must_use]
    pub fn external(&self) -> PathBuf {
        self.path("external")
    }

    /// An absolute path below the temp root.
    #[must_use]
    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
    }

    /// Replaces `config/init.lua` with `init`.
    pub fn write_config(&self, init: &str) -> Result<()> {
        self.write("config/init.lua", init)
    }

    /// Finds the one generated state file for `media_type`.
    ///
    /// The path includes two hashes, so tests locate the file by walking
    /// `<cache>/configs/*/roots/<media_type>/*/state.json` instead of
    /// rebuilding the path from a private helper.
    pub fn state_file(&self, media_type: &str) -> Result<PathBuf> {
        let configs = self.cache.join("configs");
        let mut found = Vec::new();

        for config in read_dirs(&configs)? {
            for root in read_dirs(&config.join("roots").join(media_type))? {
                let state = root.join("state.json");
                if state.is_file() {
                    found.push(state);
                }
            }
        }

        anyhow::ensure!(
            found.len() == 1,
            "expected one '{media_type}' state file, found {found:?}"
        );
        Ok(found.remove(0))
    }

    pub fn write(&self, relative: &str, content: &str) -> Result<()> {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, content).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }

    pub fn remove(&self, relative: &str) -> Result<()> {
        let path = self.path(relative);
        if path.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
        Ok(())
    }

    /// Copies one checked-in image to `relative`, usually `<dir>/cover.png`.
    pub fn copy_image(&self, image: &str, relative: &str) -> Result<()> {
        let destination = self.path(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(fixtures_dir().join("images").join(image), destination)
            .with_context(|| format!("copy image '{image}'"))?;
        Ok(())
    }

    /// Writes one album dir with `album.toml` and empty track files.
    pub fn add_album(&self, name: &str, tracks: &[&str]) -> Result<()> {
        let relative = format!("library/{name}");
        self.write(
            &format!("{relative}/album.toml"),
            &format!("album = \"{name}\"\nalbumartist = \"Artist\"\n"),
        )?;
        for track in tracks {
            self.write(&format!("{relative}/{track}"), "audio")?;
        }
        Ok(())
    }

    /// Writes one book dir with `book.toml`.
    pub fn add_book(&self, dir: &str, title: &str) -> Result<()> {
        self.write(
            &format!("library/{dir}/book.toml"),
            &format!("title = \"{title}\"\n"),
        )
    }

    /// Reads a JSON file below the temp root.
    pub fn read_json(&self, relative: &str) -> Result<Value> {
        let path = self.path(relative);
        let text = fs::read_to_string(&path)
            .with_context(|| format!("read {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))
    }

    /// Reads the compiled lock of one entity.
    pub fn read_lock(&self, entity_dir: &str, media_type: &str) -> Result<Value> {
        self.read_json(&format!("library/{entity_dir}/{media_type}.lock.json"))
    }

    /// Reads one action marker the fixture wrote under `cache/`.
    pub fn marker(&self, name: &str) -> Result<String> {
        let path = self.cache.join(format!("{name}.txt"));
        fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
    }
}

/// Every directory entry of `dir`, or an empty list when it does not exist.
fn read_dirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Vec::new());
        }
        Err(error) => return Err(error.into()),
    };

    let mut dirs = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            dirs.push(path);
        }
    }
    Ok(dirs)
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

/// A live daemon on a private loopback port.
pub struct TestServer {
    base_url: String,
    control_socket: PathBuf,
    client: Client,
    shutdown: ShutdownSignal,
    task: Option<tokio::task::JoinHandle<Result<()>>>,
}

impl TestServer {
    /// Loads the real server for `env`, binds `127.0.0.1:0` and serves it.
    ///
    /// `Server::load` completes the initial update pass before it returns, so
    /// the server is ready to answer as soon as `start` resolves.
    pub async fn start(env: &TestEnv) -> Result<Self> {
        let server = Server::load_under_home(env.config_path(), env.home()).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .context("bind loopback")?;
        let addr = listener.local_addr().context("local addr")?;
        let shutdown = server.shutdown();
        let task = tokio::spawn(server.run_on(listener));

        Ok(Self {
            base_url: format!("http://{addr}"),
            control_socket: env.control_socket_path(),
            client: Client::builder().no_proxy().build().context("client")?,
            shutdown,
            task: Some(task),
        })
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    #[must_use]
    pub fn client(&self) -> &Client {
        &self.client
    }

    #[must_use]
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    pub async fn get(&self, path: &str) -> Result<reqwest::Response> {
        self.client
            .get(self.url(path))
            .send()
            .await
            .with_context(|| format!("GET {path}"))
    }

    /// Sends a `HEAD` request, which asks for the headers and no bytes.
    pub async fn head(&self, path: &str) -> Result<reqwest::Response> {
        self.client
            .head(self.url(path))
            .send()
            .await
            .with_context(|| format!("HEAD {path}"))
    }

    pub async fn post_json(&self, path: &str, body: &Value) -> Result<reqwest::Response> {
        self.client
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .with_context(|| format!("POST {path}"))
    }

    /// Sends one View request and returns its response body.
    pub async fn post_view(&self, body: &Value) -> Result<Value> {
        let response = self.post_json("/api/view", body).await?;
        let status = response.status();
        anyhow::ensure!(status.is_success(), "POST /api/view answered {status}");
        response.json().await.context("View body")
    }

    /// Sends one View request and returns its targets.
    pub async fn view_targets(&self, predicate: &Value) -> Result<Vec<Value>> {
        let body = self
            .post_view(&serde_json::json!({ "predicate": predicate }))
            .await?;
        let targets = body["targets"]
            .as_array()
            .cloned()
            .context("View response has no targets array")?;
        Ok(targets)
    }

    /// Sends one control update request and collects its Update events.
    pub async fn control_update(&self, request: ControlUpdate) -> Result<Vec<Value>> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let mut bytes = serde_json::to_vec(&request)?;
        bytes.push(b'\n');

        let stream = tokio::net::UnixStream::connect(&self.control_socket).await?;
        let mut reader = BufReader::new(stream);
        reader.get_mut().write_all(&bytes).await?;
        reader.get_mut().flush().await?;

        let mut events = Vec::new();
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader.read_line(&mut line).await?;
            if read == 0 {
                break;
            }
            match serde_json::from_str::<ControlReply>(line.trim())? {
                ControlReply::Error(error) => {
                    anyhow::ensure!(!error.ok, "the daemon sent an invalid error object");
                    anyhow::bail!("{}", error.error);
                }
                ControlReply::Event(event) => events.push(event),
            }
        }
        Ok(events)
    }

    /// Polls an async `check` until it returns `true` or `timeout` runs out.
    /// This bounds the inotify debounce instead of sleeping for a fixed time.
    pub async fn wait_until<F, Fut>(&self, timeout: Duration, mut check: F) -> Result<()>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if check().await {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                anyhow::bail!(
                    "condition was still false after {timeout:?} at {}",
                    self.base_url
                );
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Polls the control socket until `open_session` rejects the last reload.
    ///
    /// An open session reports `reload_error` after a failed configuration
    /// reload, so this waits for the watcher to finish its attempt.
    pub async fn wait_for_reload_error(&self, timeout: Duration) -> Result<()> {
        self.wait_until(timeout, || async {
            self.control_session_error()
                .await
                .is_ok_and(|error| error.contains("reload_error"))
        })
        .await
    }

    async fn control_session_error(&self) -> Result<String> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let stream = tokio::net::UnixStream::connect(&self.control_socket).await?;
        let mut reader = BufReader::new(stream);
        let request = format!(
            "{{\"method\":\"open_session\",\"version\":\"{}\"}}\n",
            env!("CARGO_PKG_VERSION")
        );
        reader.get_mut().write_all(request.as_bytes()).await?;
        reader.get_mut().flush().await?;

        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        anyhow::ensure!(read > 0, "the control socket sent no open_session answer");
        let answer: Value = serde_json::from_str(&line)?;
        if answer["ok"] == true {
            return Ok(String::new());
        }
        let error = answer["error"]
            .as_str()
            .context("open_session error answer has no error string")?;
        Ok(error.to_string())
    }

    /// Waits for the serve loop to stop on its own, for example after a reload
    /// that moved the bound address.
    pub async fn wait_stopped(&mut self, timeout: Duration) -> Result<()> {
        let Some(task) = self.task.take() else {
            return Ok(());
        };
        tokio::time::timeout(timeout, task)
            .await
            .context("the server did not stop")???;
        Ok(())
    }

    /// Requests a clean stop and waits for the serve loop to return.
    ///
    /// The stop request goes out first, so the server stops taking work as
    /// soon as the test asks. The client is replaced next: its connection pool
    /// keeps HTTP keep-alive sockets open, and graceful shutdown waits for
    /// them to close.
    pub async fn shutdown(&mut self) -> Result<()> {
        self.shutdown.request();
        self.client = Client::builder().no_proxy().build().context("client")?;
        if let Some(task) = self.task.take() {
            task.await.context("serve task panicked")??;
        }
        Ok(())
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.shutdown.request();
    }
}

/// The timeout the integration tests use for watcher and shutdown waits.
pub const WAIT: Duration = Duration::from_secs(5);

/// The status of one generic action call, used to see a config reload.
pub async fn action_status(server: &TestServer, name: &str) -> Result<StatusCode> {
    Ok(server
        .post_json("/api/x", &serde_json::json!({ "name": name }))
        .await?
        .status())
}
