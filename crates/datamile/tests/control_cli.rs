//! Live control socket protocol and `datamile eval` tests.
//!
//! Each test starts the real daemon and built CLI under one temporary `$HOME`,
//! then drives the socket with raw lines or runs `eval` as a child process.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

mod common;

use common::{Daemon, free_port, stderr, wait_for_reload_error, write};

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");
const READY_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

struct Fixture {
    root: TempDir,
    config_dir: PathBuf,
    home: PathBuf,
    port: u16,
}

impl Fixture {
    fn new() -> Self {
        let root = TempDir::new().expect("temp");
        let config_dir = root.path().join("config");
        let home = root.path().join("home");
        let port = free_port();

        for dir in [&config_dir, &config_dir.join("cache"), &home] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        write(
            &config_dir.join("init.lua"),
            &format!(
                r#"
d.config({{
    storage = {{ cache = "cache" }},
    server = {{ host = "127.0.0.1", port = {port} }},
    mpd = {{ enabled = false }},
}})
CONFIG_GLOBAL = "from-init"
d.action("probe", {{ run = function(_ctx) end }})
"#
            ),
        );
        write(&config_dir.join("helper.lua"), "return \"module-value\"\n");

        Self {
            root,
            config_dir,
            home,
            port,
        }
    }

    fn socket_path(&self) -> PathBuf {
        self.home.join(".local/state/datamile/control.sock")
    }

    fn config_path(&self) -> PathBuf {
        self.config_dir
            .canonicalize()
            .expect("canonical config dir")
            .join("init.lua")
    }

    fn use_mpd(&self, port: u16) -> PathBuf {
        let music = self.root.path().join("music");
        std::fs::create_dir_all(&music).expect("music dir");
        write(
            &self.config_dir.join("init.lua"),
            &format!(
                r#"
                d.config({{
                    storage = {{ cache = "cache" }},
                    server = {{ host = "127.0.0.1", port = {} }},
                    mpd = {{ enabled = true, host = "127.0.0.1", port = {port}, music_directory = "{}" }},
                }})
                CONFIG_GLOBAL = "from-init"
                d.action("probe", {{ run = function(_ctx) end }})
                d.action("cue", {{ run = function(_ctx) d.mpd.set_volume(33) end }})
                "#,
                self.port,
                music.display()
            ),
        );
        music
    }

    async fn start_daemon(&self) -> Daemon {
        let child = tokio::process::Command::new(BIN)
            .arg("--silent")
            .arg("server")
            .arg("--config")
            .arg(&self.config_dir)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn daemon");
        let daemon = Daemon::new(child);
        self.wait_http_ready().await;
        daemon
    }

    async fn wait_http_ready(&self) {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        let url = format!("http://127.0.0.1:{}/api/init", self.port);
        let deadline = tokio::time::Instant::now() + READY_TIMEOUT;

        while tokio::time::Instant::now() < deadline {
            if let Ok(response) = client.get(&url).send().await
                && response.status().is_success()
            {
                return;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        panic!("daemon on port {} never became ready", self.port);
    }

    async fn connect(&self) -> RawClient {
        RawClient::connect(&self.socket_path()).await
    }

    async fn eval(&self, code: &str) -> Output {
        self.eval_in(self.root.path(), code, &[]).await
    }

    async fn eval_in(&self, cwd: &Path, code: &str, env: &[(&str, &str)]) -> Output {
        let mut command = tokio::process::Command::new(BIN);
        command
            .arg("eval")
            .arg(code)
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(std::process::Stdio::null());
        for (name, value) in env {
            command.env(name, value);
        }
        command.output().await.expect("run datamile eval")
    }
}

struct RawClient {
    reader: BufReader<UnixStream>,
}

impl RawClient {
    async fn connect(path: &Path) -> Self {
        let stream = UnixStream::connect(path).await.expect("connect socket");
        Self {
            reader: BufReader::new(stream),
        }
    }

    async fn send_bytes(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let stream = self.reader.get_mut();
        stream.write_all(bytes).await?;
        stream.flush().await
    }

    async fn send_line(&mut self, line: &str) -> std::io::Result<()> {
        let mut bytes = line.as_bytes().to_vec();
        bytes.push(b'\n');
        self.send_bytes(&bytes).await
    }

    async fn read_line(&mut self) -> Option<String> {
        let mut line = Vec::new();
        let read = tokio::time::timeout(
            Duration::from_secs(5),
            self.reader.read_until(b'\n', &mut line),
        )
        .await
        .expect("control response timeout")
        .expect("read control line");
        if read == 0 {
            return None;
        }
        Some(String::from_utf8(line).expect("UTF-8 control line"))
    }

    async fn expect_closed(&mut self) {
        let mut byte = [0u8; 1];
        let read =
            tokio::time::timeout(Duration::from_secs(5), self.reader.read(&mut byte))
                .await
                .expect("close timeout")
                .expect("read close");
        assert_eq!(read, 0, "the server must close the connection");
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn error_keys(value: &Value) -> Vec<String> {
    value
        .as_object()
        .expect("JSON object")
        .keys()
        .cloned()
        .collect()
}

async fn expect_error(client: &mut RawClient) -> String {
    let line = client.read_line().await.expect("one error response line");
    let value: Value = serde_json::from_str(&line).expect("JSON error object");
    assert_eq!(value["ok"], false, "{value}");
    assert_eq!(error_keys(&value).len(), 2, "{value}");
    value["error"].as_str().expect("error text").to_string()
}

/// A fresh connection refuses an unknown first method with one error object
/// and then closes.
///
/// This catches a framing path that keeps a bad connection alive or writes
/// extra fields.
#[tokio::test]
async fn unknown_first_method_answers_one_error_and_closes() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let mut client = fixture.connect().await;

    client
        .send_line(r#"{"method":"other"}"#)
        .await
        .expect("send");
    let error = expect_error(&mut client).await;

    assert!(error.contains("method"), "{error}");
    client.expect_closed().await;
}

/// Open session rejects an unknown field, names it, and closes.
///
/// This catches a request shape that ignores extra keys.
#[tokio::test]
async fn open_session_unknown_field_names_the_field_and_closes() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let mut client = fixture.connect().await;

    client
        .send_line(&format!(
            r#"{{"method":"open_session","version":"{CLI_VERSION}","extra":true}}"#
        ))
        .await
        .expect("send");
    let error = expect_error(&mut client).await;

    assert!(error.contains("extra"), "{error}");
    client.expect_closed().await;
}

/// A missing required field names that field rather than the JSON root.
///
/// This catches a missing `version` answered as `.` or `method`.
#[tokio::test]
async fn open_session_missing_field_names_the_field() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let mut client = fixture.connect().await;

    client
        .send_line("{\"method\":\"open_session\"}")
        .await
        .expect("send");
    let error = expect_error(&mut client).await;

    assert!(error.contains("version"), "{error}");
    client.expect_closed().await;
}

/// A version mismatch names `version` and closes without a session.
///
/// This catches a version check that lets a mismatched CLI hold the commit
/// gate.
#[tokio::test]
async fn open_session_version_mismatch_names_version_and_closes() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let mut client = fixture.connect().await;

    client
        .send_line(r#"{"method":"open_session","version":"0.0.0"}"#)
        .await
        .expect("send");
    let error = expect_error(&mut client).await;

    assert!(error.contains("version"), "{error}");
    client.expect_closed().await;
}

/// A failed reload makes the next open session fail with `reload_error`
/// before it can hold the commit gate.
///
/// This catches a session that opens against a broken reload state.
#[tokio::test]
async fn open_session_reports_the_last_reload_error() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    write(&fixture.config_dir.join("init.lua"), "d.config({");
    wait_for_reload_error(&fixture.socket_path()).await;

    let mut client = fixture.connect().await;
    client
        .send_line(&format!(
            r#"{{"method":"open_session","version":"{CLI_VERSION}"}}"#
        ))
        .await
        .expect("send");
    let error = expect_error(&mut client).await;

    assert!(error.contains("reload_error"), "{error}");
    client.expect_closed().await;
}

/// A valid session returns the committed configuration, keeps the connection
/// open after an unknown method error, and closes on a second open session.
///
/// This catches a session loop that exits on one bad method or accepts a
/// second session on the same connection.
#[tokio::test]
async fn session_answers_unknown_methods_and_refuses_a_second_open() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let mut client = fixture.connect().await;

    client
        .send_line(&format!(
            r#"{{"method":"open_session","version":"{CLI_VERSION}"}}"#
        ))
        .await
        .expect("send open_session");
    let line = client.read_line().await.expect("open_session answer");
    let answer: Value = serde_json::from_str(&line).expect("JSON answer");
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(
        answer["config_path"],
        fixture.config_path().display().to_string()
    );
    assert!(
        answer["config_digest"]
            .as_str()
            .is_some_and(|d| !d.is_empty())
    );

    client
        .send_line(r#"{"method":"unknown"}"#)
        .await
        .expect("send");
    let error = expect_error(&mut client).await;
    assert!(error.contains("method"), "{error}");

    client
        .send_line(r#"{"method":"other"}"#)
        .await
        .expect("send");
    let error = expect_error(&mut client).await;
    assert!(error.contains("method"), "{error}");

    client
        .send_line(&format!(
            r#"{{"method":"open_session","version":"{CLI_VERSION}"}}"#
        ))
        .await
        .expect("send second open_session");
    let error = expect_error(&mut client).await;
    assert!(error.contains("method"), "{error}");
    client.expect_closed().await;
}

/// Oversized, non-UTF-8, malformed, and non-object lines close the connection
/// without a reply.
///
/// This catches a protocol parser that answers malformed framing or keeps the
/// stream out of sync.
#[tokio::test]
async fn framing_errors_close_without_a_reply() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let oversized = vec![b'a'; datamile_server::MAX_CONTROL_LINE + 1];
    let cases: Vec<Vec<u8>> = vec![
        oversized,
        b"\xff\n".to_vec(),
        b"{\n".to_vec(),
        b"[]\n".to_vec(),
    ];

    for mut bytes in cases {
        if bytes.last() != Some(&b'\n') {
            bytes.push(b'\n');
        }
        let mut client = fixture.connect().await;
        let _ = client.send_bytes(&bytes).await;
        client.expect_closed().await;
    }
}

/// A stale Unix socket at the control path is removed, and the new path and
/// state directory have private modes.
///
/// This catches a start that refuses its own stale socket or leaves the socket
/// open to other users.
#[tokio::test]
async fn daemon_replaces_a_stale_socket_with_private_modes() {
    let fixture = Fixture::new();
    let state_dir = fixture.home.join(".local/state/datamile");
    std::fs::create_dir_all(&state_dir).expect("state dir");
    let _stale = std::os::unix::net::UnixListener::bind(fixture.socket_path())
        .expect("bind stale socket");

    let _daemon = fixture.start_daemon().await;

    let mode = |path: &Path| {
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(&state_dir), 0o700);
    assert_eq!(mode(&fixture.socket_path()), 0o600);
}

/// Another file type at the control path fails startup naming the path.
///
/// This catches a start that deletes a non-socket file to make room.
#[tokio::test]
async fn startup_refuses_a_non_socket_control_path() {
    let fixture = Fixture::new();
    let socket = fixture.socket_path();
    std::fs::create_dir_all(socket.parent().expect("parent")).expect("state dir");
    write(&socket, "not a socket");

    let output = tokio::process::Command::new(BIN)
        .arg("server")
        .arg("--config")
        .arg(&fixture.config_dir)
        .env("HOME", &fixture.home)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .expect("run server");

    assert!(!output.status.success(), "server must fail to start");
    let error = stderr(&output);
    assert!(error.contains(&socket.display().to_string()), "{error}");
    assert!(error.contains("not a Unix socket"), "{error}");
}

/// A changed configuration digest fails before `eval` runs Lua or prints.
///
/// This catches a CLI that loads configuration before comparing the committed
/// digest.
#[tokio::test]
async fn eval_digest_mismatch_fails_before_lua_runs() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    // The daemon ignores watcher events under its cache root. The digest still
    // covers every regular file in the configuration directory.
    write(&fixture.config_dir.join("cache/extra.txt"), "changed");
    let marker = fixture.root.path().join("ran.txt");

    let output = fixture
        .eval(&format!(
            "d.system({{ \"touch\", \"{}\" }}); print(\"ran\")",
            marker.display()
        ))
        .await;

    assert!(!output.status.success(), "digest mismatch must fail");
    let error = stderr(&output);
    assert!(error.contains("digest"), "{error}");
    assert!(
        error.contains(&fixture.config_path().display().to_string()),
        "{error}"
    );
    assert!(
        stdout(&output).is_empty(),
        "Lua must not run: {}",
        stdout(&output)
    );
    assert!(!marker.exists(), "Lua must not run");
}

/// `eval` runs one statement chunk with config globals, declarations, and the
/// configuration module path, and discards return values.
///
/// This catches a VM that reloads configuration outside the isolated
/// environment or prepends `return` to the chunk.
#[tokio::test]
async fn eval_sees_config_state_and_discards_return_values() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let output = fixture
        .eval(
            r#"print(CONFIG_GLOBAL .. "|" .. require("helper") .. "|" .. tostring(REGISTRY.actions.probe ~= nil))"#,
        )
        .await;
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "from-init|module-value|true\n");

    let output = fixture.eval("return 1").await;
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert_eq!(stderr(&output), "");
}

/// `eval` keeps file and environment access in the CLI process, prints to
/// stdout, and reports syntax and runtime errors with the `error:` prefix.
///
/// This catches an eval command that runs Lua in daemon context or maps Lua
/// errors to the generic command error path.
#[tokio::test]
async fn eval_uses_local_context_and_reports_errors() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let cwd = fixture.root.path().join("work");
    std::fs::create_dir_all(&cwd).expect("work dir");
    write(&cwd.join("local.txt"), "local-file");

    let output = fixture
        .eval_in(
            &cwd,
            r#"local env = d.system({"sh", "-c", "printf %s \"$EVAL_ENV_TEST\""}).stdout; local pwd = d.str.trim(d.system({"pwd"}).stdout); print(d.fs.read("local.txt") .. "|" .. env .. "|" .. pwd)"#,
            &[("EVAL_ENV_TEST", "local-env")],
        )
        .await;
    assert!(output.status.success(), "{}", stderr(&output));
    let expected = cwd.canonicalize().expect("canonical work dir");
    assert_eq!(
        stdout(&output),
        format!("local-file|local-env|{}\n", expected.display())
    );

    let syntax = fixture.eval("1 + 2").await;
    assert!(!syntax.status.success());
    assert!(
        stderr(&syntax).starts_with("error: "),
        "{}",
        stderr(&syntax)
    );

    let runtime = fixture.eval(r#"error("boom")"#).await;
    assert!(!runtime.status.success());
    let error = stderr(&runtime);
    assert!(error.starts_with("error: "), "{error}");
    assert!(error.contains("boom"), "{error}");
}

/// Without a daemon, `eval` reports the start hint and exits 1.
///
/// This catches a command that tries to load configuration locally when the
/// control socket is missing.
#[tokio::test]
async fn eval_without_a_daemon_names_the_start_command() {
    let fixture = Fixture::new();

    let output = fixture.eval("print(1)").await;

    assert!(!output.status.success());
    assert!(
        stderr(&output)
            .contains("datamile daemon is not running; start it with 'datamile server'"),
        "{}",
        stderr(&output)
    );
}

/// Killing a CLI process releases its control session and the commit gate, so
/// a configuration reload can publish the new action.
///
/// This catches a session lease tied only to an explicit close message or to
/// a task that never notices process death.
#[tokio::test]
async fn killing_a_cli_session_releases_the_reload_gate() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let marker = fixture.root.path().join("session-open.txt");
    let code = format!(
        "d.system({{ \"touch\", \"{}\" }}); while true do end",
        marker.display()
    );

    let mut child = tokio::process::Command::new(BIN)
        .arg("eval")
        .arg(&code)
        .env("HOME", &fixture.home)
        .env_remove("DATAMILE_CONFIG_PATH")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn datamile eval");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !marker.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the eval session never opened"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    let config = std::fs::read_to_string(fixture.config_dir.join("init.lua"))
        .expect("read config");
    write(
        &fixture.config_dir.join("init.lua"),
        &format!(
            "{config}\nd.action(\"reload_probe\", {{ run = function(_ctx) end }})\n"
        ),
    );
    let _ = child.kill().await;
    let _ = child.wait().await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !snapshot_actions(&fixture, "reload_probe").await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reload never published the new action"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn snapshot_actions(fixture: &Fixture, action: &str) -> bool {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let Ok(response) = client
        .get(format!("http://127.0.0.1:{}/api/init", fixture.port))
        .send()
        .await
    else {
        return false;
    };
    let Ok(body) = response.json::<Value>().await else {
        return false;
    };
    body["actions"]
        .as_array()
        .is_some_and(|actions| actions.contains(&serde_json::json!(action)))
}

struct FakeMpd {
    port: u16,
    commands: Arc<Mutex<Vec<String>>>,
    sampled: tokio::sync::oneshot::Receiver<()>,
    _task: tokio::task::JoinHandle<()>,
}

struct FakeMpdGate {
    reached: tokio::sync::oneshot::Receiver<()>,
    release: tokio::sync::oneshot::Sender<()>,
}

struct GateSetup {
    command: String,
    reached: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

async fn start_fake_mpd() -> FakeMpd {
    start_fake_mpd_inner(None).await
}

async fn start_gated_fake_mpd(command: &str) -> (FakeMpd, FakeMpdGate) {
    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let setup = GateSetup {
        command: command.to_string(),
        reached: reached_tx,
        release: release_rx,
    };
    let mpd = start_fake_mpd_inner(Some(setup)).await;
    let gate = FakeMpdGate {
        reached: reached_rx,
        release: release_tx,
    };

    (mpd, gate)
}

async fn start_fake_mpd_inner(gate: Option<GateSetup>) -> FakeMpd {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake MPD");
    let port = listener.local_addr().expect("fake MPD addr").port();
    let commands = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&commands);
    let (sampled_tx, sampled) = tokio::sync::oneshot::channel();

    let task = tokio::spawn(serve_fake_mpd(listener, recorded, sampled_tx, gate));

    FakeMpd {
        port,
        commands,
        sampled,
        _task: task,
    }
}

struct FakeMpdState {
    volume: u8,
    sampled: Option<tokio::sync::oneshot::Sender<()>>,
    gate: Option<GateSetup>,
}

async fn serve_fake_mpd(
    listener: tokio::net::TcpListener,
    recorded: Arc<Mutex<Vec<String>>>,
    sampled_tx: tokio::sync::oneshot::Sender<()>,
    gate: Option<GateSetup>,
) {
    let Ok((stream, _)) = listener.accept().await else {
        return;
    };
    let (read_half, write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let write_half = Arc::new(tokio::sync::Mutex::new(write_half));
    write_half
        .lock()
        .await
        .write_all(b"OK MPD 0.23.3\n")
        .await
        .expect("greeting");
    let mut state = FakeMpdState {
        volume: 80,
        sampled: Some(sampled_tx),
        gate,
    };
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = line.trim();
        match text {
            "idle" => {}
            "noidle" => {
                write_half
                    .lock()
                    .await
                    .write_all(b"OK\n")
                    .await
                    .expect("noidle OK");
            }
            begin @ ("command_list_ok_begin" | "command_list_begin") => {
                handle_fake_command_list(
                    begin,
                    &mut reader,
                    &write_half,
                    &mut state,
                    &recorded,
                )
                .await;
            }
            _ => {
                handle_fake_command(text, &write_half, &mut state, &recorded).await;
            }
        }
    }
}

async fn handle_fake_command_list(
    begin: &str,
    reader: &mut BufReader<OwnedReadHalf>,
    write_half: &Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    state: &mut FakeMpdState,
    recorded: &Arc<Mutex<Vec<String>>>,
) {
    let listed = read_fake_command_list(reader).await;
    record_fake_commands(&listed, state, recorded);
    respond_fake_command_list(begin, &listed, write_half, state).await;
}

async fn read_fake_command_list(reader: &mut BufReader<OwnedReadHalf>) -> Vec<String> {
    let mut listed = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
            break;
        }
        let inner = line.trim();
        if inner == "command_list_end" {
            break;
        }
        listed.push(inner.to_string());
    }
    listed
}

fn record_fake_commands(
    listed: &[String],
    state: &mut FakeMpdState,
    recorded: &Arc<Mutex<Vec<String>>>,
) {
    for command in listed {
        update_fake_volume(command, state);
        if !matches!(
            command.as_str(),
            "status" | "playlistinfo" | "playlistlength" | "currentsong"
        ) {
            recorded
                .lock()
                .expect("commands lock")
                .push(command.clone());
        }
    }
}

async fn respond_fake_command_list(
    begin: &str,
    listed: &[String],
    write_half: &Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    state: &mut FakeMpdState,
) {
    if listed.iter().any(|command| command.starts_with("status")) {
        let sample = format!(
            "volume: {}\nrepeat: 0\nrandom: 0\nsingle: 0\nconsume: 0\nplaylist: 1\nplaylistlength: 1\nstate: play\nsong: 0\nsongid: 7\nelapsed: 0.000\nduration: 100.000\nxfade: 0\nlist_OK\nfile: A/01.flac\nduration: 100.000\nPos: 0\nId: 7\nTitle: One\nlist_OK\nOK\n",
            state.volume
        );
        write_half
            .lock()
            .await
            .write_all(sample.as_bytes())
            .await
            .expect("sample");
        if let Some(sampled) = state.sampled.take() {
            let _ = sampled.send(());
        }
    } else if begin == "command_list_ok_begin" {
        let mut writer = write_half.lock().await;
        for _ in listed {
            writer.write_all(b"list_OK\n").await.expect("list_OK");
        }
        writer.write_all(b"OK\n").await.expect("OK");
    } else {
        write_half
            .lock()
            .await
            .write_all(b"OK\n")
            .await
            .expect("OK");
    }
}

async fn handle_fake_command(
    text: &str,
    write_half: &Arc<tokio::sync::Mutex<OwnedWriteHalf>>,
    state: &mut FakeMpdState,
    recorded: &Arc<Mutex<Vec<String>>>,
) {
    recorded
        .lock()
        .expect("commands lock")
        .push(text.to_string());
    update_fake_volume(text, state);
    let gated = state.gate.as_ref().is_some_and(|gate| gate.command == text);
    if gated && let Some(gate) = state.gate.take() {
        let _ = gate.reached.send(());
        let writer = Arc::clone(write_half);
        tokio::spawn(async move {
            if gate.release.await.is_ok() {
                let mut writer = writer.lock().await;
                let _ = writer.write_all(b"OK\n").await;
            }
        });
        return;
    }
    write_half
        .lock()
        .await
        .write_all(b"OK\n")
        .await
        .expect("OK");
}

fn update_fake_volume(text: &str, state: &mut FakeMpdState) {
    if let Some(value) = text.strip_prefix("setvol ")
        && let Ok(value) = value.parse::<u8>()
    {
        state.volume = value;
    }
}

/// `eval` reads the daemon MPD session and sends commands through one host.
///
/// This catches an eval VM without `d.mpd` or a command path that bypasses
/// the daemon service.
#[tokio::test]
async fn eval_uses_the_daemon_mpd_session_and_commands() {
    let fake = start_fake_mpd().await;
    let fixture = Fixture::new();
    fixture.use_mpd(fake.port);
    let _daemon = fixture.start_daemon().await;
    tokio::time::timeout(Duration::from_secs(10), fake.sampled)
        .await
        .expect("fake MPD sample timeout")
        .expect("fake MPD sample signal");

    let output = fixture.eval("print(d.mpd.session().state)").await;
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "playing\n");

    let output = fixture
        .eval("d.mpd.set_volume(55); print(d.mpd.session().volume)")
        .await;
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "55\n");

    let output = fixture.eval("d.mpd.clear()").await;
    assert!(output.status.success(), "{}", stderr(&output));

    let commands = fake.commands.lock().expect("commands lock").clone();
    assert!(
        commands.iter().any(|command| command == "setvol 55"),
        "{commands:?}"
    );
    assert!(
        commands.iter().any(|command| command == "clear"),
        "{commands:?}"
    );

    fake.commands.lock().expect("commands lock").clear();
    let output = fixture.eval("d.mpd.add({})").await;
    assert!(output.status.success(), "{}", stderr(&output));
    let commands = fake.commands.lock().expect("commands lock").clone();
    assert!(
        !commands.iter().any(|command| command.starts_with("add")),
        "empty add must send no command: {commands:?}"
    );

    let output = fixture.eval("d.mpd.replace({}, { start = 0 })").await;
    assert!(output.status.success(), "{}", stderr(&output));
    let commands = fake.commands.lock().expect("commands lock").clone();
    assert!(
        commands.iter().any(|command| command == "clear"),
        "{commands:?}"
    );
    assert!(
        commands.iter().any(|command| command.starts_with("play")),
        "empty replace must clear and play start: {commands:?}"
    );
}

/// Two control MPD commands never overlap inside the active MPD run.
///
/// This catches an actor seam that lets a second client command reach MPD
/// while the first command still waits for its answer.
#[tokio::test]
async fn control_mpd_commands_serialize_through_one_actor() {
    let (fake, mut gate) = start_gated_fake_mpd("setvol 60").await;
    let fixture = Fixture::new();
    fixture.use_mpd(fake.port);
    let _daemon = fixture.start_daemon().await;
    tokio::time::timeout(Duration::from_secs(10), fake.sampled)
        .await
        .expect("fake MPD sample timeout")
        .expect("fake MPD sample signal");
    fake.commands.lock().expect("commands lock").clear();

    let mut first = fixture.connect().await;
    let mut second = fixture.connect().await;
    for client in [&mut first, &mut second] {
        client
            .send_line(&format!(
                r#"{{"method":"open_session","version":"{CLI_VERSION}"}}"#
            ))
            .await
            .expect("send open_session");
        let answer = client.read_line().await.expect("open_session answer");
        let answer: Value = serde_json::from_str(&answer).expect("answer json");
        assert_eq!(answer["ok"], true, "{answer}");
    }

    first
        .send_line(r#"{"method":"mpd_command","function":"set_volume","percent":60}"#)
        .await
        .expect("send first command");
    (&mut gate.reached)
        .await
        .expect("first command reaches the fake MPD");

    second
        .send_line(r#"{"method":"mpd_command","function":"set_volume","percent":61}"#)
        .await
        .expect("send second command");
    tokio::time::sleep(Duration::from_millis(150)).await;

    let commands = fake.commands.lock().expect("commands lock").clone();
    assert_eq!(
        commands,
        ["setvol 60"],
        "the second command must wait for the first answer"
    );

    gate.release.send(()).expect("release the first command");
    for client in [&mut first, &mut second] {
        let answer = client.read_line().await.expect("command answer");
        let answer: Value = serde_json::from_str(&answer).expect("answer json");
        assert_eq!(answer["ok"], true, "{answer}");
    }

    let commands = fake.commands.lock().expect("commands lock").clone();
    assert_eq!(commands, ["setvol 60", "setvol 61"]);
}

/// A daemon Action uses the same MPD host seam as `eval`.
///
/// This catches an Action path that still uses a separate MPD engine.
#[tokio::test]
async fn daemon_action_mpd_command_reaches_the_active_service() {
    let fake = start_fake_mpd().await;
    let fixture = Fixture::new();
    fixture.use_mpd(fake.port);
    let _daemon = fixture.start_daemon().await;
    tokio::time::timeout(Duration::from_secs(10), fake.sampled)
        .await
        .expect("fake MPD sample timeout")
        .expect("fake MPD sample signal");

    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client");
    let response = client
        .post(format!("http://127.0.0.1:{}/api/x", fixture.port))
        .json(&serde_json::json!({ "name": "cue" }))
        .send()
        .await
        .expect("POST x");
    assert!(response.status().is_success(), "{response:?}");

    let commands = fake.commands.lock().expect("commands lock");
    assert!(
        commands.iter().any(|command| command == "setvol 33"),
        "{commands:?}"
    );
}

/// A CLI `x` Action sends its `d.mpd` calls to the daemon MPD service.
///
/// This catches a CLI Action that starts its own MPD engine or skips the
/// control host.
#[tokio::test]
async fn x_action_mpd_command_reaches_the_daemon_service() {
    let fake = start_fake_mpd().await;
    let fixture = Fixture::new();
    fixture.use_mpd(fake.port);
    let _daemon = fixture.start_daemon().await;
    tokio::time::timeout(Duration::from_secs(10), fake.sampled)
        .await
        .expect("fake MPD sample timeout")
        .expect("fake MPD sample signal");

    let output = tokio::process::Command::new(BIN)
        .arg("x")
        .arg("cue")
        .current_dir(fixture.root.path())
        .env("HOME", &fixture.home)
        .env_remove("DATAMILE_CONFIG_PATH")
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .expect("run datamile x");

    assert!(output.status.success(), "{}", stderr(&output));
    let commands = fake.commands.lock().expect("commands lock");
    assert!(
        commands.iter().any(|command| command == "setvol 33"),
        "{commands:?}"
    );
}

/// Disabled and disconnected services report their lifecycle state and cause.
///
/// This catches a host that hides the service error behind a generic Lua
/// failure or returns a player state without a connection.
#[tokio::test]
async fn control_mpd_reports_disabled_and_connection_down() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;

    let output = fixture.eval("print(d.mpd.session().state)").await;
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "disabled\n");

    let output = fixture.eval("d.mpd.clear()").await;
    assert!(!output.status.success());
    let error = stderr(&output);
    assert!(error.contains("error: "), "{error}");
    assert!(error.contains("d.mpd.clear"), "{error}");
    assert!(error.contains("MPD is disabled"), "{error}");

    let down = Fixture::new();
    let unused = free_port();
    down.use_mpd(unused);
    let _daemon = down.start_daemon().await;
    let output = down.eval("print(d.mpd.session().state)").await;
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(stdout(&output), "unavailable\n");

    let output = down.eval("d.mpd.clear()").await;
    assert!(!output.status.success());
    let error = stderr(&output);
    assert!(error.contains("d.mpd.clear"), "{error}");
    assert!(error.contains("MPD connection is down"), "{error}");
}

/// Control MPD validation names the failing field before it checks service
/// state and keeps the session open.
///
/// This catches validation after the service check or a failure that hides
/// the failing field name.
#[tokio::test]
async fn control_mpd_validation_precedes_service_state() {
    let disabled = Fixture::new();
    let _daemon = disabled.start_daemon().await;
    let mut client = disabled.connect().await;
    client
        .send_line(&format!(
            r#"{{"method":"open_session","version":"{CLI_VERSION}"}}"#
        ))
        .await
        .expect("send");
    let _answer = client.read_line().await.expect("open_session answer");

    for (line, expected) in [
        (
            r#"{"method":"mpd_command","function":"set_volume","percent":101}"#,
            "percent",
        ),
        (
            r#"{"method":"mpd_command","function":"replace","paths":[]}"#,
            "start",
        ),
        (r#"{"method":"mpd_command","function":"bogus"}"#, "function"),
        (
            r#"{"method":"mpd_command","function":"clear","paths":[]}"#,
            "paths",
        ),
        (
            r#"{"method":"mpd_command","function":"clear","extra":1}"#,
            "extra",
        ),
    ] {
        client.send_line(line).await.expect("send invalid call");
        let error = expect_error(&mut client).await;
        assert!(error.contains(expected), "{line}: {error}");
    }

    // A valid command on a disabled service still answers its service cause.
    client
        .send_line(r#"{"method":"mpd_command","function":"clear"}"#)
        .await
        .expect("send clear");
    let error = expect_error(&mut client).await;
    assert!(error.contains("MPD is disabled"), "{error}");
}

/// Control MPD paths reject outside and relative values, and accepted values
/// reach MPD translated while directions and switches keep their meaning.
///
/// This catches translation that keeps the base, a bad path that sends a
/// command, or a value mapping that flips a direction or switch.
#[tokio::test]
async fn control_mpd_translates_paths_and_maps_commands() {
    let fake = start_fake_mpd().await;
    let enabled = Fixture::new();
    let music = enabled.use_mpd(fake.port);
    let _daemon = enabled.start_daemon().await;
    tokio::time::timeout(Duration::from_secs(10), fake.sampled)
        .await
        .expect("fake MPD sample timeout")
        .expect("fake MPD sample signal");

    let outside = fixture_root(&enabled).join("outside.flac");
    let code = format!(
        "d.mpd.replace({{ \"{}\" }}, {{ start = 0 }})",
        outside.display()
    );
    let output = enabled.eval(&code).await;
    assert!(!output.status.success());
    let error = stderr(&output);
    assert!(error.contains("d.mpd.replace"), "{error}");
    assert!(error.contains(&outside.display().to_string()), "{error}");
    assert!(error.contains("mpd.music_directory"), "{error}");
    assert!(error.contains(&music.display().to_string()), "{error}");

    for (code, expected) in [
        (
            "d.mpd.replace({ \"A/01.flac\" }, { start = 0 })",
            "A/01.flac",
        ),
        (
            "d.mpd.replace({ \"https://remote/x.flac\" }, { start = 0 })",
            "https://remote/x.flac",
        ),
    ] {
        let output = enabled.eval(code).await;
        assert!(!output.status.success(), "{code}");
        let error = stderr(&output);
        assert!(error.contains("d.mpd.replace"), "{error}");
        assert!(error.contains(expected), "{error}");
    }

    let commands = fake.commands.lock().expect("commands lock").clone();
    assert!(
        !commands.iter().any(|command| command.starts_with("add")),
        "{commands:?}"
    );

    let inside = music.join("A/01.flac");
    let normalized = music.join("A/../B/02.flac");
    let code = format!(
        "d.mpd.add({{ \"{}\", \"{}\" }}, {{ at = 3 }}); \
         d.mpd.seek_by(0); d.mpd.seek_by(-0.0); d.mpd.seek_by(-1.5); \
         d.mpd.set_repeat(true); d.mpd.set_consume(false)",
        inside.display(),
        normalized.display()
    );
    let output = enabled.eval(&code).await;
    assert!(output.status.success(), "{}", stderr(&output));

    let commands = fake.commands.lock().expect("commands lock").clone();
    assert_translated_command_log(&commands, &music);
}

fn assert_translated_command_log(commands: &[String], music: &Path) {
    assert!(
        commands
            .iter()
            .any(|command| command.starts_with("add") && command.contains("A/01.flac")),
        "{commands:?}"
    );
    assert!(
        commands
            .iter()
            .any(|command| command.starts_with("add") && command.contains("B/02.flac")),
        "{commands:?}"
    );
    assert!(
        !commands
            .iter()
            .any(|command| command.contains(&music.display().to_string())),
        "translated paths must not keep the base: {commands:?}"
    );
    assert_eq!(
        commands
            .iter()
            .filter(|command| command.as_str() == "seekcur +0.000")
            .count(),
        2,
        "{commands:?}"
    );
    assert!(
        !commands
            .iter()
            .any(|command| command.contains("seekcur -0.000")),
        "{commands:?}"
    );
    assert!(
        commands.iter().any(|command| command == "seekcur -1.500"),
        "{commands:?}"
    );
    assert!(
        commands.iter().any(|command| command == "repeat 1"),
        "{commands:?}"
    );
    assert!(
        commands.iter().any(|command| command == "consume 0"),
        "{commands:?}"
    );
}

fn fixture_root(fixture: &Fixture) -> &Path {
    fixture.root.path()
}
