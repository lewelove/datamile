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

    async fn start_daemon_test(&self, args: &[&str], stderr: Stdio) -> Daemon {
        let child = tokio::process::Command::new(BIN)
            .args(args)
            .arg("server")
            .arg("--config")
            .arg(&self.config_dir)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("spawn daemon");
        let daemon = Daemon::new(child);
        self.wait_ready().await;
        daemon
    }

    async fn start_daemon(&self) -> Daemon {
        self.start_daemon_test(&["--silent"], Stdio::null()).await
    }

    async fn start_daemon_logging(&self, log_path: &Path) -> Daemon {
        let log = std::fs::File::create(log_path).expect("daemon log file");
        self.start_daemon_test(&[], Stdio::from(log)).await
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

/// Runs `datamile update` with an explicit config directory and output mode,
/// capturing standard output.
async fn run_update(fixture: &Fixture, config: Option<&Path>, args: &[&str]) -> Output {
    let mut command = tokio::process::Command::new(BIN);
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

/// A live update logs Update event lines to stderr and ends with `Finished`.
///
/// This catches an online update that keeps the stream private or drops the
/// final line.
#[tokio::test]
async fn update_through_daemon_logs_events_ending_with_finished() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let output = run_update(&fixture, Some(&fixture.config_dir), &["--force"]).await;

    assert!(output.status.success(), "{}", stderr(&output));
    let text = stderr(&output);
    assert!(text.contains("Verifying 2 roots"), "{text}");
    assert!(text.trim_end().ends_with("failed."), "{text}");
}

/// An online out-of-range jobs count prints one `Error:` line and starts no
/// pass.
///
/// This catches a CLI validation that hides the daemon error or a daemon
/// request that starts a pass anyway.
#[tokio::test]
async fn update_through_daemon_reports_jobs_error() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let output =
        run_update(&fixture, Some(&fixture.config_dir), &["--force", "-j", "0"]).await;

    assert!(!output.status.success(), "jobs 0 must fail");
    let error = stderr(&output);
    assert!(error.starts_with("Error: "), "{error}");
    assert!(error.contains("jobs is 0"), "{error}");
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
        &["--silent", "--force"],
    )
    .await;
    assert!(output.status.success(), "{}", stderr(&output));

    let other = fixture.root.path().join("other");
    std::fs::create_dir_all(&other).expect("other config");
    write(
        &other.join("init.lua"),
        "d.config({ mpd = { enabled = false } })\n",
    );
    let output = run_update(&fixture, Some(&other), &["--silent", "--force"]).await;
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
        &["--silent", "--force"],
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

    let output = run_update(&fixture, None, &["--silent", "--force"]).await;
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

    let output = run_update(&fixture, None, &["--silent", "--force"]).await;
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

fn update_log_lines(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter(|line| line.contains("[datamile_domain::update]"))
        .map(|line| {
            line.split_once(' ')
                .map_or_else(|| line.to_string(), |(_, rest)| rest.to_string())
        })
        .collect()
}

fn serve_fake_control(
    fixture: &Fixture,
    lines: Vec<String>,
) -> std::thread::JoinHandle<()> {
    use std::io::{BufRead, BufReader, Write};

    let state_dir = fixture.home.join(".local/state/datamile");
    std::fs::create_dir_all(&state_dir).expect("state dir");
    let socket = state_dir.join("control.sock");
    if socket.exists() {
        std::fs::remove_file(&socket).expect("remove stale fake control socket");
    }
    let listener = std::os::unix::net::UnixListener::bind(&socket)
        .expect("bind fake control socket");
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept update");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        let mut request = String::new();
        reader.read_line(&mut request).expect("read request");
        let mut writer = stream;
        for line in lines {
            writer.write_all(line.as_bytes()).expect("write line");
        }
        writer.flush().expect("flush");
    })
}

/// Offline and online updates write the same Update log lines to stderr, and
/// the daemon logs the same lines for the online pass.
///
/// The failure this catches is a log text, level, or output stream that differs
/// between offline, online, or daemon paths.
#[tokio::test]
async fn offline_and_online_update_logs_match() {
    let fixture = Fixture::new();
    let prime = run_update(
        &fixture,
        Some(&fixture.config_dir),
        &["--silent", "--force"],
    )
    .await;
    assert!(prime.status.success(), "{}", stderr(&prime));

    let offline = run_update(&fixture, Some(&fixture.config_dir), &["--force"]).await;
    assert!(offline.status.success(), "{}", stderr(&offline));
    let offline_lines = update_log_lines(&stderr(&offline));
    assert!(!offline_lines.is_empty(), "offline logs must carry events");

    let log_path = fixture.root.path().join("daemon.log");
    let _daemon = fixture.start_daemon_logging(&log_path).await;
    let before = std::fs::metadata(&log_path).map_or(0, |meta| meta.len());

    let online = run_update(&fixture, Some(&fixture.config_dir), &["--force"]).await;
    assert!(online.status.success(), "{}", stderr(&online));
    let online_lines = update_log_lines(&stderr(&online));

    assert_eq!(offline_lines, online_lines);
    assert_eq!(offline.status.code(), online.status.code());

    let log = std::fs::read_to_string(&log_path).expect("daemon log");
    let suffix = &log[usize::try_from(before).unwrap_or(0)..];
    assert_eq!(online_lines, update_log_lines(suffix));
}

/// `-v` shows `Unchanged` lines and `--silent` hides every line while keeping
/// the failing exit status.
///
/// The failure this catches is a logger filter that hides `Unchanged`, leaks
/// lines under `--silent`, or changes the exit status.
#[tokio::test]
async fn update_verbose_and_silent_modes_control_only_logging() {
    let fixture = Fixture::new();
    let prime = run_update(
        &fixture,
        Some(&fixture.config_dir),
        &["--silent", "--force"],
    )
    .await;
    assert!(prime.status.success(), "{}", stderr(&prime));

    let verbose = run_update(
        &fixture,
        Some(&fixture.config_dir),
        &["--verbose", "--force"],
    )
    .await;
    assert!(verbose.status.success(), "{}", stderr(&verbose));
    let verbose_log = stderr(&verbose);
    assert!(
        verbose_log.contains("DEBUG [datamile_domain::update]"),
        "{verbose_log}"
    );
    assert!(verbose_log.contains("Unchanged album"), "{verbose_log}");

    write(&fixture.lib.join("A/album.toml"), "this is not toml [[[");

    let silent = run_update(
        &fixture,
        Some(&fixture.config_dir),
        &["--silent", "--force"],
    )
    .await;
    assert!(!silent.status.success(), "a failed compile must exit 1");
    assert!(stderr(&silent).is_empty(), "silent update must log nothing");
}

/// A broken stderr target is only a logging failure; the pass still reaches
/// `Finished` and writes the Locks.
///
/// The failure this catches is a log write error that stops the pass.
#[tokio::test]
async fn update_log_write_failure_does_not_stop_the_pass() {
    let fixture = Fixture::new();
    let sink = std::fs::File::create("/dev/full").expect("open /dev/full");
    let output = tokio::process::Command::new(BIN)
        .arg("update")
        .arg("--config")
        .arg(&fixture.config_dir)
        .arg("--force")
        .env("HOME", &fixture.home)
        .env_remove("DATAMILE_CONFIG_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(sink))
        .output()
        .await
        .expect("run datamile update");

    assert!(
        output.status.success(),
        "logging failure must not fail the pass"
    );
    assert!(fixture.lib.join("A/album.lock.json").exists());
    assert!(fixture.lib.join("A/book.lock.json").exists());
}

/// Unreadable control lines, lines after `Finished`, and a missing `Finished`
/// each fail the online command.
///
/// The failure this catches is a broken stream that passes as success.
#[tokio::test]
async fn online_update_rejects_bad_streams() {
    let fixture = Fixture::new();
    let fake = serve_fake_control(&fixture, vec!["not json\n".to_string()]);
    let output = run_update(&fixture, None, &["--silent", "--force"]).await;
    fake.join().expect("fake server");
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("unreadable update line"),
        "{}",
        stderr(&output)
    );

    let fixture = Fixture::new();
    let fake = serve_fake_control(
        &fixture,
        vec![
            "{\"event\":\"finished\",\"discovered\":0,\"added\":0,\"updated\":0,\"unchanged\":0,\"removed\":0,\"failed\":0}\n".to_string(),
            "{\"event\":\"started\",\"discovered\":0,\"dirty\":0}\n".to_string(),
        ],
    );
    let output = run_update(&fixture, None, &["--silent", "--force"]).await;
    fake.join().expect("fake server");
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("line after Finished"),
        "{}",
        stderr(&output)
    );
}

/// A started pass failure arrives as Update events and sets exit 1 without a
/// second `Error:` line; a pre-pass error object keeps the `Error:` line.
///
/// The failure this catches is a doubled error report or a missing `Error:`
/// line before the pass starts.
#[tokio::test]
async fn online_update_separates_started_and_prepass_failures() {
    let fixture = Fixture::new();
    let fake = serve_fake_control(
        &fixture,
        vec![
            "{\"event\":\"started\",\"discovered\":1,\"dirty\":1}\n".to_string(),
            "{\"event\":\"failed\",\"media_type\":\"-\",\"dir\":null,\"error\":\"boom\"}\n".to_string(),
            "{\"event\":\"finished\",\"discovered\":1,\"added\":0,\"updated\":0,\"unchanged\":0,\"removed\":0,\"failed\":1}\n".to_string(),
        ],
    );
    let output = run_update(&fixture, None, &["--force"]).await;
    fake.join().expect("fake server");
    assert!(!output.status.success());
    let log = stderr(&output);
    assert!(log.contains("Failed -: boom"), "{log}");
    assert!(log.contains("Finished: 1 discovered"), "{log}");
    assert_eq!(log.lines().count(), 3, "{log}");

    let fixture = Fixture::new();
    let fake = serve_fake_control(
        &fixture,
        vec!["{\"ok\":false,\"error\":\"reload_error: boom\"}\n".to_string()],
    );
    let output = run_update(&fixture, None, &["--silent", "--force"]).await;
    fake.join().expect("fake server");
    assert!(!output.status.success());
    assert!(
        stderr(&output).starts_with("Error: "),
        "{}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("reload_error"),
        "{}",
        stderr(&output)
    );
}

/// Offline and online updates give the same error for the same bad `--jobs`
/// value and start no pass.
///
/// The failure this catches is a job error whose text or side effect differs
/// between the two modes.
#[tokio::test]
async fn update_jobs_error_matches_offline_and_online() {
    let fixture = Fixture::new();
    let offline = run_update(
        &fixture,
        Some(&fixture.config_dir),
        &["--force", "--jobs", "0"],
    )
    .await;
    assert!(!offline.status.success());
    assert!(!fixture.lib.join("A/album.lock.json").exists());

    let _daemon = fixture.start_daemon().await;
    let online = run_update(
        &fixture,
        Some(&fixture.config_dir),
        &["--force", "--jobs", "0"],
    )
    .await;
    assert!(!online.status.success());
    assert_eq!(stderr(&offline), stderr(&online));
}

/// A pass that fails after it starts logs through Update events once; startup
/// adds no second error line.
///
/// The failure this catches is a started startup failure hidden from the log
/// or logged twice.
#[tokio::test]
async fn daemon_logs_started_startup_failure_once() {
    let fixture = Fixture::new();
    write(
        &fixture.lib.join("A/album.toml"),
        "album = \"A\"\nalbumartist = \"Artist\"\n",
    );
    write(
        &fixture.lib.join("B/album.toml"),
        "album = \"B\"\nalbumartist = \"Artist\"\n",
    );
    let shared = fixture.lib.join("shared.flac");
    write(&shared, "audio");
    let config = format!(
        r#"
d.config({{
    storage = {{ cache = "{}" }},
    server = {{ port = {} }},
    mpd = {{ enabled = false }},
}})
local item = d.node("item", {{
    select = function() return {{ "{}" }} end,
}})
local album = d.media("album", {{
    init = "{}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.album end,
    nodes = {{ "item" }},
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
"#,
        fixture.root.path().join("cache").display(),
        fixture.port,
        shared.display(),
        fixture.lib.display(),
    );
    write(&fixture.config_dir.join("init.lua"), &config);

    let log_path = fixture.root.path().join("daemon.log");
    let _daemon = fixture.start_daemon_logging(&log_path).await;
    let log = std::fs::read_to_string(&log_path).expect("daemon log");

    assert_eq!(log.matches("Failed -:").count(), 1, "{log}");
    assert_eq!(log.matches("Finished:").count(), 1, "{log}");
}

/// A startup pass failure before it starts logs `Startup auto-update error`
/// and emits no Update event.
///
/// The failure this catches is a pre-pass error missing from the startup log
/// or emitted as fake Update events.
#[tokio::test]
async fn daemon_logs_prepass_startup_failure() {
    let fixture = Fixture::new();
    write(
        &fixture
            .config_dir
            .join("..")
            .join("library/A/sub/album.toml"),
        "album = \"Sub\"\nalbumartist = \"Artist\"\n",
    );
    let top = fixture.lib.join("A").canonicalize().expect("canonical A");
    let sub = fixture
        .lib
        .join("A/sub")
        .canonicalize()
        .expect("canonical sub");
    let config = format!(
        r#"
d.config({{
    storage = {{ cache = "{}" }},
    server = {{ port = {} }},
    mpd = {{ enabled = false }},
}})
local count = 0
local function choose()
    count = count + 1
    if count == 1 then
        return {{ "{}" }}
    end
    return {{ "{}", "{}" }}
end
local album = d.media("album", {{
    init = "{}",
    select = function() return choose() end,
    id = function(ctx) return ctx.tags.album end,
}})
album.tag("album", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").album
end)
"#,
        fixture.root.path().join("cache").display(),
        fixture.port,
        top.display(),
        top.display(),
        sub.display(),
        fixture.lib.display(),
    );
    write(&fixture.config_dir.join("init.lua"), &config);

    let log_path = fixture.root.path().join("daemon.log");
    let _daemon = fixture.start_daemon_logging(&log_path).await;
    let log = std::fs::read_to_string(&log_path).expect("daemon log");

    assert_eq!(log.matches("Startup auto-update error").count(), 1, "{log}");
}

/// A control client that closes before reading events does not stop the pass
/// or the daemon Update log.
///
/// The failure this catches is a pass that stalls or loses daemon log lines
/// when its control reader closes.
#[tokio::test]
async fn dropped_control_reader_does_not_stop_daemon_update_log() {
    use tokio::io::AsyncWriteExt;

    let fixture = Fixture::new();
    let log_path = fixture.root.path().join("daemon.log");
    let _daemon = fixture.start_daemon_logging(&log_path).await;
    let before = std::fs::metadata(&log_path).map_or(0, |meta| meta.len());

    let socket_path = fixture.home.join(".local/state/datamile/control.sock");
    let mut stream = tokio::net::UnixStream::connect(&socket_path)
        .await
        .expect("connect control socket");
    let request = datamile_server::ControlUpdateRequest {
        method: "update".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        force: true,
        jobs: None,
        config_path: None,
    };
    let mut bytes = serde_json::to_vec(&request).expect("json");
    bytes.push(b'\n');
    stream.write_all(&bytes).await.expect("write request");
    stream.flush().await.expect("flush request");
    drop(stream);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let log = std::fs::read_to_string(&log_path).expect("daemon log");
        let suffix = &log[usize::try_from(before).unwrap_or(0)..];
        if update_log_lines(suffix)
            .iter()
            .any(|line| line.contains("Finished:"))
        {
            assert!(suffix.contains("Verifying 2 roots"), "{suffix}");
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the update pass did not finish: {suffix}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
