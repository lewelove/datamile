# `datamile x`

```text
datamile x <NAME> [-t <ID> <PATH>]... [-l <FILE> [<PATH>]]... [-- <OPTION>...]
```

Runs one Action against one or more targets. The Daemon resolves the targets,
because only the Daemon owns the Entity index. The Action itself runs in this
process, so an interactive Action keeps your terminal and working directory.

## Arguments

| Argument | Meaning |
| --- | --- |
| `<NAME>` | Required. The Action name. A `-` becomes `_`, so `open-terminal` and `open_terminal` name the same Action. |
| `-t/--target <ID> <PATH>` | One target: the Entity id and a path from the lock root. Repeat it for several targets. |
| `-l/--lock <FILE> [<PATH>]` | One lock file, and an optional path from its root. Repeat it for several targets. |
| `-- <OPTION>...` | Everything after `--` reaches the Action unchanged. |

- `<NAME>` comes first.
- A `-` in the name becomes `_` before the daemon lookup, because a declaration
  name never carries a dash.
- `-t` and `-l` may interleave. The command keeps the exact order you write.
- A `PATH` is dot-separated. `album` is the Entity root,
  `album.nodes.track.1` is the first track, and `album.tags.album` is a tag.
  Indexes start at `1`.
- `-l` expands `~`, reads `[name].id` from the lock, and uses the lock root
  unless `PATH` follows it.

## What it does

1. Load the configuration only. The Daemon owns the index, so this command never
   runs discovery.
2. Make sure that a Daemon holds the instance lock. Without one, the command
   refuses with `datamile daemon is not running; start it with 'datamile
   server'`.
3. Compare the Daemon identity at `/api/identity`.
4. Build the target list from the flags.
5. Ask the Daemon to resolve the targets with `POST /api/x` and
   `execute: false`.
6. Run the Action once over every resolved target, in this process.
7. Exit `1` when the request or the run failed.

## With no `-t` and no `-l`

The working directory decides.

| Locks in the working directory | Result |
| --- | --- |
| `0` | The Action runs targetless. |
| `1` | That lock names the target. |
| `2` or more | The command fails as ambiguous. |

## The Action context

The Action receives the context from `../config/actions.md`:

| Field | Value |
| --- | --- |
| `targets` | Every resolved target, in the order the flags produced them. |
| `options` | Everything after `--`, as a list of strings. |
| `isatty` | `true` when standard input is a terminal. |

The whole batch runs on one VM, so `init.lua` runs once and the targets share
the globals the run writes.

## Failures

A failure before the request prints the message and exits `1`. No Action runs.

| Case | Message |
| --- | --- |
| the Action is not declared | `Action '<name>' is not registered.` |
| the Entity is not indexed | `Entity ('<media>', '<id>') is not indexed; run 'datamile update'` |
| the Media type is not declared | `Media type '<media>' is not registered.` |
| a path does not exist in the lock | `Invalid target path: ...` |
| a `PATH` has bad syntax | `Invalid target path: ...` |
| the `-l` file cannot be read | `cannot read lock '<path>'` |
| several locks in the working directory | `ambiguous locks in '<cwd>' (<files>); pass -t/--target <ID> <PATH> or -l/--lock <FILE>` |

A `run(ctx)` that raises prints `error: ...` and exits `1`.

## Output

The Action prints to standard output. The command adds nothing to a successful
run.

| Stream | Carries |
| --- | --- |
| standard output | whatever the Action prints |
| standard error | request errors and run errors |

`--silent` turns off the command's log lines. It does not hide the Action's own
output, because that output is not a log line.

## Exit codes

| Code | When |
| --- | --- |
| `0` | Every target resolved and the run succeeded. |
| `1` | The request failed, the run failed, no Daemon is running, or the identity comparison failed. |
| `2` | The arguments did not parse. |

## Examples

```sh
# One album root, with two trailing options.
datamile x open_album -t "Artist - SAW 85-92" album -- -f x

# A node and a tag in one run.
datamile x open_terminal -t "Artist - SAW 85-92" album.nodes.track.1 \
  -t "Artist - SAW 85-92" album.tags.album

# Read the id from a lock file.
datamile x open_album -l "~/music/SAW 85-92/album.lock.json"

# The same lock, but target one tag.
datamile x open_terminal -l "~/music/SAW 85-92/album.lock.json" album.tags.album

# No flags: one lock in the working directory names the target.
datamile x open_album
```

A path after `--` reaches the Action exactly as written, including a leading
`-`.
