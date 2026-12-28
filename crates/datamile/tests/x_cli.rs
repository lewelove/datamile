//! `datamile x` asks a live daemon for locks and then runs the action in the
//! CLI process. These tests drive a real daemon in a temporary `$HOME` and
//! check the target flags, the order they produce, and what the CLI prints.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};
use tempfile::TempDir;

mod common;

use common::{Daemon, free_port, stderr, write};

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");
const READY_TIMEOUT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(100);
/// `Fixture::new` writes exactly this many albums per media type.
const ALBUMS_ON_DISK: usize = 2;

struct Fixture {
    root: TempDir,
    config_dir: PathBuf,
    lib: PathBuf,
    home: PathBuf,
    port: u16,
    /// The media types this fixture declares, in declaration order.
    types: &'static [&'static str],
}

impl Fixture {
    /// Two media types share one entity dir each, so every dir holds two lock
    /// files. The working-directory heuristic is ambiguous here.
    fn new() -> Self {
        Self::with_types(&["album", "cd"])
    }

    /// One media type only, so every entity dir holds one lock file.
    fn single() -> Self {
        Self::with_types(&["album"])
    }

    fn with_types(types: &'static [&'static str]) -> Self {
        let root = TempDir::new().expect("temp");
        let config_dir = root.path().join("config");
        let lib = root.path().join("albums");
        let home = root.path().join("home");
        let port = free_port();

        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::create_dir_all(&home).expect("home");

        write_album(&lib, "Alpha");
        write_album(&lib, "Beta");
        write(
            &config_dir.join("init.lua"),
            &config(root.path(), &lib, port, types),
        );
        let home_config = home.join(".config");
        std::fs::create_dir_all(&home_config).expect("home config parent");
        std::os::unix::fs::symlink(&config_dir, home_config.join("datamile"))
            .expect("home config link");

        Self {
            root,
            config_dir,
            lib,
            home,
            port,
            types,
        }
    }

    fn album_lock(&self, name: &str) -> PathBuf {
        self.lib.join(name).join("album.lock.json")
    }

    fn cd_lock(&self, name: &str) -> PathBuf {
        self.lib.join(name).join("cd.lock.json")
    }

    fn album_dir(&self, name: &str) -> String {
        self.lib.join(name).to_string_lossy().into_owned()
    }

    fn missing_lock(&self) -> PathBuf {
        self.root.path().join("missing.lock.json")
    }

    /// Runs `datamile x <args>` as a child of the daemon's `$HOME`, with stdin
    /// not a terminal so `ctx.isatty` is deterministic.
    async fn x(&self, args: &[&str]) -> Output {
        self.x_in(&self.home.clone(), args).await
    }

    /// The same, with an explicit shell working directory.
    async fn x_in(&self, cwd: &Path, args: &[&str]) -> Output {
        let mut command = tokio::process::Command::new(BIN);
        command
            .arg("x")
            .args(args)
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(Stdio::null());

        command.output().await.expect("run datamile x")
    }

    /// Starts the daemon and waits until both entities of every declared media
    /// type are indexed, so no test races the first compile pass.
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
        self.wait_until_indexed().await;

        daemon
    }

    async fn wait_until_indexed(&self) {
        let client = local_client();
        let deadline = std::time::Instant::now() + READY_TIMEOUT;

        while std::time::Instant::now() < deadline {
            if all_media_types_indexed(&client, self.port, self.types).await {
                return;
            }

            tokio::time::sleep(POLL_INTERVAL).await;
        }

        panic!(
            "daemon on port {} never indexed both media types",
            self.port
        );
    }
}

async fn all_media_types_indexed(
    client: &reqwest::Client,
    port: u16,
    types: &[&str],
) -> bool {
    for media_type in types {
        let Ok(response) = client
            .post(format!("http://127.0.0.1:{port}/api/view"))
            .json(&json!({ "predicate": { "media": media_type } }))
            .send()
            .await
        else {
            return false;
        };
        let Ok(body) = response.json::<Value>().await else {
            return false;
        };
        let Some(targets) = body["targets"].as_array() else {
            return false;
        };
        if targets.len() != ALBUMS_ON_DISK {
            return false;
        }
    }

    true
}

fn write_album(lib: &Path, name: &str) {
    write(
        &lib.join(name).join("album.toml"),
        &format!("name = \"{name}\"\n"),
    );
}

fn local_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("client")
}

/// The declared media types over the same dirs and the test actions, all
/// writing to the temporary cache root.
fn config(root: &Path, lib: &Path, port: u16, types: &[&str]) -> String {
    let mut declarations = String::new();
    for media_type in types {
        let _ = writeln!(declarations, "album_like(\"{media_type}\")");
    }

    format!(
        r#"
d.config({{
    storage = {{
        cache = "{cache}",
    }},
    server = {{ port = {port} }},
    mpd = {{ enabled = false }},
}})

local track = d.node("track", {{
    select = function(_ctx) return {{ {{}} }} end,
}})
track.tag("title", function(_ctx) return "Track" end)

local function album_like(name)
    local root = d.media(name, {{
        init = "{lib}",
        select = function(dir) return d.fs.roots(dir, "album.toml") end,
        id = function(ctx) return ctx.tags.name end,
        nodes = {{ "track" }},
    }})
    root.tag("name", function(ctx)
        return d.fs.read_toml(ctx.path .. "/album.toml").name
    end)
    root.object("info", function(_ctx)
        return {{ owned = true }}
    end)

    return root
end

{declarations}

datamile.action("open_album", {{
    run = function(ctx)
        if #ctx.targets == 0 then
            print("targetless")
            return
        end

        for _, target in ipairs(ctx.targets) do
            print(target.media .. ":" .. target.value.id .. ":" .. table.concat(ctx.options, ","))
        end
    end,
}})

datamile.action("show", {{
    run = function(ctx)
        for _, target in ipairs(ctx.targets) do
            local steps = target.steps == nil and "nil" or table.concat(target.steps, ".")
            print(target.media .. ":" .. steps .. ":" .. type(target.value))
        end
    end,
}})

datamile.action("pick", {{
    run = function(ctx)
        for _, target in ipairs(ctx.targets) do
            local id = target.value.id
            if id == "Alpha" then
                error("boom " .. id)
            end

            print("picked:" .. id)
        end
    end,
}})

datamile.action("session_probe", {{
    run = function(_ctx)
        print("session:" .. d.mpd.session().state)
    end,
}})

datamile.action("cwd_probe", {{
    run = function(_ctx)
        local note = d.fs.read("cwd-note.txt")
        local cwd = d.str.trim(d.system({{"pwd"}}).stdout)
        print(tostring(note) .. "|" .. cwd)
    end,
}})
"#,
        cache = root.join("cache").display(),
        lib = lib.display(),
        port = port,
        declarations = declarations,
    )
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn lines(output: &Output) -> Vec<String> {
    stdout(output)
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// Without a daemon there is no entity index, so the CLI refuses instead of
/// resolving anything itself.
#[tokio::test]
async fn refuses_to_run_without_a_daemon() {
    let fixture = Fixture::single();

    let output = fixture.x(&["open_album", "-t", "album", "Alpha"]).await;

    assert!(!output.status.success(), "expected a non-zero exit");
    assert!(
        stderr(&output).contains("datamile server"),
        "unexpected stderr: {}",
        stderr(&output)
    );
}

/// The daemon check comes before the lock files are read, so a user with no
/// daemon learns that first even when a lock path is bad.
#[tokio::test]
async fn the_daemon_check_comes_before_lock_reading() {
    let fixture = Fixture::single();
    let missing = fixture.missing_lock();

    let output = fixture
        .x(&["open_album", "-l", &missing.to_string_lossy()])
        .await;

    assert!(!output.status.success(), "expected a non-zero exit");
    let error = stderr(&output);
    assert!(error.contains("datamile server"), "{error}");
    assert!(!error.contains("cannot read lock"), "{error}");
}

/// Repeated `-t` flags run the action once with every target, in argument
/// order, and the trailing options reach the action unchanged.
#[tokio::test]
async fn repeated_targets_keep_order_and_duplicates() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let output = fixture
        .x(&[
            "open_album",
            "-t",
            "album",
            "Beta",
            "-t",
            "album",
            "Alpha",
            "-t",
            "album",
            "Beta",
            "--",
            "-f",
            "x",
        ])
        .await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        lines(&output),
        ["album:Beta:-f,x", "album:Alpha:-f,x", "album:Beta:-f,x"]
    );
}

/// A CLI Action resolves relative `d.fs` reads and child processes from the CLI
/// process directory.
///
/// This catches an Action that uses the configuration directory for CLI runs.
#[tokio::test]
async fn action_runs_with_cli_process_dir_as_working_dir() {
    let fixture = Fixture::single();
    write(&fixture.config_dir.join("cwd-note.txt"), "config-note");
    let _daemon = fixture.start_daemon().await;
    let work = fixture.root.path().join("work");
    std::fs::create_dir_all(&work).expect("work dir");
    write(&work.join("cwd-note.txt"), "work-note");

    let output = fixture.x_in(&work, &["cwd_probe"]).await;
    let expected = work.canonicalize().expect("canonical work dir");
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        lines(&output),
        [format!("work-note|{}", expected.display())]
    );
}

/// A dash in the CLI name reaches the underscore declaration, because a
/// declaration name never carries a dash.
#[tokio::test]
async fn a_dash_name_runs_the_underscore_action() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let output = fixture.x(&["open-album", "-t", "album", "Alpha"]).await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["album:Alpha:"]);
}

/// A target path can name a tag, a 1-based node, or an object field. The
/// server resolves each one against the lock, and the CLI passes it through.
#[tokio::test]
async fn target_paths_name_any_lock_subsection() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let output = fixture
        .x(&[
            "show",
            "-t",
            "album",
            "Alpha",
            "-t",
            "album.tags.name",
            "Alpha",
            "-t",
            "album.nodes.track.1",
            "Alpha",
            "-t",
            "album.objects.info.owned",
            "Alpha",
            "-t",
            "album.missing",
            "Alpha",
        ])
        .await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        lines(&output),
        [
            "album:nil:table",
            "album:tags.name:string",
            "album:nodes.track.1:table",
            "album:objects.info.owned:boolean",
            "album:missing:nil",
        ]
    );
}

/// `-l` reads the entity id from the lock file and names the lock root when no
/// path follows it.
#[tokio::test]
async fn lock_flag_uses_the_entity_root_by_default() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let lock = fixture.album_lock("Alpha");

    let output = fixture
        .x(&["open_album", "-l", &lock.to_string_lossy()])
        .await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["album:Alpha:"]);
}

/// A path after `-l` overrides the lock root.
#[tokio::test]
async fn lock_flag_takes_an_optional_path() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let lock = fixture.album_lock("Alpha");

    let output = fixture
        .x(&["show", "-l", &lock.to_string_lossy(), "album.tags.name"])
        .await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["album:tags.name:string"]);
}

/// A relative `-l` file resolves against the shell's working directory.
#[tokio::test]
async fn lock_flag_accepts_a_relative_file() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let cwd = fixture.root.path().to_path_buf();

    let output = fixture
        .x_in(&cwd, &["open_album", "-l", "albums/Alpha/album.lock.json"])
        .await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["album:Alpha:"]);
}

/// A target before a lock keeps its place, and repeated locks keep theirs.
#[tokio::test]
async fn repeated_locks_and_targets_keep_their_order() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let alpha = fixture.album_lock("Alpha");
    let beta = fixture.album_lock("Beta");

    let output = fixture
        .x(&[
            "show",
            "-t",
            "album",
            "Alpha",
            "-l",
            &alpha.to_string_lossy(),
            "album.tags.name",
            "-l",
            &beta.to_string_lossy(),
        ])
        .await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(
        lines(&output),
        [
            "album:nil:table",
            "album:tags.name:string",
            "album:nil:table",
        ]
    );
}

/// A `~` in the `-l` file expands to `$HOME`.
#[tokio::test]
async fn lock_flag_expands_a_home_directory() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let copy = fixture.home.join("album.lock.json");
    std::fs::copy(fixture.album_lock("Alpha"), &copy).expect("copy lock");

    let output = fixture.x(&["open_album", "-l", "~/album.lock.json"]).await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["album:Alpha:"]);
}

/// `-t` and `-l` may interleave, and the CLI keeps the exact caller order.
#[tokio::test]
async fn target_and_lock_flags_keep_their_interleaved_order() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let lock = fixture.album_lock("Beta");

    let output = fixture
        .x(&[
            "open_album",
            "-l",
            &lock.to_string_lossy(),
            "-t",
            "album",
            "Alpha",
        ])
        .await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["album:Beta:", "album:Alpha:"]);
}

/// A forged lock names an id the daemon never indexed, so the server answers
/// `404` and the CLI fails before any run.
#[tokio::test]
async fn a_forged_lock_id_fails_at_the_server() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let mut lock: Value = serde_json::from_str(
        &std::fs::read_to_string(fixture.album_lock("Alpha")).unwrap(),
    )
    .expect("lock json");
    lock["album"]["id"] = json!("forged");
    let forged = fixture.home.join("forged/album.lock.json");
    write(&forged, &lock.to_string());

    let output = fixture
        .x(&["open_album", "-l", &forged.to_string_lossy()])
        .await;

    assert!(!output.status.success(), "expected a non-zero exit");
    let error = stderr(&output);
    assert!(error.contains("not indexed"), "{error}");
    assert!(error.contains("forged"), "{error}");
    assert!(
        stdout(&output).is_empty(),
        "no run started: {}",
        stdout(&output)
    );
}

/// A bad `[PATH]` fails at `parse_locator` before the daemon is called.
#[tokio::test]
async fn an_invalid_path_fails_before_the_daemon() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let lock = fixture.album_lock("Alpha");

    let output = fixture
        .x(&["open_album", "-l", &lock.to_string_lossy(), "album..name"])
        .await;

    assert!(!output.status.success(), "expected a non-zero exit");
    assert!(
        stderr(&output).contains("Invalid target path"),
        "unexpected stderr: {}",
        stderr(&output)
    );
}

/// A missing `-l` file fails before the daemon is called.
#[tokio::test]
async fn a_missing_lock_file_fails_before_the_daemon() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let missing = fixture.missing_lock();

    let output = fixture
        .x(&["open_album", "-l", &missing.to_string_lossy()])
        .await;

    assert!(!output.status.success(), "expected a non-zero exit");
    assert!(
        stderr(&output).contains("cannot read lock"),
        "unexpected stderr: {}",
        stderr(&output)
    );
}

/// With neither flag, one lock in the working directory names the target.
#[tokio::test]
async fn one_lock_in_the_working_directory_is_the_target() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let cwd = fixture.lib.join("Alpha");

    let output = fixture.x_in(&cwd, &["open_album"]).await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["album:Alpha:"]);
}

/// Two locks in the working directory are ambiguous, so the CLI names both
/// flags that can fix it.
#[tokio::test]
async fn two_locks_in_the_working_directory_are_ambiguous() {
    let fixture = Fixture::new();
    let _daemon = fixture.start_daemon().await;
    let cwd = fixture.lib.join("Alpha");

    assert!(fixture.album_lock("Alpha").is_file());
    assert!(fixture.cd_lock("Alpha").is_file());

    let output = fixture.x_in(&cwd, &["open_album"]).await;

    assert!(!output.status.success());
    let error = stderr(&output);
    assert!(error.contains("ambiguous"), "{error}");
    assert!(error.contains("-t/--target"), "{error}");
    assert!(error.contains("-l/--lock"), "{error}");
    assert!(stdout(&output).is_empty(), "no run started");
}

/// With neither flag and no lock in the working directory, the action runs
/// once with no targets.
#[tokio::test]
async fn no_lock_in_the_working_directory_runs_targetless() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let output = fixture.x(&["open_album"]).await;

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(lines(&output), ["targetless"]);
}

/// A raising `run(ctx)` keeps the output it printed before the error, and the
/// CLI exits `1`.
#[tokio::test]
async fn a_raising_run_keeps_earlier_output() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let output = fixture
        .x(&["pick", "-t", "album", "Beta", "-t", "album", "Alpha"])
        .await;

    assert!(!output.status.success(), "expected a non-zero exit");
    assert!(
        stdout(&output).contains("picked:Beta"),
        "stdout: {} stderr: {}",
        stdout(&output),
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("boom Alpha"),
        "unexpected stderr: {}",
        stderr(&output)
    );
}

/// `-t` needs both a locator and an id, so a locator without an id fails at
/// argument parsing.
#[tokio::test]
async fn a_target_locator_without_an_id_fails() {
    let fixture = Fixture::single();

    let output = fixture.x(&["open_album", "-t", "album"]).await;

    assert!(!output.status.success(), "expected a non-zero exit");
    assert!(stdout(&output).is_empty(), "no run started");
}

/// A `-l` locator that names another Media type fails in the CLI before the
/// request reaches the daemon.
#[tokio::test]
async fn a_lock_locator_with_another_media_type_fails_before_the_request() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;
    let lock = fixture.album_lock("Alpha");

    let output = fixture
        .x(&["show", "-l", &lock.to_string_lossy(), "cd.tags.name"])
        .await;

    assert!(!output.status.success(), "expected a non-zero exit");
    assert!(
        stderr(&output).contains("media type"),
        "unexpected stderr: {}",
        stderr(&output)
    );
    assert!(stdout(&output).is_empty(), "no run started");
}

/// A flag outside the declared set fails argument parsing before any run.
#[tokio::test]
async fn unknown_flags_fail_argument_parsing() {
    let fixture = Fixture::single();

    for flag in ["--dir", "--media"] {
        let output = fixture
            .x(&["open_album", flag, &fixture.album_dir("Alpha")])
            .await;

        assert!(!output.status.success(), "{flag} must be refused");
        assert!(
            stderr(&output).contains(flag),
            "error for {flag}: {}",
            stderr(&output)
        );
        assert!(stdout(&output).is_empty(), "no run started: {flag}");
    }
}

/// A local Action reads the disabled session object when MPD is off.
///
/// The failure this catches is a local CLI host that refuses a session read
/// or lacks the lifecycle object.
#[tokio::test]
async fn local_action_session_reports_disabled() {
    let fixture = Fixture::single();
    let _daemon = fixture.start_daemon().await;

    let output = fixture.x(&["session_probe"]).await;

    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("session:disabled"),
        "unexpected stdout: {}",
        stdout(&output)
    );
}

/// A local Action reads the unavailable session object when no MPD server is
/// reachable.
///
/// The failure this catches is a local CLI host that waits or fails instead of
/// returning the lifecycle object.
#[tokio::test]
async fn local_action_session_reports_unavailable() {
    let fixture = Fixture::single();
    let mpd_port = free_port();
    let config = std::fs::read_to_string(fixture.config_dir.join("init.lua"))
        .expect("read config")
        .replace(
            "mpd = { enabled = false }",
            &format!(
                "mpd = {{ enabled = true, host = \"127.0.0.1\", port = {mpd_port}, music_directory = \"{}\" }}",
                fixture.lib.display()
            ),
        );
    write(&fixture.config_dir.join("init.lua"), &config);
    let _daemon = fixture.start_daemon().await;

    let output = fixture.x(&["session_probe"]).await;

    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("session:unavailable"),
        "unexpected stdout: {}",
        stdout(&output)
    );
}
