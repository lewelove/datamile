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
    root: TempDir,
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
            root,
            config_dir,
            lib,
            home,
            port,
        }
    }

    async fn update(&self, args: &[&str]) -> Output {
        tokio::process::Command::new(BIN)
            .arg("--silent")
            .arg("update")
            .arg("--config")
            .arg(&self.config_dir)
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
            .arg("--silent")
            .arg("server")
            .arg("--config")
            .arg(&self.config_dir)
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
        let url = format!("http://127.0.0.1:{}/api/init", self.port);

        while tokio::time::Instant::now() < deadline {
            if let Ok(response) = client.get(&url).send().await
                && response.status().is_success()
            {
                return;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }

        panic!("daemon on port {} never answered /api/init", self.port);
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
    init = d.fs.joinpath(REGISTRY.config_dir, "../library"),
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

enum OutputMode {
    Print,
    Silent,
}

/// Runs `datamile update` with an explicit config directory and output mode,
/// capturing standard output.
async fn run_update(
    fixture: &Fixture,
    config: Option<&Path>,
    mode: OutputMode,
    args: &[&str],
) -> Output {
    let mut command = tokio::process::Command::new(BIN);
    if matches!(mode, OutputMode::Silent) {
        command.arg("--silent");
    }
    command.arg("update");
    if let Some(config) = config {
        command.arg("--config").arg(config);
    }
    command
        .args(args)
        .env("HOME", &fixture.home)
        .env_remove("DATAMILE_CONFIG_PATH")
        .stdin(Stdio::null())
        .output()
        .await
        .expect("run datamile update")
}

/// A live update prints each event line and ends with `finished`.
///
/// This catches an online update that keeps the stream private or drops the
/// final line before exiting.
#[tokio::test]
async fn update_through_daemon_prints_events_ending_with_finished() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let output = run_update(
        &fixture,
        Some(&fixture.config_dir),
        OutputMode::Print,
        &["--force"],
    )
    .await;

    assert!(output.status.success(), "{}", stderr(&output));
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\"event\":\"started\""), "{text}");
    let last = text.lines().last().expect("last event line");
    let event: Value = serde_json::from_str(last).expect("finished json");
    assert_eq!(event["event"], json!("finished"), "{last}");
}

/// An online out-of-range jobs count returns the failure event stream and
/// exits 1.
///
/// This catches a CLI validation that hides the daemon stream or a daemon
/// request that starts a pass anyway.
#[tokio::test]
async fn update_through_daemon_reports_jobs_failure_events() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let output = run_update(
        &fixture,
        Some(&fixture.config_dir),
        OutputMode::Print,
        &["--force", "-j", "0"],
    )
    .await;

    assert!(!output.status.success(), "jobs 0 must fail");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\"event\":\"failed\""), "{text}");
    assert!(text.contains("jobs is 0"), "{text}");
    assert!(text.contains("\"event\":\"finished\""), "{text}");
}

/// A matching explicit config path runs through the daemon; a mismatch names
/// both the daemon path and the requested path.
///
/// This catches an identity check that uses HTTP, names one path only, or
/// starts a pass on a mismatched config.
#[tokio::test]
async fn update_config_path_match_and_mismatch() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let output = run_update(
        &fixture,
        Some(&fixture.config_dir),
        OutputMode::Silent,
        &["--force"],
    )
    .await;
    assert!(output.status.success(), "{}", stderr(&output));

    let other = fixture.root.path().join("other");
    std::fs::create_dir_all(&other).expect("other config");
    write(
        &other.join("init.lua"),
        "d.config({ mpd = { enabled = false } })\n",
    );
    let output =
        run_update(&fixture, Some(&other), OutputMode::Silent, &["--force"]).await;
    assert!(!output.status.success());
    let error = stderr(&output);
    let committed = fixture
        .config_dir
        .canonicalize()
        .expect("canonical config")
        .join("init.lua");
    let requested = other
        .canonicalize()
        .expect("canonical other")
        .join("init.lua");
    assert!(error.contains(&committed.display().to_string()), "{error}");
    assert!(error.contains(&requested.display().to_string()), "{error}");
}

/// A held instance lock and an absent control socket fail naming both the
/// lock and the socket.
///
/// This catches an offline fallback that leaves the user guessing which
/// process or path blocked the update.
#[tokio::test]
async fn update_reports_held_lock_and_missing_socket() {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    let fixture = Fixture::new();
    let lock_dir = fixture.home.join(".local/state/datamile");
    std::fs::create_dir_all(&lock_dir).expect("state dir");
    let lock_path = lock_dir.join("instance.lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .expect("open lock");
    // SAFETY: flock only touches the file descriptor this test owns.
    let locked = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    assert_eq!(locked, 0, "hold the instance lock");

    let output = run_update(
        &fixture,
        Some(&fixture.config_dir),
        OutputMode::Silent,
        &["--force"],
    )
    .await;
    drop(lock);

    assert!(!output.status.success());
    let error = stderr(&output);
    assert!(error.contains(&lock_path.display().to_string()), "{error}");
    let socket = fixture.home.join(".local/state/datamile/control.sock");
    assert!(error.contains(&socket.display().to_string()), "{error}");
    assert!(error.contains("instance lock"), "{error}");
    assert!(error.contains("control socket"), "{error}");
}

/// Closing the stdout pipe ends an online update successfully without waiting
/// for `finished`.
///
/// This catches a broken pipe treated as a failure or a command that waits for
/// the whole stream after losing its reader.
#[tokio::test]
async fn update_broken_stdout_pipe_exits_success() {
    use std::process::Stdio as StdStdio;

    use tokio::io::AsyncBufReadExt;

    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let mut child = tokio::process::Command::new(BIN)
        .arg("update")
        .arg("--config")
        .arg(&fixture.config_dir)
        .arg("--force")
        .env("HOME", &fixture.home)
        .env_remove("DATAMILE_CONFIG_PATH")
        .stdin(StdStdio::null())
        .stdout(StdStdio::piped())
        .stderr(StdStdio::null())
        .spawn()
        .expect("spawn datamile update");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = tokio::io::BufReader::new(stdout);
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line))
        .await
        .expect("first event timeout")
        .expect("first event");
    assert!(!line.is_empty(), "the update must print an event");
    drop(reader);

    let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
        .await
        .expect("update did not stop after the pipe closed")
        .expect("wait for update");
    assert!(status.success(), "a broken pipe must exit successfully");
}

/// A control stream that closes before `finished` fails with the missing
/// finished error.
///
/// This catches a truncated stream treated as a completed pass.
#[tokio::test]
async fn update_unterminated_stream_fails_missing_finished() {
    use std::io::{BufRead, BufReader, Write};

    let fixture = Fixture::new();
    let state_dir = fixture.home.join(".local/state/datamile");
    std::fs::create_dir_all(&state_dir).expect("state dir");
    let listener = std::os::unix::net::UnixListener::bind(state_dir.join("control.sock"))
        .expect("bind fake control socket");
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept update");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read request");
        let mut writer = stream;
        writer
            .write_all(b"{\"event\":\"started\",\"discovered\":1,\"dirty\":0}\n")
            .expect("started line");
        writer.flush().expect("flush");
    });

    let output = run_update(&fixture, None, OutputMode::Silent, &["--force"]).await;
    server.join().expect("fake server");

    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("The update stream ended without a Finished event"),
        "{}",
        stderr(&output)
    );
}

/// A daemon reload error reaches the live CLI as an `Error:` object and exits
/// 1 without starting a pass.
///
/// This catches a CLI that ignores the daemon error object or starts a local
/// pass after the daemon refused the configuration.
#[tokio::test]
async fn update_through_daemon_reports_reload_error() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    write(&fixture.config_dir.join("init.lua"), "d.config({");
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let response = client
        .post(format!("http://127.0.0.1:{}/api/reload", fixture.port))
        .send()
        .await
        .expect("reload");
    assert!(!response.status().is_success());

    let output = run_update(&fixture, None, OutputMode::Silent, &["--force"]).await;
    assert!(!output.status.success());
    let error = stderr(&output);
    assert!(error.starts_with("Error: "), "{error}");
    assert!(error.contains("reload_error"), "{error}");
}

/// Raw control update requests report version and non-integer jobs errors as
/// one object and close, without starting a pass.
///
/// This catches a daemon that maps those checks into the event stream or keeps
/// the connection open.
#[tokio::test]
async fn update_control_reports_version_and_jobs_type_errors() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let socket_path = fixture.home.join(".local/state/datamile/control.sock");

    for (body, expected) in [
        (json!({ "method": "update", "version": "0.0.0" }), "version"),
        (
            json!({ "method": "update", "version": env!("CARGO_PKG_VERSION"), "jobs": "two" }),
            "jobs",
        ),
    ] {
        let stream = tokio::net::UnixStream::connect(&socket_path)
            .await
            .expect("connect control");
        let mut reader = BufReader::new(stream);
        let mut bytes = serde_json::to_vec(&body).expect("json");
        bytes.push(b'\n');
        reader
            .get_mut()
            .write_all(&bytes)
            .await
            .expect("write request");
        let mut line = String::new();
        reader.read_line(&mut line).await.expect("error line");
        let answer: Value = serde_json::from_str(&line).expect("error json");
        assert_eq!(answer["ok"], json!(false), "{answer}");
        assert!(
            answer["error"]
                .as_str()
                .is_some_and(|error| error.contains(expected)),
            "{body}: {answer}"
        );
        let mut byte = [0u8; 1];
        let read = reader.read(&mut byte).await.expect("close read");
        assert_eq!(read, 0, "the connection must close");
    }
}
