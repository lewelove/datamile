# Command line

Owns: the CLI commands, flags, output, exit codes, logging, configuration selection for offline commands, and command use of the local control socket.
Code homes: crates/datamile

The `datamile` binary is the operator entry point. It runs the daemon,
compiles Entity roots to stdout, triggers update passes, launches an
interface, and runs Actions and Lua chunks.

## Global options

Every subcommand accepts these options before or after the subcommand:

| Option | Effect |
| --- | --- |
| `-v`, `--verbose` | Debug logging. |
| `--silent` | No log output. |

Logging goes to stderr. `--silent` turns logging off, `-v` sets debug, and
the default is info. `--silent` wins over `-v`.

## Configuration selection

`server`, `compile`, `interface`, and `update` accept `--config <DIR>`.
`server`, `compile`, and `interface` resolve `--config <DIR>` when given,
otherwise `~/.config/datamile`; see `config/config.md`.

`x` and `eval` accept no configuration option. They use the daemon's
committed configuration path from their control session (`wire/control.md`).
Both commands load configuration with a configuration-only load.

`update` uses `--config` while a daemon runs only to check an explicitly
selected configuration against the daemon's committed configuration path.
Without the flag it uses the daemon configuration. Without a daemon it
resolves and loads the selected or default configuration as an offline
command.

## Exit codes and errors

- A failing command prints `Error: <error chain>` to stderr and exits 1.
- A panic while a lock guard is alive writes its source location and panic
  message to stderr, then writes a fatal lock report that names the lock, and
  exits 1. `--silent` does not suppress those reports.
- A logger initialization failure prints `Error: <message>` to stderr and
  exits 1.
- An Action or Lua run error from `x` or `eval` prints
  `error: <error chain>` to stderr and exits 1.
- A bad command line exits with the argument parser's own error code and
  message.
- Successful `compile`, `interface`, `server`, `update`, `eval`, and `x`
  exit 0.

## Daemon connection

Commands that require daemon state (`x` and `eval`) connect to the local
control socket at `$HOME/.local/state/datamile/control.sock`
(`wire/control.md`). A failed connection fails
`datamile daemon is not running; start it with 'datamile server'`.

An `x` or `eval` session uses the control session and configuration digest
rules in `wire/control.md`. A mismatch fails naming `config_path` before
configuration evaluation or any Lua code runs; on a match the command loads
configuration with a configuration-only load from `config_path`
(`config/config.md`).

`update` has its own connection rule below.

## `datamile server`

```
datamile server [--config <DIR>]
```

Runs the daemon. It acquires the instance lock, resolves and loads the
selected configuration, and starts the server described in `wire/system.md`.
A busy instance lock prints the busy error and exits 1. The command exits 0
when the server ends gracefully and 1 on a fatal lock panic.

## `datamile compile`

```
datamile compile [--config <DIR>] <PATH> [--type <MEDIA_TYPE>] [-j|--jobs <N>] [-0] [--pretty]
```

Compiles the Entity roots selected by `<PATH>` and writes the Lock JSON to
stdout. It writes no Lock file and no state entry; a preview compile still
renders images, so a cached image master may be written.

- `--type` keeps only roots of that Media type.
- `--jobs` overrides `compiler.jobs` for this run; the value validates like
  the config value.
- `-0` ends each Lock with a NUL byte instead of a newline.
- `--pretty` prints the pretty Lock text; without it the output is compact
  JSON.
- `<PATH>` is expanded for `~` and canonicalized when it exists.

A root is selected when it equals `<PATH>`, sits below `<PATH>`, or sits
above `<PATH>`. No matching root fails `no media root matches <path>`.

The command loads configuration, validates the media schema, and runs
discovery (`config/config.md`, `library/discovery.md`). Output follows
discovery order. The worker count is `--jobs`, else `compiler.jobs`, else
available parallelism, capped at the root count with a minimum of one. One
worker renders serially on the VM that loaded the configuration; more
workers open one configuration-only VM per worker on demand and pull roots
from a shared cursor. A broken stdout pipe ends the command successfully. A
compile failure stops the output and exits 1.

`compile` takes no instance lock and needs no daemon. It runs its blocking
load and compile work on the blocking pool.

## `datamile update`

```
datamile update [--config <DIR>] [--force] [-j|--jobs <N>]
```

Runs an update pass over every discovered root. An explicit `--jobs`
overrides `compiler.jobs` for the pass. An omitted `--jobs` uses
`compiler.jobs`, else the available parallelism. A bad value fails with the
job error defined in `config/config.md` and `engine/runtime.md`. In an offline
pass, `--jobs` validates before the lock. A forced pass compiles every root.
Without `--force`, the pass checks each root against its state entry and
compiles only dirty roots.

- When the control socket connection succeeds, the command sends one `update`
  request on a control connection without a session. The request carries the
  CLI version; the daemon refuses a version mismatch and a reload error the
  same way as `open_session` (`wire/control.md`). An explicit `--config`
  resolves its configuration path (`config/config.md`), sends it in
  `config_path`, and the daemon fails naming both paths when it differs from
  its committed configuration path. Without the flag, the daemon uses its
  committed configuration. The command reads the NDJSON Update event stream
  from the socket and decodes each line with the shared `UpdateEvent` type
  (`engine/update.md`). A line that is not a valid error object from
  `wire/control.md` or a valid Update event fails the command. The command
  reads no line after `finished`. It calls `log_event` for each event.
- A daemon error object `{"ok": false, "error": "<error>"}` prints
  `Error: <error>` and exits 1. It starts no event stream and gets no
  missing-`finished` error.
- When connecting to the control socket fails and the instance lock is free,
  the command takes the lock, loads the selected configuration and discovery,
  and runs the pass in its own process.
- When the instance lock is held and connecting to the control socket fails,
  the command fails naming the instance lock and the control socket. The
  holder is another CLI, a starting daemon, or a hung daemon.

A stream that ends without `finished` fails
`The update stream ended without a Finished event`.

The offline CLI and the online CLI call the same `log_event` function
(`engine/update.md`). The daemon calls that function for the same events, so
each event has the same text and level in the CLI and daemon logs. Each
process logger filter decides which lines appear. Offline and online CLI use
the same CLI filter, so their output matches. Each event writes one `Display`
line through the logger to stderr at its event level. `-v` adds `Unchanged`
lines. `--silent` turns off all logging, including event lines. The command
writes no stdout for update. It runs to `finished` even when a log write
fails. The command exits 0 when the pass reports no failure and 1 otherwise.

## `datamile interface`

```
datamile interface [--config <DIR>] [NAME]
```

Calls a declared interface. `NAME` defaults to `default`. Every `-` in
`NAME` becomes `_` before lookup. An undeclared name fails `Interface
'<name>' is not declared in configuration.`

It loads the selected configuration only, builds the interface context,
calls the interface `run` function, and discards the return value. The
interface program contract and the context fields are in
`clients/interfaces.md`. The command runs its configuration load and
interface call on the blocking pool. There is no daemon requirement and no
instance lock. Exit code is 0 on success.

## `datamile x`

```
datamile x <NAME> [-t|--target <LOCATOR> <ID>]... [-l|--lock <FILE> [<LOCATOR>]]... [-- <OPTION>...]
```

Runs a configured Action from the command line. `NAME` has every `-`
replaced by `_` before lookup. The command uses no configuration option; its
configuration is the daemon's committed configuration.

### Targets

Targets come from the flags, in written order. `-t` and `-l` targets keep
their argv position relative to each other, duplicates included:

- `-t <LOCATOR> <ID>`: `LOCATOR` is a lock-rooted locator. The first
  segment is the Media type, the rest are steps. Empty steps mean the
  whole Entity.
- `-l <FILE> [<LOCATOR>]`: `FILE` is a Lock file; the Media type comes
  from the envelope and the id from the Lock. A locator, when given, must
  name the same Media type, else `locator names media type '<x>', but the
  lock is '<y>'`. `~` expands and the path must be one Lock; a read failure
  reports `cannot read lock '<file>'`, a parse failure `cannot parse lock
  '<file>'`.
- A target built from a flag with no Entity steps omits the `steps` field in
  the request. A locator with steps sends them as the `steps` list; empty
  steps omit `steps`.
- With neither flag, the command looks in the current directory for files
  whose name ends `.lock.json`:
  - none: the target list is empty and the Action still runs;
  - one: that Lock is the only target, with no steps;
  - several: the command fails `ambiguous locks in '<cwd>' (<names>); pass
    -t/--target <LOCATOR> <ID> or -l/--lock <FILE>`.

### Run

1. The command connects to the control socket and opens a session with the
   daemon (`wire/control.md`). It checks the returned `config_digest` against
   the configuration directory, then loads configuration with a
   configuration-only load from the returned `config_path`
   (`config/config.md`).
2. The command reads the target flags and local Lock files, then sends
   `resolve_targets` with the Action name and targets. The daemon answers
   the resolved Locks and target coordinates; the shapes and error rules
   are in `config/actions.md`.
3. The command runs the Action once in its own Lua VM with the returned
   Locks, targets, the `--` options, and `isatty` set from whether stdin is
   a terminal. Every `d.mpd` call goes to the daemon MPD service through the
   session (`playback/playback.md`). The Action keeps the caller's terminal
   and working directory. The VM execution working directory is the CLI
   process working directory, so a relative `d.fs` path reads from the
   caller directory.
4. An Action error prints `error: <error chain>` and exits 1. Success exits
   0. Closing the connection ends the session.

## `datamile eval`

```
datamile eval <CODE>
```

Runs one Lua chunk from the command line. The command uses no configuration
option; its configuration is the daemon's committed configuration.

1. The command connects to the control socket and opens a session with the
   daemon (`wire/control.md`). It checks the returned `config_digest` against
   the configuration directory, then loads configuration with a
   configuration-only load from the returned `config_path`
   (`config/config.md`).
2. The command installs the daemon MPD host for `d.mpd` on the loaded
   configuration VM. Every `d.mpd` call goes to the daemon MPD service
   through the session (`playback/playback.md`). `d.fs`, `d.system`, the
   working directory, and the environment are local to the CLI process.
3. The command runs `CODE` in that configuration VM after global promotion.
   The loaded declarations, `init.lua` globals, and `<dir>/?.lua` on
   `package.path` are visible. It compiles `CODE` verbatim as a Lua statement
   chunk and runs it once. No `return` is prepended. Before `CODE` runs, the
   VM execution working directory is the CLI process working directory, so
   `d.fs.read_audio("01.flac")` reads from the directory that ran the
   command.
4. The command itself prints nothing. `print()` writes to stdout. A
   `d.system` child writes where its `stdio` option sends it. Return values are
   discarded. Values are not converted to JSON or strings.
5. A syntax or runtime error prints `error: <error chain>` to stderr and
   exits 1. Success exits 0. Closing the connection ends the session.

Examples:

```sh
datamile eval 'd.mpd.resume()'

datamile eval 'print(d.mpd.session().state)'
# playing

datamile eval 'print(d.json.encode(d.mpd.session()))'
# {"consume":false,"crossfade":0.0,...}

datamile eval '
  local session = d.mpd.session()
  print(session.state, #session.items)
'
# playing	3

datamile eval 'return 1'
# no output, exit 0

datamile eval '1 + 2'
# error: ... syntax error ..., exit 1
```

## Boundaries

- `config/config.md` owns configuration keys, defaults, and path
  resolution.
- `library/discovery.md` owns the Entity roots that `compile` selects.
- `wire/system.md` owns the instance lock, the server it guards, the system
  HTTP routes, and the update event stream.
- `wire/control.md` owns the control socket, the configuration session
  lease, the configuration digest, and the control RPC methods.
- `config/actions.md` owns Action targets, `/api/x`, target resolution, and
  the context the Action sees.
- `playback/playback.md` owns `d.mpd` and the session object.
- `clients/interfaces.md` owns the interface declaration, context, and
  program contract.
- `engine/update.md` owns the Update pass, its scope, and Update logging.
