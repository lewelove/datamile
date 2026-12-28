//! `d.system` behaviour: sync, detach, stdio, environment, timeout and signal.

use std::time::{Duration, Instant};

use mlua::Table;

use crate::tests::{lua, path_string};

fn trimmed(value: &str) -> &str {
    value.trim()
}

/// A simple command returns its output, its code and `ok = true`. Catches a
/// spawn or stream-plumbing regression that would lose stdout or report a
/// wrong exit code.
#[test]
fn sync_captures_stdout() {
    let lua = lua();

    let result: Table = lua
        .load(r#"return d.system({ "echo", "hello" })"#)
        .eval()
        .expect("run the command");

    assert_eq!(result.get::<i32>("code").expect("code"), 0);
    assert!(result.get::<bool>("ok").expect("ok"));
    assert_eq!(
        trimmed(&result.get::<String>("stdout").expect("stdout")),
        "hello"
    );
}

/// A string command goes through a shell, so pipes and quoting work. Catches a
/// regression that would split the string on spaces instead of using `sh -c`.
#[test]
fn string_command_runs_through_a_shell() {
    let lua = lua();

    let result: Table = lua
        .load(r#"return d.system("echo 'datamile engine' | tr 'a-z' 'A-Z'")"#)
        .eval()
        .expect("run the pipeline");

    assert_eq!(
        trimmed(&result.get::<String>("stdout").expect("stdout")),
        "DATAMILE ENGINE"
    );
}

/// `stdin` accepts a string or an array of lines, and the child receives both.
/// Catches a regression that would leave the pipe open and hang, or join the
/// lines without the separator the child expects.
#[test]
fn stdin_accepts_a_string_and_a_line_array() {
    let lua = lua();

    let text: String = lua
        .load(r#"return d.system({ "cat" }, { stdin = "testing stdin" }).stdout"#)
        .eval()
        .expect("pipe the text");
    assert_eq!(text, "testing stdin");

    let lines: String = lua
        .load(r#"return d.system({ "cat" }, { stdin = { "first", "second" } }).stdout"#)
        .eval()
        .expect("pipe the lines");
    assert_eq!(lines, "first\nsecond");
}

/// The `pipe`/`inherit`/`null` words are ordinary stdin text, not stream
/// modes. Catches a regression that would read a `stdin` string as a mode and
/// send no data.
#[test]
fn stdin_keeps_control_words_as_text() {
    let lua = lua();

    let words: Table = lua
        .load(
            r#"
            return {
                inherit = d.system({ "cat" }, { stdin = "inherit" }).stdout,
                null = d.system({ "cat" }, { stdin = "null" }).stdout,
            }
            "#,
        )
        .eval()
        .expect("pipe the words");

    assert_eq!(words.get::<String>("inherit").expect("inherit"), "inherit");
    assert_eq!(words.get::<String>("null").expect("null"), "null");
}

/// `stdio`, `stdout` and `stderr` accept the three stream modes. Catches a
/// regression that would always pipe, so `null` or `inherit` still captured
/// output.
#[test]
fn stdio_modes_are_honoured() {
    let lua = lua();

    let hidden: Table = lua
        .load(r#"return d.system({ "echo", "hidden" }, { stdio = "null" })"#)
        .eval()
        .expect("run with null stdio");
    assert_eq!(hidden.get::<String>("stdout").expect("stdout"), "");

    let piped: Table = lua
        .load(r#"return d.system({ "echo", "visible" }, { stdout = "pipe" })"#)
        .eval()
        .expect("run with a pipe");
    assert_eq!(
        trimmed(&piped.get::<String>("stdout").expect("stdout")),
        "visible"
    );

    // `inherit` sends the child's output to the test process, so the result
    // table must stay empty.
    let inherited: Table = lua
        .load(r#"return d.system({ "true" }, { stdio = "inherit" })"#)
        .eval()
        .expect("run with inherited stdio");
    assert_eq!(inherited.get::<String>("stdout").expect("stdout"), "");
    assert!(inherited.get::<bool>("ok").expect("ok"));

    let disabled: Table = lua
        .load(r#"return d.system({ "sh", "-c", "echo out; echo err >&2" }, { stdout = false, stderr = false })"#)
        .eval()
        .expect("run with both streams off");
    assert_eq!(disabled.get::<String>("stdout").expect("stdout"), "");
    assert_eq!(disabled.get::<String>("stderr").expect("stderr"), "");
}

/// `stdin_mode` is honoured when it names a mode, and data without a mode
/// still implies a pipe. Catches a regression that would ignore an explicit
/// mode, or silently drop the data it cannot write.
#[test]
fn stdin_mode_is_honoured() {
    let lua = lua();

    let explicit: String = lua
        .load(r#"return d.system({ "cat" }, { stdin = "data", stdin_mode = "pipe" }).stdout"#)
        .eval()
        .expect("pipe with an explicit mode");
    assert_eq!(explicit, "data");

    let no_data: Table = lua
        .load(r#"return d.system({ "true" }, { stdin_mode = "null" })"#)
        .eval()
        .expect("run with a null stdin");
    assert!(no_data.get::<bool>("ok").expect("ok"));

    for code in [
        r#"return d.system({ "true" }, { stdin = "data", stdin_mode = "null" })"#,
        r#"return d.system({ "true" }, { stdin = true, stdin_mode = "pipe" })"#,
    ] {
        assert!(lua.load(code).eval::<Table>().is_err(), "{code} must fail");
    }
}

/// `isatty` answers for the three standard descriptors and fails loudly for
/// any other one. Catches a regression that would guess `false` for a
/// descriptor the library cannot check.
#[test]
fn isatty_handles_each_descriptor() {
    let lua = lua();

    for code in [
        "return d.system.isatty(0)",
        "return d.system.isatty(1)",
        "return d.system.isatty(2)",
        "return d.system.isatty()",
    ] {
        let answer: mlua::Value = lua.load(code).eval().expect("ask for the descriptor");

        assert!(
            matches!(answer, mlua::Value::Boolean(_)),
            "{code} must answer with a boolean"
        );
    }

    assert!(
        lua.load("return d.system.isatty(-1)")
            .eval::<bool>()
            .is_err()
    );
}

/// A large stdin and a large stdout both complete. Catches a regression where
/// the parent blocks writing stdin while the child blocks writing stdout, which
/// deadlocks once a pipe buffer fills.
#[test]
fn large_streams_do_not_deadlock() {
    let lua = lua();

    let length: usize = lua
        .load(
            r#"
            local payload = string.rep("0123456789abcdef", 16384)
            return #d.system({ "cat" }, { stdin = payload }).stdout
            "#,
        )
        .eval()
        .expect("pipe a large payload");
    assert_eq!(length, 16 * 16384);

    let output: usize = lua
        .load(r#"return #d.system({ "sh", "-c", "head -c 262144 /dev/zero | tr '\\0' 'A'" }).stdout"#)
        .eval()
        .expect("read a large output");
    assert_eq!(output, 262_144);
}

/// A child that exits before reading its stdin still returns. Catches a
/// regression where the stdin writer blocks forever on a closed pipe.
#[test]
fn a_child_that_exits_early_does_not_hang() {
    let lua = lua();

    let code: i32 = lua
        .load(
            r#"
            local payload = string.rep("0123456789abcdef", 16384)
            return d.system({ "true" }, { stdin = payload }).code
            "#,
        )
        .eval()
        .expect("run a child that exits early");

    assert_eq!(code, 0);
}

/// Standard output and standard error stay apart. Catches a regression that
/// would merge the two streams into one field.
#[test]
fn stdout_and_stderr_stay_apart() {
    let lua = lua();

    let result: Table = lua
        .load(r#"return d.system({ "sh", "-c", "echo out; echo err >&2" })"#)
        .eval()
        .expect("run the command");

    assert_eq!(
        trimmed(&result.get::<String>("stdout").expect("stdout")),
        "out"
    );
    assert_eq!(
        trimmed(&result.get::<String>("stderr").expect("stderr")),
        "err"
    );
}

/// A non-zero exit is a normal result with `ok = false`. Catches a regression
/// that would turn a failed command into a Lua error and lose its code.
#[test]
fn a_non_zero_exit_is_not_an_error() {
    let lua = lua();

    let result: Table = lua
        .load(r#"return d.system({ "sh", "-c", "exit 42" })"#)
        .eval()
        .expect("run the command");

    assert_eq!(result.get::<i32>("code").expect("code"), 42);
    assert!(!result.get::<bool>("ok").expect("ok"));
}

/// `env` adds variables and `clear_env` removes the inherited ones. Catches a
/// regression that would drop the injected map or leak the parent environment.
#[test]
fn environment_options_are_honoured() {
    let lua = lua();

    let injected: String = lua
        .load(r#"return d.system({ "sh", "-c", "echo $TEST_VAR" }, { env = { TEST_VAR = "injected" } }).stdout"#)
        .eval()
        .expect("inject a variable");
    assert_eq!(trimmed(&injected), "injected");

    let cleared: String = lua
        .load(r#"return d.system({ "sh", "-c", "echo -n $HOME" }, { clear_env = true }).stdout"#)
        .eval()
        .expect("clear the environment");
    assert_eq!(cleared, "");

    let kept: String = lua
        .load(r#"return d.system({ "sh", "-c", "echo -n $EXPLICIT_VAR" }, { clear_env = true, env = { EXPLICIT_VAR = "kept" } }).stdout"#)
        .eval()
        .expect("clear the environment but keep one variable");
    assert_eq!(kept, "kept");
}

/// `cwd` runs the child in the named directory and expands `~`. Catches a
/// regression that would run in the parent directory or fail to expand the
/// home shorthand.
#[test]
fn cwd_sets_the_working_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let expected = dir
        .path()
        .canonicalize()
        .expect("canonical temp dir")
        .to_string_lossy()
        .into_owned();

    let lua = lua();

    let printed: String = lua
        .load(format!(
            r#"return d.system({{ "pwd" }}, {{ cwd = "{}" }}).stdout"#,
            dir.path().display()
        ))
        .eval()
        .expect("run in the temp dir");
    assert_eq!(trimmed(&printed), expected);

    if let Some(home) = dirs::home_dir() {
        let printed: String = lua
            .load(r#"return d.system({ "pwd" }, { cwd = "~" }).stdout"#)
            .eval()
            .expect("run in the home directory");

        assert_eq!(
            trimmed(&printed),
            home.canonicalize().unwrap_or(home).to_string_lossy()
        );
    }

    let missing: mlua::Result<Table> = lua
        .load(
            r#"return d.system({ "pwd" }, { cwd = "/non_existent_datamile_dir_test" })"#,
        )
        .eval();
    assert!(missing.is_err(), "a missing cwd must fail to spawn");
}

/// The child working directory defaults to the execution working directory,
/// and a relative or blank `cwd` follows the same base.
///
/// This catches a child that inherits the process directory after a host set
/// another execution working directory.
#[test]
fn cwd_defaults_to_the_execution_working_directory() {
    let dir = tempfile::tempdir().expect("temp dir");
    let work = dir.path().canonicalize().expect("canonical temp dir");
    std::fs::create_dir(work.join("sub")).expect("create sub dir");

    let lua = lua();
    crate::set_working_dir(&lua, &work).expect("set working dir");

    let cases = [
        (r#"return d.system({ "pwd" }).stdout"#, path_string(&work)),
        (
            r#"return d.system({ "pwd" }, { cwd = "sub" }).stdout"#,
            path_string(&work.join("sub")),
        ),
        (
            r#"return d.system({ "pwd" }, { cwd = "sub/.." }).stdout"#,
            path_string(&work),
        ),
        (
            r#"return d.system({ "pwd" }, { cwd = "" }).stdout"#,
            path_string(&work),
        ),
    ];

    for (code, expected) in cases {
        let printed: String = lua.load(code).eval().expect("run pwd");
        assert_eq!(trimmed(&printed), expected, "{code}");
    }

    let missing: mlua::Result<Table> = lua
        .load(r#"return d.system({ "pwd" }, { cwd = "missing" })"#)
        .eval();
    assert!(missing.is_err(), "a missing relative cwd must fail");
}

/// A timeout kills the child, marks the result and returns without waiting for
/// the child. Catches a regression that would block for the full child
/// lifetime or report `ok = true` after a kill.
#[test]
fn a_timeout_kills_the_child() {
    let lua = lua();

    let start = Instant::now();
    let result: Table = lua
        .load(r#"return d.system({ "sleep", "1" }, { timeout = 20 })"#)
        .eval()
        .expect("run with a timeout");
    let elapsed = start.elapsed();

    assert!(!result.get::<bool>("ok").expect("ok"));
    assert!(result.get::<Option<i32>>("code").expect("code").is_none());
    assert_eq!(result.get::<i32>("signal").expect("signal"), 9);
    assert!(
        result
            .get::<String>("stderr")
            .expect("stderr")
            .contains("Process timed out")
    );
    assert!(
        elapsed < Duration::from_secs(1),
        "a 20ms timeout must not wait for the 1s child: {elapsed:?}"
    );
}

fn system_child_ids(opts: &str) -> (i64, i64) {
    let lua = lua();

    let code = format!(
        r#"
        local result = d.system(
            {{
                "sh", "-c",
                "read -r pid comm state ppid pgrp rest < /proc/$$/stat; echo $$ $pgrp",
            }},
            {opts}
        )
        if not result.ok then error(result.stderr) end
        return result.stdout
        "#
    );

    let printed: String = lua.load(code).eval().expect("read the child process ids");

    let mut parts = printed.split_whitespace();
    let pid: i64 = parts
        .next()
        .expect("child pid")
        .parse()
        .expect("parse child pid");
    let pgrp: i64 = parts
        .next()
        .expect("child process group")
        .parse()
        .expect("parse child process group id");
    (pid, pgrp)
}

/// A synchronous child without `timeout` stays in the caller's process
/// group. Catches a regression that would make terminal actions run in a
/// background group and stop on a terminal read.
#[test]
fn a_sync_child_without_timeout_keeps_the_caller_process_group() {
    let (_, child_pgrp) = system_child_ids("{}");
    // SAFETY: `getpgrp` has no preconditions and reads only the process group id.
    let caller_pgrp = i64::from(unsafe { libc::getpgrp() });
    assert_eq!(child_pgrp, caller_pgrp);
}

/// A synchronous child with `timeout` starts in its own process group.
/// Catches a regression that would lose the group before a timeout can kill
/// descendants.
#[test]
fn a_sync_child_with_timeout_starts_its_own_process_group() {
    let (child_pid, child_pgrp) = system_child_ids("{ timeout = 5000 }");
    assert_eq!(child_pgrp, child_pid);
}

/// A timeout kills background children in the same process group.
/// This catches a timeout that returns only after a background child exits.
#[test]
fn a_timeout_kills_the_whole_process_group() {
    let lua = lua();

    let start = Instant::now();
    let result: Table = lua
        .load(r#"return d.system({ "sh", "-c", "sleep 2 & sleep 2" }, { timeout = 50 })"#)
        .eval()
        .expect("run with a timeout");
    let elapsed = start.elapsed();

    assert!(!result.get::<bool>("ok").expect("ok"));
    assert!(
        elapsed < Duration::from_secs(1),
        "the timeout must not wait for a background child: {elapsed:?}"
    );
}

/// A child killed by a signal reports `code = nil` and the signal number.
/// Catches a regression that would report `code = 0` or drop the signal.
#[test]
fn a_signalled_child_reports_the_signal() {
    let lua = lua();

    let result: Table = lua
        .load(r#"return d.system({ "sh", "-c", "kill -9 $$" })"#)
        .eval()
        .expect("kill the child");

    assert!(result.get::<Option<i32>>("code").expect("code").is_none());
    assert_eq!(result.get::<i32>("signal").expect("signal"), 9);
    assert!(!result.get::<bool>("ok").expect("ok"));
}

/// `detach` returns a pid at once and leaves the child running. Catches a
/// regression that would wait for the child or return no pid.
#[test]
fn detach_returns_a_pid() {
    let lua = lua();

    let result: Table = lua
        .load(r#"return d.system({ "sleep", "0.01" }, { detach = true })"#)
        .eval()
        .expect("detach the child");

    assert!(result.get::<u32>("pid").expect("pid") > 0);
    assert!(result.get::<bool>("ok").expect("ok"));
}

/// Detach refuses output pipes and a timeout.
/// This catches options that would leave a pipe with no reader or a timeout
/// that nobody enforces.
#[test]
fn detach_rejects_pipe_output_and_timeout() {
    let lua = lua();

    for code in [
        r#"return d.system({ "sleep", "0.01" }, { detach = true, stdout = "pipe" })"#,
        r#"return d.system({ "sleep", "0.01" }, { detach = true, stderr = "pipe" })"#,
        r#"return d.system({ "sleep", "0.01" }, { detach = true, stdio = "pipe" })"#,
        r#"return d.system({ "sleep", "0.01" }, { detach = true, timeout = 100 })"#,
    ] {
        assert!(lua.load(code).eval::<Table>().is_err(), "{code} must fail");
    }
}

/// A detached child still receives and closes its stdin. Catches a regression
/// that would leave the pipe open, so the child waits for input forever.
#[test]
fn detach_writes_and_closes_stdin() {
    let dir = tempfile::tempdir().expect("temp dir");
    let output = dir.path().join("detached.txt");
    let payload = "detached stdin payload";

    let lua = lua();
    let pid: u32 = lua
        .load(format!(
            r#"return d.system({{ "sh", "-c", "cat > '{}'" }}, {{ stdin = "{payload}", detach = true }}).pid"#,
            output.display()
        ))
        .eval()
        .expect("detach with stdin");
    assert!(pid > 0);

    let start = Instant::now();
    let mut written = false;
    while start.elapsed() < Duration::from_millis(1500) {
        if std::fs::read_to_string(&output).is_ok_and(|text| text == payload) {
            written = true;
            break;
        }

        std::thread::sleep(Duration::from_millis(20));
    }

    assert!(written, "the detached child never received its stdin");
}

/// A bad command, an unknown option or a contradictory option fails loudly.
/// Catches a regression that would ignore a typo and run the wrong command.
#[test]
fn invalid_arguments_fail_loudly() {
    let lua = lua();

    for code in [
        "return d.system('')",
        "return d.system('   ')",
        "return d.system({})",
        "return d.system(12345)",
        "return d.system({ { 'nested' } })",
        "return d.system({ 'non_existent_binary_name_datamile_test' })",
        "return d.system({ 'true' }, { tiemout = 10 })",
        "return d.system({ 'true' }, { stdin = 42 })",
        "return d.system({ 'true' }, { stdio = 'loud' })",
        "return d.system({ 'true' }, 'opts')",
    ] {
        assert!(lua.load(code).eval::<Table>().is_err(), "{code} must fail");
    }
}

/// Many rapid calls each return their own result. Catches a regression where a
/// shared channel or stream leaks between calls.
#[test]
fn rapid_calls_stay_reliable() {
    let lua = lua();

    let sum: u32 = lua
        .load(
            r#"
            local total = 0
            for i = 1, 20 do
                local result = d.system({ "echo", tostring(i) })
                if result.ok then
                    total = total + tonumber(result.stdout:match("^%s*(.-)%s*$"))
                end
            end
            return total
            "#,
        )
        .eval()
        .expect("run the loop");

    assert_eq!(sum, 210);
}
