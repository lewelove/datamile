//! Fixture and live-server harness for the multi-crate tests.
//!
//! [`TestEnv`] copies one checked-in config into a fresh `TempDir` laid out as
//! sibling directories (`config/`, `library/`, `external/`, `cache/`,
//! `state/`). Because `config/` is its own directory, a watcher edit under
//! `library/` or `external/` can never look like a config edit.
//!
//! [`TestServer`] loads the real `datamile-server` on a `127.0.0.1:0` listener
//! and talks to it over TCP with `reqwest`. It never touches port 8000, so
//! tests can run in parallel without a free-port race.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use datamile_server::{Server, ShutdownSignal};
use reqwest::Client;
use serde_json::Value;
use tempfile::TempDir;

/// One isolated config tree copied from `fixtures/configs/<name>/`.
pub struct TestEnv {
    root: TempDir,
    config: PathBuf,
    library: PathBuf,
    external: PathBuf,
    cache: PathBuf,
    state: PathBuf,
}

impl TestEnv {
    /// Copies `fixtures/configs/<name>/init.lua` and the shared external file
    /// into a fresh tree.
    pub fn new(name: &str) -> Result<Self> {
        let root = TempDir::new().context("temp dir")?;
        let config = root.path().join("config");
        let library = root.path().join("library");
        let external = root.path().join("external");
        let cache = root.path().join("cache");
        let state = root.path().join("state");

        for dir in [&config, &library, &external, &cache, &state] {
            fs::create_dir_all(dir)
                .with_context(|| format!("create {}", dir.display()))?;
        }

        let fixtures = fixtures_dir();
        fs::copy(
            fixtures.join("configs").join(name).join("init.lua"),
            config.join("init.lua"),
        )
        .with_context(|| format!("copy fixture config '{name}'"))?;
        fs::copy(
            fixtures.join("external").join("genre.toml"),
            external.join("genre.toml"),
        )
        .context("copy external genre")?;

        Ok(Self {
            root,
            config,
            library,
            external,
            cache,
            state,
        })
    }

    #[must_use]
    pub fn root(&self) -> &Path {
        self.root.path()
    }

    #[must_use]
    pub fn config_path(&self) -> PathBuf {
        self.config.join("init.lua")
    }

    #[must_use]
    pub fn config_dir(&self) -> &Path {
        &self.config
    }

    #[must_use]
    pub fn library(&self) -> &Path {
        &self.library
    }

    #[must_use]
    pub fn external(&self) -> &Path {
        &self.external
    }

    #[must_use]
    pub fn cache(&self) -> &Path {
        &self.cache
    }

    #[must_use]
    pub fn state(&self) -> &Path {
        &self.state
    }

    /// An absolute path below the temp root.
    #[must_use]
    pub fn path(&self, relative: &str) -> PathBuf {
        self.root.path().join(relative)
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

    /// Reads one action marker the fixture wrote under `state/`.
    pub fn marker(&self, name: &str) -> Result<String> {
        let path = self.state.join(format!("{name}.txt"));
        fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
    }
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

/// A live daemon on a private loopback port.
pub struct TestServer {
    base_url: String,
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
        let server = Server::load(env.config_path()).await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .context("bind loopback")?;
        let addr = listener.local_addr().context("local addr")?;
        let shutdown = server.shutdown();
        let task = tokio::spawn(server.run_on(listener));

        Ok(Self {
            base_url: format!("http://{addr}"),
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

    pub async fn post_json(&self, path: &str, body: &Value) -> Result<reqwest::Response> {
        self.client
            .post(self.url(path))
            .json(body)
            .send()
            .await
            .with_context(|| format!("POST {path}"))
    }

    /// Posts an update request and collects its NDJSON events.
    pub async fn post_ndjson(&self, path: &str, body: &Value) -> Result<Vec<Value>> {
        let response = self.post_json(path, body).await?;
        let status = response.status();
        let text = response.text().await.context("NDJSON body")?;
        anyhow::ensure!(!text.trim().is_empty(), "empty NDJSON body ({status})");

        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line).with_context(|| {
                    format!("one JSON event per line ({status}): {line}")
                })
            })
            .collect()
    }

    /// Polls `check` until it returns `true` or `timeout` runs out. This bounds
    /// the inotify debounce instead of sleeping for a fixed time.
    pub async fn wait_until<F>(&self, timeout: Duration, mut check: F) -> Result<()>
    where
        F: FnMut() -> bool,
    {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if check() {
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

    /// Polls an async `check` until it returns `true` or `timeout` runs out.
    pub async fn wait_for<F, Fut>(&self, timeout: Duration, mut check: F) -> Result<()>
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
    /// The client is replaced first. Its connection pool keeps HTTP keep-alive
    /// sockets open, and graceful shutdown waits for them to close.
    pub async fn shutdown(&mut self) -> Result<()> {
        self.client = Client::builder().no_proxy().build().context("client")?;
        self.shutdown.request();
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
