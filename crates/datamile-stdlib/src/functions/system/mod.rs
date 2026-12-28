#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::io::{IsTerminal, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use mlua::{Lua, Table, Value};

/// Reads one output stream of the child.
type ReaderHandle = JoinHandle<std::io::Result<Vec<u8>>>;

/// Writes the child's standard input.
type WriterHandle = JoinHandle<std::io::Result<()>>;

/// Error text when the waiter thread disappears without a status.
const WAITER_STOPPED: &str = "the child waiter stopped";

const STDIN_FD: i32 = 0;
const STDOUT_FD: i32 = 1;
const STDERR_FD: i32 = 2;

/// The only keys `opts` accepts. A typo is an error, never a silently ignored
/// option.
const OPTS_KEYS: [&str; 10] = [
    "cwd",
    "env",
    "clear_env",
    "stdin",
    "stdin_mode",
    "stdio",
    "stdout",
    "stderr",
    "timeout",
    "detach",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum EnvMode {
    Inherit,
    Clear,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum StdioMode {
    Pipe,
    Inherit,
    Null,
}

impl StdioMode {
    fn to_stdio(self) -> Stdio {
        match self {
            Self::Pipe => Stdio::piped(),
            Self::Inherit => Stdio::inherit(),
            Self::Null => Stdio::null(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExecutionMode {
    Sync,
    Detach,
}

struct SystemOpts {
    cwd: PathBuf,
    env: Option<HashMap<String, String>>,
    clear_env: EnvMode,
    stdin: Option<String>,
    stdin_mode: StdioMode,
    stdout: StdioMode,
    stderr: StdioMode,
    timeout: Option<u64>,
    mode: ExecutionMode,
}

pub(crate) fn register(lua: &Lua, datamile: &Table) -> mlua::Result<()> {
    let system = lua.create_table()?;

    system.set(
        "isatty",
        lua.create_function(|_, fd: Option<i32>| is_terminal_fd(fd.unwrap_or(STDIN_FD)))?,
    )?;

    let metatable = lua.create_table()?;
    metatable.set(
        "__call",
        lua.create_function(|lua: &Lua, (_, args): (Value, (Value, Option<Table>))| {
            lua_system(lua, args)
        })?,
    )?;
    system.set_metatable(Some(metatable))?;

    datamile.set("system", system)
}

/// Answers whether a standard descriptor is a terminal.
///
/// Any other descriptor is an error: the library cannot know whether it points
/// at a terminal, and `false` would be a guess.
fn is_terminal_fd(fd: i32) -> mlua::Result<bool> {
    match fd {
        STDIN_FD => Ok(std::io::stdin().is_terminal()),
        STDOUT_FD => Ok(std::io::stdout().is_terminal()),
        STDERR_FD => Ok(std::io::stderr().is_terminal()),
        other => Err(mlua::Error::runtime(format!(
            "isatty: unsupported descriptor {other}"
        ))),
    }
}

fn lua_system(lua: &Lua, (cmd, opts): (Value, Option<Table>)) -> mlua::Result<Value> {
    let args = parse_cmd(cmd)?;
    let opts = parse_opts(lua, opts)?;
    let command = build_command(&args, &opts);

    if opts.mode == ExecutionMode::Detach {
        return spawn_detached(command, &opts, lua);
    }

    execute_sync(command, opts, lua)
}

/// Rejects any key `opts` does not define.
fn validate_keys(tbl: &Table) -> mlua::Result<()> {
    for pair in tbl.pairs::<Value, Value>() {
        let (key, _) = pair?;
        let Value::String(name) = key else {
            return Err(mlua::Error::runtime("opts: keys must be strings"));
        };

        let name = name.to_str()?;
        let name: &str = &name;

        if !OPTS_KEYS.contains(&name) {
            return Err(mlua::Error::runtime(format!("opts: unknown key {name:?}")));
        }
    }

    Ok(())
}

fn parse_stdio_value(
    value: Option<&Value>,
    default: StdioMode,
) -> mlua::Result<StdioMode> {
    let Some(value) = value else {
        return Ok(default);
    };

    match value {
        Value::Nil => Ok(default),
        Value::Boolean(true) => Ok(StdioMode::Pipe),
        Value::Boolean(false) => Ok(StdioMode::Null),
        Value::String(text) => parse_stdio_name(&text.to_str()?),
        other => Err(mlua::Error::runtime(format!(
            "stdio: expected string or boolean, got {}",
            other.type_name()
        ))),
    }
}

fn parse_stdio_name(name: &str) -> mlua::Result<StdioMode> {
    match name {
        "pipe" => Ok(StdioMode::Pipe),
        "inherit" => Ok(StdioMode::Inherit),
        "null" => Ok(StdioMode::Null),
        other => Err(mlua::Error::runtime(format!(
            "stdio: unknown mode {other:?}, expected 'pipe', 'inherit' or 'null'"
        ))),
    }
}

/// Reads `stdin` and `stdin_mode`.
///
/// Data forces `Pipe` unless the caller named a mode, and data with a mode
/// that cannot carry it is an error instead of a silent drop.
fn parse_stdin_option(
    tbl: &Table,
    default_mode: StdioMode,
) -> mlua::Result<(Option<String>, StdioMode)> {
    let explicit_mode = tbl.get::<Option<Value>>("stdin_mode")?;
    let mut stdin_mode = parse_stdio_value(explicit_mode.as_ref(), default_mode)?;

    let Some(value) = tbl.get::<Option<Value>>("stdin")? else {
        return Ok((None, stdin_mode));
    };

    let input = match value {
        Value::String(text) => text.to_str()?.to_string(),
        Value::Table(lines) => {
            let mut parts = Vec::new();
            for line in lines.sequence_values::<String>() {
                parts.push(line?);
            }

            parts.join("\n")
        }
        Value::Boolean(flag) => {
            if explicit_mode.is_some() {
                return Err(mlua::Error::runtime(
                    "stdin: do not combine a boolean with stdin_mode",
                ));
            }

            stdin_mode = if flag {
                StdioMode::Pipe
            } else {
                StdioMode::Null
            };

            return Ok((None, stdin_mode));
        }
        other => {
            return Err(mlua::Error::runtime(format!(
                "stdin: expected string, table or boolean, got {}",
                other.type_name()
            )));
        }
    };

    if explicit_mode.is_none() {
        stdin_mode = StdioMode::Pipe;
    } else if stdin_mode != StdioMode::Pipe {
        return Err(mlua::Error::runtime(
            "stdin: data needs stdin_mode = 'pipe'",
        ));
    }

    Ok((Some(input), stdin_mode))
}

fn parse_opts(lua: &Lua, opts: Option<Table>) -> mlua::Result<SystemOpts> {
    let Some(tbl) = opts else {
        return Ok(SystemOpts {
            cwd: crate::working_dir(lua)?,
            env: None,
            clear_env: EnvMode::Inherit,
            stdin: None,
            stdin_mode: StdioMode::Null,
            stdout: StdioMode::Pipe,
            stderr: StdioMode::Pipe,
            timeout: None,
            mode: ExecutionMode::Sync,
        });
    };

    validate_keys(&tbl)?;

    let detach = tbl.get::<Option<bool>>("detach")?.unwrap_or(false);
    let clear_env = if tbl.get::<Option<bool>>("clear_env")?.unwrap_or(false) {
        EnvMode::Clear
    } else {
        EnvMode::Inherit
    };

    let fallback_stdio = if detach {
        StdioMode::Null
    } else {
        StdioMode::Pipe
    };

    let global = tbl.get::<Option<Value>>("stdio")?;
    let global_stdio = parse_stdio_value(global.as_ref(), fallback_stdio)?;
    let stdout =
        parse_stdio_value(tbl.get::<Option<Value>>("stdout")?.as_ref(), global_stdio)?;
    let stderr =
        parse_stdio_value(tbl.get::<Option<Value>>("stderr")?.as_ref(), global_stdio)?;

    let default_stdin = if global.is_some() {
        global_stdio
    } else {
        StdioMode::Null
    };
    let (stdin, stdin_mode) = parse_stdin_option(&tbl, default_stdin)?;
    let timeout: Option<u64> = tbl.get("timeout")?;

    if detach && (stdout == StdioMode::Pipe || stderr == StdioMode::Pipe) {
        return Err(mlua::Error::runtime(
            "detach: stdout and stderr cannot use pipe",
        ));
    }
    if detach && timeout.is_some() {
        return Err(mlua::Error::runtime("detach: timeout is not supported"));
    }

    let cwd = resolve_child_cwd(lua, tbl.get::<Option<String>>("cwd")?)?;

    Ok(SystemOpts {
        cwd,
        env: tbl.get("env")?,
        clear_env,
        stdin,
        stdin_mode,
        stdout,
        stderr,
        timeout,
        mode: if detach {
            ExecutionMode::Detach
        } else {
            ExecutionMode::Sync
        },
    })
}

/// Resolves the child working directory. An absent or blank `cwd` uses the VM
/// execution working directory.
fn resolve_child_cwd(lua: &Lua, raw: Option<String>) -> mlua::Result<PathBuf> {
    let Some(raw) = raw else {
        return crate::working_dir(lua);
    };

    crate::resolve_argument_or_base(lua, Path::new(&raw))
}

fn parse_cmd(value: Value) -> mlua::Result<Vec<String>> {
    match value {
        Value::Table(tbl) => {
            let mut args = Vec::new();
            for item in tbl.sequence_values::<String>() {
                args.push(item?);
            }

            if args.is_empty() || args[0].trim().is_empty() {
                return Err(mlua::Error::runtime("cmd table cannot be empty"));
            }

            Ok(args)
        }
        Value::String(text) => {
            let command = text.to_str()?.to_string();
            if command.trim().is_empty() {
                return Err(mlua::Error::runtime("cmd string cannot be empty"));
            }

            Ok(vec![String::from("sh"), String::from("-c"), command])
        }
        other => Err(mlua::Error::runtime(format!(
            "cmd: expected a table of strings or a string, got {}",
            other.type_name()
        ))),
    }
}

fn build_command(args: &[String], opts: &SystemOpts) -> Command {
    let mut command = Command::new(&args[0]);
    if args.len() > 1 {
        command.args(&args[1..]);
    }

    if opts.clear_env == EnvMode::Clear {
        command.env_clear();
    }

    if let Some(env) = &opts.env {
        for (key, value) in env {
            command.env(key, value);
        }
    }

    command.current_dir(&opts.cwd);

    command
}

/// Applies the three stream modes to one command.
fn apply_stdio(command: &mut Command, opts: &SystemOpts) {
    command.stdin(opts.stdin_mode.to_stdio());
    command.stdout(opts.stdout.to_stdio());
    command.stderr(opts.stderr.to_stdio());
}

/// Starts a child that outlives the call and returns its pid.
fn spawn_detached(
    mut command: Command,
    opts: &SystemOpts,
    lua: &Lua,
) -> mlua::Result<Value> {
    apply_stdio(&mut command, opts);
    command.process_group(0);

    let mut child = command.spawn().map_err(mlua::Error::external)?;
    let pid = child.id();

    if let Some(mut pipe) = child.stdin.take()
        && let Some(input) = &opts.stdin
    {
        let bytes = input.as_bytes().to_vec();
        thread::spawn(move || {
            // A detached child may exit before it reads stdin. The broken pipe
            // has no caller to report to, so the thread writes it to stderr.
            if let Err(error) = pipe.write_all(&bytes) {
                eprintln!("d.system: failed to write stdin to a detached child: {error}");
            }
        });
    }

    thread::spawn(move || {
        // Reap the child so it does not stay a zombie. The status of a
        // detached process has no caller, so a failure goes to stderr.
        if let Err(error) = child.wait() {
            eprintln!("d.system: failed to reap a detached child: {error}");
        }
    });

    let ret = lua.create_table()?;
    ret.set("pid", pid)?;
    ret.set("ok", true)?;

    Ok(Value::Table(ret))
}

/// Reads one output stream in its own thread, so a large stream cannot fill a
/// pipe and deadlock the child.
fn read_stream<R: Read + Send + 'static>(
    stream: Option<R>,
    mode: StdioMode,
) -> Option<ReaderHandle> {
    if mode != StdioMode::Pipe {
        return None;
    }

    stream.map(|mut reader| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            reader.read_to_end(&mut buffer)?;

            Ok(buffer)
        })
    })
}

/// Writes the child's stdin in its own thread, so a large input cannot block
/// the wait.
fn write_stream<W: Write + Send + 'static>(
    stream: Option<W>,
    input: Option<String>,
) -> Option<WriterHandle> {
    let mut pipe = stream?;
    let input = input?;

    Some(thread::spawn(move || pipe.write_all(input.as_bytes())))
}

/// Blocks until the child exits, without reaping it.
///
/// `WNOWAIT` leaves the child in a waitable state, so the pid stays owned by
/// the zombie. The timeout path can therefore signal the pid without risking a
/// recycled process. `Child::wait` reaps afterwards.
fn wait_without_reaping(pid: u32) -> std::io::Result<()> {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();

    loop {
        // SAFETY: `info` points at a writable `siginfo_t`, and the other
        // arguments are plain values.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        };

        if result == 0 {
            return Ok(());
        }

        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// Sends SIGKILL to the child's process group.
fn kill_group(pid: u32) -> std::io::Result<()> {
    // SAFETY: `kill` reads only the process group id and the signal number.
    let result = unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };

    if result == 0 {
        return Ok(());
    }

    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        // The group exited between the deadline and the signal; the waiter
        // reports the real status.
        return Ok(());
    }

    Err(err)
}

/// Waits for the waiter thread to report that the child exited.
fn wait_for_child_status(rx: &Receiver<std::io::Result<()>>) -> mlua::Result<()> {
    let result = rx
        .recv()
        .map_err(|_| mlua::Error::runtime(WAITER_STOPPED))?;

    result.map_err(mlua::Error::external)
}

/// Blocks until the child exits or the deadline passes, then reports whether
/// the deadline killed it.
///
/// This is a channel wait, not a `try_wait` poll loop: the thread sleeps until
/// the waiter sends or the timeout fires.
fn wait_for_exit(
    rx: &Receiver<std::io::Result<()>>,
    timeout: Option<Duration>,
    pid: u32,
) -> mlua::Result<bool> {
    let Some(timeout) = timeout else {
        wait_for_child_status(rx)?;

        return Ok(false);
    };

    match rx.recv_timeout(timeout) {
        Ok(result) => {
            result.map_err(mlua::Error::external)?;

            Ok(false)
        }
        Err(RecvTimeoutError::Timeout) => {
            kill_group(pid).map_err(mlua::Error::external)?;
            wait_for_child_status(rx)?;

            Ok(true)
        }
        Err(RecvTimeoutError::Disconnected) => Err(mlua::Error::runtime(WAITER_STOPPED)),
    }
}

fn execute_sync(
    mut command: Command,
    opts: SystemOpts,
    lua: &Lua,
) -> mlua::Result<Value> {
    apply_stdio(&mut command, &opts);
    // Only a timed child gets its own process group so the timeout can kill
    // its descendants. An untimed child stays in the caller group and keeps
    // the terminal foreground.
    if opts.timeout.is_some() {
        command.process_group(0);
    }

    let mut child = command.spawn().map_err(mlua::Error::external)?;
    let pid = child.id();

    let stdout_handle = read_stream(child.stdout.take(), opts.stdout);
    let stderr_handle = read_stream(child.stderr.take(), opts.stderr);
    let stdin_handle = write_stream(child.stdin.take(), opts.stdin);

    let (ready_tx, ready_rx) = mpsc::channel();
    thread::spawn(move || {
        let result = wait_without_reaping(pid);
        // A send error means the caller stopped waiting, so the result is
        // dropped on purpose.
        let _ = ready_tx.send(result);
    });

    let timeout = opts.timeout.map(Duration::from_millis);
    let outcome = wait_for_exit(&ready_rx, timeout, pid);

    // Reap the child even when the wait failed, so it cannot stay a zombie.
    let status = child.wait().map_err(mlua::Error::external)?;
    let timed_out = outcome?;

    if let Some(handle) = stdin_handle {
        let written = handle
            .join()
            .map_err(|_| mlua::Error::runtime("the stdin writer panicked"))?;

        // A child that exits before it reads everything closes the pipe; that
        // is expected. Any other write error is real.
        if let Err(err) = written
            && err.kind() != std::io::ErrorKind::BrokenPipe
        {
            return Err(mlua::Error::external(err));
        }
    }

    let stdout_bytes = join_reader(stdout_handle)?;
    let stderr_bytes = join_reader(stderr_handle)?;
    let waited = if timed_out { timeout } else { None };

    build_result_table(status, &stdout_bytes, &stderr_bytes, waited, lua)
}

fn join_reader(handle: Option<ReaderHandle>) -> mlua::Result<Vec<u8>> {
    let Some(handle) = handle else {
        return Ok(Vec::new());
    };

    let result = handle
        .join()
        .map_err(|_| mlua::Error::runtime("the output reader panicked"))?;

    result.map_err(mlua::Error::external)
}

/// Builds the result table, adding the timeout note to stderr when the deadline
/// killed the child.
fn build_result_table(
    status: ExitStatus,
    stdout: &[u8],
    stderr: &[u8],
    timed_out: Option<Duration>,
    lua: &Lua,
) -> mlua::Result<Value> {
    let ret = lua.create_table()?;

    ret.set("code", code_value(status))?;
    ret.set("signal", signal_value(status, timed_out))?;
    ret.set("stdout", String::from_utf8_lossy(stdout).into_owned())?;

    let stderr_text = String::from_utf8_lossy(stderr);
    if let Some(waited) = timed_out {
        ret.set(
            "stderr",
            format!(
                "Process timed out after {}ms\n{stderr_text}",
                waited.as_millis()
            ),
        )?;
    } else {
        ret.set("stderr", stderr_text.into_owned())?;
    }

    ret.set("ok", status.success() && timed_out.is_none())?;

    Ok(Value::Table(ret))
}

/// The exit code, or `nil` when the child died from a signal.
fn code_value(status: ExitStatus) -> Value {
    let Some(code) = status.code() else {
        return Value::Nil;
    };

    Value::Integer(i64::from(code))
}

/// The terminating signal, or `nil` for a normal exit. A timed-out child
/// reports SIGKILL when the platform reports no signal.
fn signal_value(status: ExitStatus, timed_out: Option<Duration>) -> Value {
    if let Some(signal) = status.signal() {
        return Value::Integer(i64::from(signal));
    }

    if timed_out.is_some() {
        return Value::Integer(i64::from(libc::SIGKILL));
    }

    Value::Nil
}
