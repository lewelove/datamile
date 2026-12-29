# `datamile update`

```text
datamile update [--config <DIR>] [--force] [-j|--jobs <N>]
```

Runs one Update pass over every discovered root. It writes one Update event
line per event to standard error and writes no standard output.

## Arguments

| Argument | Meaning |
| --- | --- |
| `--config <DIR>` | Configuration directory. With a live Daemon, the value must match the committed configuration path. |
| `--force` | Recompile every root Entity, even a clean one. |
| `-j <N>`, `--jobs <N>` | Number of compile workers. A present value overrides `compiler.jobs`. An omitted value uses `compiler.jobs`, else the available parallelism. |

A non-integer or out-of-range `--jobs` value fails with the job error from the
configuration rules before the instance lock or the network request. Offline
and online runs report the same error for the same value.

## Logging

The command and the Daemon call one shared Update event logger. Each event has
one text and one level on both paths. Each process logger filter decides which
lines appear, so the CLI and the Daemon filter their own output.

| Level | Lines |
| --- | --- |
| info | `Started`, `Added`, `Updated`, `Removed`, `Finished` |
| debug (`-v`) | the same, plus `Unchanged` |
| error | `Failed` |

```text
Verifying 12 roots (2 dirty)...
Added album 'Aphex Twin - SAW 85-92' (/music/SAW 85-92)
Finished: 12 discovered, 1 added, 0 updated, 11 unchanged, 0 removed, 0 failed.
```

`-v` shows `Unchanged` lines. `--silent` turns off all logging, including
Update event lines, and still reports the exit status. A logging write failure
does not stop the pass.

## Online and offline paths

The command connects to the local control socket first.

### Online

When the control socket answers, the command sends one `update` request on a
fresh control connection. The request carries the CLI version and the optional
`--jobs` value. An explicit `--config` sends its resolved configuration path;
the Daemon refuses a path that differs from its committed configuration path.

The Daemon sends one Update event JSON line per event, ending with `finished`,
then closes the connection. The CLI decodes each line as an error object or the
shared Update event type and logs each event with the shared logger.

- A Daemon error object prints `Error: <error>` and exits `1`. No event stream
  starts.
- An unreadable line, a line after `finished`, or a stream that ends without
  `finished` fails the command.
- A failure after the pass starts arrives through Update events and the exit
  status.

### Offline

When the control socket cannot be reached and the instance lock is free, the
command takes the lock, loads the configuration and discovery, and runs the
pass in its own process. It calls the same Update event logger for every local
event.

A failure before the pass starts writes `Error: <error>` and exits `1`. A
failure after the pass starts arrives through Update events and the exit
status.

When the instance lock is held and the control socket does not answer, the
error names the instance lock and the control socket.

## Exit codes

| Code | When |
| --- | --- |
| `0` | The pass reached `Finished` and its `failed` count is `0`. |
| `1` | The `failed` count is greater than `0`, or the command failed before the pass started. |
| `2` | The arguments did not parse. |

The status comes from the `failed` count of the pass.

## Dirty rules

A root Entity recompiles when one of these is true:

- it has no State entry,
- a file under the Entity directory changed,
- an external file the Compile read changed or vanished,
- the Lock is missing or changed on disk.

A configuration edit does not make an Entity dirty. Most edits change actions,
interfaces, or logic, and none of them change compiled output. After you edit a
compile hook, run `datamile update --force`.

## Examples

```sh
# One incremental pass over everything.
datamile update

# Recompile every root after editing a hook.
datamile update --force

# One pass, with four workers.
datamile update -j 4

# A quiet pass from a script. The exit code still reports the result.
datamile --silent update --force
```
