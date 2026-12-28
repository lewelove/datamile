//! `datamile compile` renders every matching root on one or many workers.
//!
//! These tests run the built binary against a temporary library, so they check
//! the real argument parsing, discovery order and preview-only writes.

use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;
use tempfile::TempDir;

mod common;

use common::{stderr, write};

/// Integration tests run the built binary, not a library copy of it.
const BIN: &str = env!("CARGO_BIN_EXE_datamile");

/// A worker count this machine can run.
///
/// A count above the available parallelism is a configuration error, so a test
/// that asked for a fixed number would fail on a smaller machine. One core still
/// runs every case, just without the parallel path.
fn parallel_jobs() -> String {
    let available =
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get);

    available.min(2).to_string()
}

struct Fixture {
    root: TempDir,
    config_dir: PathBuf,
    library: PathBuf,
    home: PathBuf,
}

impl Fixture {
    /// Creates one album entity directory per name, in the given order.
    fn new(names: &[&str]) -> Self {
        let root = TempDir::new().expect("temp");
        let config_dir = root.path().join("config");
        let library = root.path().join("library");
        let home = root.path().join("home");

        std::fs::create_dir_all(&config_dir).expect("config dir");
        std::fs::create_dir_all(&home).expect("home");

        for name in names {
            write(
                &library.join(name).join("album.toml"),
                &format!("name = \"{name}\"\n"),
            );
            write(&library.join(name).join("01.flac"), "audio");
        }

        write(&config_dir.join("init.lua"), &config(root.path(), &library));

        Self {
            root,
            config_dir,
            library,
            home,
        }
    }

    fn album_dir(&self, name: &str) -> PathBuf {
        self.library.join(name)
    }

    fn album_lock(&self, name: &str) -> PathBuf {
        self.album_dir(name).join("album.lock.json")
    }

    /// Runs `datamile compile <path>` with the fixture config and `extra`
    /// arguments.
    fn compile(&self, path: &Path, extra: &[&str]) -> Output {
        Command::new(BIN)
            .arg("--silent")
            .arg("compile")
            .arg("--config")
            .arg(&self.config_dir)
            .arg(path)
            .args(extra)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(Stdio::null())
            .output()
            .expect("run datamile compile")
    }

    /// Starts `compile` with a pipe on every standard descriptor.
    fn spawn_compile(&self, extra: &[&str]) -> std::process::Child {
        Command::new(BIN)
            .arg("--silent")
            .arg("compile")
            .arg("--config")
            .arg(&self.config_dir)
            .arg(&self.library)
            .args(extra)
            .env("HOME", &self.home)
            .env_remove("DATAMILE_CONFIG_PATH")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn datamile compile")
    }

    /// Starts `compile` and reads lines from its stdout on a thread. The `Slow`
    /// album waits on standard input, so the caller controls when that root
    /// can finish.
    fn compile_streaming(&self, extra: &[&str]) -> StreamedCompile {
        let mut child = self.spawn_compile(extra);
        let stdout = child.stdout.take().expect("compile stdout");
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if sender.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let first = match receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(line) => line,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the first lock did not stream: {error}");
            }
        };

        // The `Slow` album blocks on this handle. Closing it lets that root
        // finish, so a buffered run would time out above instead.
        drop(child.stdin.take());

        let status = child.wait().expect("wait for datamile compile");
        let rest: Vec<String> = receiver.iter().collect();
        let mut error = String::new();
        child
            .stderr
            .take()
            .expect("compile stderr")
            .read_to_string(&mut error)
            .expect("read compile stderr");

        StreamedCompile {
            first,
            rest,
            status,
            error,
        }
    }
}

/// One streamed compile run, split into the first line and the rest.
struct StreamedCompile {
    first: String,
    rest: Vec<String>,
    status: ExitStatus,
    error: String,
}

/// Makes the entity directories read-only for the test and restores them
/// before the temporary tree is removed.
struct ReadOnly(Vec<PathBuf>);

impl ReadOnly {
    fn apply(dirs: Vec<PathBuf>) -> Self {
        for dir in &dirs {
            set_mode(dir, 0o555);
        }

        Self(dirs)
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        for dir in &self.0 {
            set_mode(dir, 0o755);
        }
    }
}

fn set_mode(dir: &Path, mode: u32) {
    let mut permissions = std::fs::metadata(dir)
        .expect("stat entity dir")
        .permissions();
    permissions.set_mode(mode);
    std::fs::set_permissions(dir, permissions).expect("chmod entity dir");
}

/// One album media type whose id and tag come from `album.toml`, so a broken
/// manifest fails that entity during the compile.
fn config(root: &Path, library: &Path) -> String {
    format!(
        r#"
d.config({{
    storage = {{
        cache = "{cache}",
    }},
    mpd = {{ enabled = false }},
}})

local album = d.media("album", {{
    init = "{library}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx)
        local name = d.fs.read_toml(ctx.path .. "/album.toml").name
        if name == "Slow" then
            d.system({{ "cat" }}, {{
                stdin_mode = "inherit",
                stdout = "null",
                stderr = "null",
            }})
        end
        return name
    end,
}})
album.tag("name", function(ctx)
    return d.fs.read_toml(ctx.path .. "/album.toml").name
end)
"#,
        cache = root.join("cache").display(),
        library = library.display(),
    )
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The album id of one compact Lock line.
fn line_id(line: &str) -> String {
    record_id(line.as_bytes())
}

/// The album id of one JSON Lock record.
fn record_id(record: &[u8]) -> String {
    let lock: Value = serde_json::from_slice(record).expect("one JSON Lock per record");
    lock["album"]["id"].as_str().expect("album id").to_string()
}

/// The album ids of one compact compile output, in print order.
fn ids(output: &Output) -> Vec<String> {
    stdout(output)
        .lines()
        .filter(|line| !line.is_empty())
        .map(line_id)
        .collect()
}

/// Splits NUL-terminated output into records and drops the empty tail.
fn nul_records(bytes: &[u8]) -> Vec<&[u8]> {
    let mut records: Vec<&[u8]> = bytes.split(|byte| *byte == 0).collect();

    assert_eq!(
        records.pop(),
        Some(&[][..]),
        "output must end with a NUL byte"
    );

    records
}

/// `datamile compile` writes absolute paths for a node inside the entity dir
/// and for a node outside it.
#[test]
fn compile_writes_absolute_node_paths() {
    let fixture = Fixture::new(&["A"]);
    write(&fixture.library.join("shared.flac"), "audio");
    let config = format!(
        r#"
d.config({{ storage = {{ cache = "{cache}" }}, mpd = {{ enabled = false }} }})

local item = d.node("item", {{
    select = function(ctx) return {{ ctx.path .. "/01.flac", ctx.path .. "/../shared.flac" }} end,
}})

local album = d.media("album", {{
    init = "{library}",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx)
        return d.fs.read_toml(ctx.path .. "/album.toml").name
    end,
    nodes = {{ "item" }},
}})
"#,
        cache = fixture.root.path().join("cache").display(),
        library = fixture.library.display(),
    );
    write(&fixture.config_dir.join("init.lua"), &config);

    let output = fixture.compile(&fixture.album_dir("A"), &["--pretty"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let lock: Value = serde_json::from_str(&stdout(&output)).expect("lock json");
    let paths: Vec<&str> = lock["album"]["nodes"]["item"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["location"]["path"].as_str().expect("path"))
        .collect();
    let inside = fixture
        .album_dir("A")
        .canonicalize()
        .expect("album dir")
        .join("01.flac")
        .to_string_lossy()
        .to_string();
    let outside = fixture
        .library
        .join("shared.flac")
        .canonicalize()
        .expect("shared file")
        .to_string_lossy()
        .to_string();

    assert_eq!(paths, [inside.as_str(), outside.as_str()]);
}

/// Serial, parallel and default worker counts print the same locks in
/// discovery order, and none of them writes a lock into a read-only entity.
#[test]
fn compile_prints_identical_locks_for_any_job_count() {
    let fixture = Fixture::new(&["Gamma", "Alpha", "Delta", "Beta"]);
    let _read_only = ReadOnly::apply(
        ["Gamma", "Alpha", "Delta", "Beta"]
            .iter()
            .map(|name| fixture.album_dir(name))
            .collect(),
    );

    let serial = fixture.compile(&fixture.library, &["-j", "1"]);
    let parallel = fixture.compile(&fixture.library, &["-j", &parallel_jobs()]);
    let default = fixture.compile(&fixture.library, &[]);

    for output in [&serial, &parallel, &default] {
        assert!(output.status.success(), "stderr: {}", stderr(output));
    }

    assert_eq!(serial.stdout, parallel.stdout);
    assert_eq!(serial.stdout, default.stdout);
    assert_eq!(ids(&serial), ["Alpha", "Beta", "Delta", "Gamma"]);

    for name in ["Alpha", "Beta", "Delta", "Gamma"] {
        assert!(
            !fixture.album_lock(name).exists(),
            "compile wrote {}",
            fixture.album_lock(name).display()
        );
    }
}

/// The help text names the jobs flag, its default order, and the NUL flag.
#[test]
fn compile_help_lists_the_output_flags() {
    let output = Command::new(BIN)
        .args(["compile", "--help"])
        .output()
        .expect("run datamile compile --help");

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let help = stdout(&output);
    assert!(help.contains("-j, --jobs <JOBS>"), "help: {help}");
    assert!(help.contains("-0"), "help: {help}");
    assert!(!help.contains("--null"), "help: {help}");
    assert!(help.contains("compiler.jobs"), "help: {help}");
}

/// `-0` ends each compact Lock with a NUL byte, so `xargs -0` gets one
/// argument per album and never splits a name at its spaces.
#[test]
fn compile_ends_compact_locks_with_nul() {
    let fixture = Fixture::new(&["Alpha", "Beta Gamma"]);
    let output = fixture.compile(&fixture.library, &["-0"]);

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(
        !output.stdout.contains(&b'\n'),
        "compact NUL output must not contain a newline"
    );

    let ids: Vec<String> = nul_records(&output.stdout)
        .into_iter()
        .map(record_id)
        .collect();

    assert_eq!(ids, ["Alpha", "Beta Gamma"]);
}

/// `--pretty` and `-0` work together: each multi-line Lock is one NUL record.
#[test]
fn compile_keeps_pretty_locks_apart_with_nul() {
    let fixture = Fixture::new(&["Alpha", "Beta"]);
    let output = fixture.compile(&fixture.library, &["-0", "--pretty"]);

    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let records = nul_records(&output.stdout);
    assert_eq!(records.len(), 2);

    for record in records {
        assert!(
            record.contains(&b'\n'),
            "a pretty Lock must span several lines"
        );
        let _: Value = serde_json::from_slice(record).expect("pretty lock per NUL");
    }
}

/// A reader that closes the pipe after one Lock stops the run without an
/// error. The `Slow` album writes next and hits the closed pipe.
#[test]
fn compile_stops_cleanly_when_the_reader_closes() {
    let fixture = Fixture::new(&["Alpha", "Slow"]);
    let mut child = fixture.spawn_compile(&["-j", &parallel_jobs()]);
    let stdout = child.stdout.take().expect("compile stdout");
    let (sender, receiver) = mpsc::channel();

    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        reader.read_line(&mut line).expect("first lock line");
        sender.send(line).expect("send first lock line");
        // Returning closes the read end, so the next Lock hits a closed pipe.
    });

    let first = receiver
        .recv_timeout(Duration::from_secs(10))
        .expect("the first lock did not stream");
    assert_eq!(line_id(&first), "Alpha");

    drop(child.stdin.take());

    let status = child.wait().expect("wait for datamile compile");
    let mut error = String::new();
    child
        .stderr
        .take()
        .expect("compile stderr")
        .read_to_string(&mut error)
        .expect("read compile stderr");

    assert!(status.success(), "closed pipe must not fail: {error}");
    assert!(error.is_empty(), "a closed pipe must stay quiet: {error}");
}

/// A later root that blocks does not hold back the earlier Locks. The first
/// line arrives while the `Slow` album still waits on standard input.
#[test]
fn compile_streams_locks_before_the_run_ends() {
    for jobs in ["1".to_string(), parallel_jobs()] {
        let fixture = Fixture::new(&["Alpha", "Slow"]);
        let streamed = fixture.compile_streaming(&["-j", &jobs]);

        assert!(streamed.status.success(), "jobs {jobs}: {}", streamed.error);
        assert_eq!(line_id(&streamed.first), "Alpha", "jobs {jobs}");

        let mut lines = streamed.rest;
        lines.insert(0, streamed.first);
        let ids: Vec<String> = lines.iter().map(|line| line_id(line)).collect();

        assert_eq!(ids, ["Alpha", "Slow"], "jobs {jobs}");
    }
}

/// One broken entity fails the whole run on a worker pool, and the message
/// names the entity directory that failed.
#[test]
fn compile_fails_when_one_entity_fails() {
    let fixture = Fixture::new(&["Alpha", "Broken"]);
    write(&fixture.album_dir("Broken").join("album.toml"), "name =\n");

    let output = fixture.compile(&fixture.library, &["-j", &parallel_jobs()]);

    assert!(!output.status.success(), "expected a non-zero exit");
    let error = stderr(&output);
    assert!(error.contains("Broken"), "unexpected stderr: {error}");
    assert!(
        !fixture.album_lock("Broken").exists(),
        "a failed compile wrote a lock"
    );
}

/// A missing or relative `mpd.music_directory` fails the CLI config load and
/// exits 1 with the normal `Error:` prefix.
#[test]
fn compile_reports_a_bad_mpd_music_directory() {
    for declaration in [
        "d.config({ mpd = { enabled = true } })",
        "d.config({ mpd = { enabled = true, music_directory = \"../library\" } })",
        "d.config({ mpd = { enabled = true, music_directory = \"/does-not-exist/datamile\" } })",
    ] {
        let fixture = Fixture::new(&["A"]);
        write(&fixture.config_dir.join("init.lua"), declaration);

        let output = fixture.compile(&fixture.library, &[]);
        assert!(!output.status.success(), "expected a non-zero exit");
        let error = stderr(&output);
        assert!(error.starts_with("Error: "), "unexpected stderr: {error}");
        assert!(
            error.contains("mpd.music_directory"),
            "unexpected stderr: {error}"
        );
    }
}

/// The home default locates compile without `--config`.
///
/// This catches a resolver that misses the home default configuration.
#[test]
fn compile_uses_the_home_default_config() {
    let fixture = Fixture::new(&["Alpha"]);
    let default_dir = fixture.home.join(".config");
    std::fs::create_dir_all(&default_dir).expect("home config parent");
    std::os::unix::fs::symlink(&fixture.config_dir, default_dir.join("datamile"))
        .expect("home config link");

    let output = Command::new(BIN)
        .arg("--silent")
        .arg("compile")
        .arg(&fixture.library)
        .env("HOME", &fixture.home)
        .output()
        .expect("run compile with the default config");

    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert_eq!(ids(&output), ["Alpha"]);
}
