# Command line

Owns: the CLI commands, flags, output, exit codes, logging, config path resolution, and the daemon identity check.
Code homes: crates/datamile

The `datamile` binary is the operator entry point. It runs the daemon,
compiles Entity roots to stdout, triggers update passes, launches an
interface, and invokes Actions.

## Global options

Every subcommand accepts these options before or after the subcommand:

| Option | Effect |
| --- | --- |
| `--config <DIR>` | Configuration directory. |
| `-v`, `--verbose` | Debug logging. |
| `--silent` | No log output. |

The configuration directory resolves in the order `--config`,
`DATAMILE_CONFIG_PATH`, `~/.config/datamile`; see `config/config.md`. This
resolution runs for every subcommand before dispatch. An unresolvable or
malformed directory fails the command.

Logging goes to stderr. `--silent` turns logging off, `-v` sets debug, and
the default is info. `RUST_LOG`, when parseable, sets the default level
instead. `--silent` wins over `-v`.

## Exit codes and errors

- A failing command prints `Error: <error chain>` to stderr and exits 1.
- A bad command line exits with the argument parser's own error code and
  message.
- `compile`, `interface`, `server`, and a successful `update` exit 0.
- `x` and `update` return their own status as below.

## `datamile server`

Runs the daemon. It takes no arguments. It acquires the instance lock,
then starts the server described in `wire/system.md`. A busy instance lock
prints the busy error and exits 1. The command exits when the server ends
gracefully.

## `datamile compile`

```
datamile compile <PATH> [--type <MEDIA_TYPE>] [-j|--jobs <N>] [-0] [--pretty]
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

`compile` takes no instance lock and needs no daemon.

## `datamile update`

```
datamile update [PATH] [--type <MEDIA_TYPE>] [--force] [-j|--jobs <N>]
```

Runs an update pass. `--jobs` validates first. `PATH` is expanded and
canonicalized when present.

- `--type` narrows the pass to roots of that Media type.
- `PATH` with `--type` names one Entity root. `--type` alone selects every
  root of that Media type.
- `PATH` alone can select roots of several Media types. One Entity directory
  can hold Locks of two Media types, and a path inside a root selects the
  root above it.
- An undeclared Media type fails the command with or without the daemon, and
  names the Media type.
- When the instance lock is free, the command takes it, loads the
  configuration and discovery, and runs the pass in its own process.
- When the daemon holds the lock, the command loads the configuration
  only, checks the daemon identity, and posts the request to
  `POST /api/update`. It reads the NDJSON event stream and prints each
  event.

A path scope that matches no root and has no removals fails `no root
entity matches the given path`. A stream that ends without `finished`
fails `The update stream ended without a Finished event`.

Event lines print one per event; silent mode prints none. The command
exits 0 when the pass reports no failure and 1 otherwise.

## `datamile interface`

```
datamile interface [NAME]
```

Calls a declared interface. `NAME` defaults to `default`. Every `-` in
`NAME` becomes `_` before lookup. An undeclared name fails `Interface
'<name>' is not declared in configuration.`

It loads the configuration only, builds the interface context, calls the
interface `run` function, and discards the return value. The interface
program contract and the context fields are in `clients/interfaces.md`.
There is no daemon requirement and no instance lock. Exit code is 0 on
success.

## `datamile x`

```
datamile x <NAME> [-t|--target <LOCATOR> <ID>]... [-l|--lock <FILE> [<LOCATOR>]]... [-- <OPTION>...]
```

Runs a configured Action from the command line. `NAME` has every `-`
replaced by `_` before lookup.

### Daemon prerequisite

`x` resolves targets through the running daemon, so it requires one:

1. The instance lock must have a holder. With no holder the command fails
   `datamile daemon is not running; start it with 'datamile server'`.
2. The command calls `GET /api/identity` with a 500 ms timeout and checks
   the answer:
   - the configuration path equals the local configuration path,
   - the version string equals the CLI version,
   - `reload_error` is null.

A failed or timed-out identity read fails `The instance lock is held but
<url> did not identify itself. The holder is another CLI, a starting
daemon, or a hung daemon.` A mismatch fails naming the differing field.

### Targets

Targets come from the flags, in written order. `-t` and `-l` targets keep
their argv position relative to each other, duplicates included:

- `-t <LOCATOR> <ID>`: `LOCATOR` is a lock-rooted locator. The first
  segment is the Media type, the rest are steps. Empty steps mean the
  whole Entity.
- `-l <FILE> [<LOCATOR>]`: `FILE` is a Lock file; the Media type comes
  from the envelope and the id from the Lock. A locator, when given, must
  name the same Media type, else `locator names media type '<x>', but the
  lock is '<y>'`. Empty steps mean the whole Entity. `~` expands and the
  path must be one Lock; a read failure reports `cannot read lock '<file>'`,
  a parse failure `cannot parse lock '<file>'`.
- With neither flag, the command looks in the current directory for files
  whose name ends `.lock.json`:
  - none: the target list is empty and the Action still runs;
  - one: that Lock is the only target, with no steps;
  - several: the command fails `ambiguous locks in '<cwd>' (<names>); pass
    -t/--target <LOCATOR> <ID> or -l/--lock <FILE>`.

### Run

The command first requests resolution with `execute: false`:

```json
{ "name": "<NAME>", "targets": [...], "options": ["..."], "execute": false }
```

The server answers the resolved locks and targets. The command then runs
the Action in its own VM with the returned Locks, the targets, the
`--` options, and `isatty` set from whether stdin is a terminal. An Action
error prints `error: <error chain>` and exits 1. Success exits 0.

The request and response shapes are in `config/actions.md`.

## Boundaries

- `config/config.md` owns configuration keys, defaults, and path
  resolution.
- `library/discovery.md` owns the Entity roots that `compile` selects.
- `wire/system.md` owns the instance lock, the server it guards, and the
  system routes this CLI calls.
- `config/actions.md` owns Action targets, `/api/x`, and the context the
  Action sees.
- `clients/interfaces.md` owns the interface declaration, context, and
  program contract.
- `engine/update.md` owns update scope and pass behavior.
