# The `datamile` command line

The `datamile` binary. It finds a configuration, runs one subcommand, and exits
with a status.

```text
datamile [GLOBAL OPTIONS] <COMMAND>
```

| Command | Runs |
| --- | --- |
| `server` | The Daemon: HTTP, WebSocket, the Entity index, and the watcher. |
| `compile` | One root Entity's Lock, printed and not written. |
| `update` | One Update pass, here or through a running Daemon. |
| `x` | One Action against resolved targets. |
| `interface` | One declared client launcher. |

## Global options

| Option | Meaning |
| --- | --- |
| `--config <DIR>` | The configuration directory. |
| `-v`, `--verbose` | Raise the log filter to debug. |
| `--silent` | Turn logging off. |

All three options are global, so they can come before or after the subcommand.

`--help` and `--version` come from the argument parser.

### Logging

The command chooses the log filter after parsing:

| Flags | Filter |
| --- | --- |
| `--silent` | off |
| `-v` | debug |
| neither | info |

`-v` shows the `Unchanged` lines of an Update pass, which the info level hides.

`RUST_LOG` overrides the filter, so a shell variable can set the level without
a flag.

## The configuration directory

The command resolves the configuration directory once, in this order:

1. The `--config` directory.
2. The `DATAMILE_CONFIG_PATH` directory.
3. `~/.config/datamile`.

The directory must exist and hold `init.lua`. There is no working-directory
search, so running a command inside an unrelated tree never picks up an
unintended configuration.

An explicit directory that does not resolve is an error. The command never falls
back to another configuration.

`--config` is also the base for `require` and for a relative `storage` path.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | The command finished and every part of it succeeded. |
| `1` | The command failed, or one part of it failed. |
| `2` | The arguments did not parse. This is the parser's own code. |

A top-level failure prints `Error: <message>` to standard error. The message
keeps the full context chain, so the last line names the cause and the earlier
lines name the steps. A per-target failure of `x` prints `error: <message>`
instead.

A failed Update pass and a failed Action run exit `1`, even under `--silent`.
`--silent` hides the log lines, never the status.

## The instance lock

One Daemon per user. The lock lives at
`~/.local/state/datamile/instance.lock`, resolved from `$HOME` only, so cron,
systemd, SSH, and a desktop session all see one lock.

| Command | Takes the lock |
| --- | --- |
| `server` | yes, before it binds anything |
| `update` | yes when the lock is free, and keeps it for the pass |
| `x` | no, it asks the holder |
| `compile` | no |
| `interface` | no |

The lock is a kernel lock. Liveness is the lock itself. The pid written inside
the file exists only for the error message.

## Daemon or standalone

`update` is the one command that runs either way.

- A free lock means no Daemon. The command takes the lock and runs the pass in
  its own process.
- A held lock means a Daemon is live. The command asks it for the pass, and the
  Daemon answers with the same event stream a local pass prints.

`x` always needs a Daemon, because only the Daemon owns the Entity index.

Before either command talks to a Daemon, it compares the Daemon identity at
`/api/identity`. The comparison has three parts:

1. The canonical configuration path must match.
2. The version must match exactly.
3. The last configuration reload must have succeeded.

A mismatch refuses the delegation. The message names the cause: another
configuration, another version, or a failed reload.

A lock that is held but does not answer `/api/identity` is treated as another
command, a starting Daemon, or a hung Daemon. The probe gives up after 500
milliseconds.

The client ignores a proxy from the environment. A call reaches the address the
configuration names, never a proxy.

## Pages

| Page | Covers |
| --- | --- |
| [server.md](server.md) | `datamile server`. |
| [compile.md](compile.md) | `datamile compile`. |
| [update.md](update.md) | `datamile update`. |
| [x.md](x.md) | `datamile x`. |
| [interface.md](interface.md) | `datamile interface`. |

## Terms

The pages use the terms from `GLOSSARY.md` at the repository root. A Daemon is
the long-running server process. An Entity is one compiled instance of a Media
root. An Update pass runs discovery and then an incremental Compile.

The configuration side of the same system is in `../config/`. The HTTP and
WebSocket side is in `../web/`.
