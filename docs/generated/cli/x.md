# `datamile x`

```text
datamile x <NAME> [-t <LOCATOR> <ID>]... [-l <FILE> [<LOCATOR>]]... [-- <OPTION>...]
```

Runs one Action against one or more targets. The Daemon resolves the targets,
because only the Daemon owns the Entity index. The Action itself runs in this
process, so an interactive Action keeps your terminal.

The Action VM execution working directory is the CLI process working directory,
so a relative `d.fs` path or a `d.system` child without `cwd` resolves from the
directory that ran `datamile x`.

## Arguments

| Argument | Meaning |
| --- | --- |
| `<NAME>` | Required. The Action name. A `-` becomes `_`, so `open-terminal` and `open_terminal` name the same Action. |
| `-t/--target <LOCATOR> <ID>` | One target: a lock-rooted locator and the Entity id. Repeat it for several targets. |
| `-l/--lock <FILE> [<LOCATOR>]` | One lock file, and an optional locator inside its Lock. Repeat it for several targets. |
| `-- <OPTION>...` | Everything after `--` reaches the Action unchanged. |

- `<NAME>` comes first.
- A `-` in the name becomes `_` before the daemon lookup, because a declaration
  name never carries a dash.
- `-t` and `-l` may interleave. The command keeps the exact order you write,
  including duplicates.
- A `LOCATOR` is dot-separated. `album` names the Media type and gives the whole
  Entity. `album.nodes.track.1` is the first track, and `album.tags.album` is a
  tag. Indexes start at `1`.
- `-l` expands `~`, reads the Media type and id from the lock envelope, and
  uses the lock root unless `LOCATOR` follows it. A `LOCATOR` that names another
  Media type fails before the request.

## What it does

1. Load the configuration only. The Daemon owns the index, so this command never
   runs discovery.
2. Make sure that a Daemon holds the instance lock. Without one, the command
   refuses with `datamile daemon is not running; start it with 'datamile
   server'`.
3. Open a control session and compare the Daemon configuration.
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

The CLI builds each target from the response: `lock` is `locks[lock_index - 1]`,
`value` is `d.get(lock[media], steps)`, and `media`, `id`, and `steps` pass
through. A path that does not land gives `value = nil`.

## MPD in a local Action

The CLI runs a local MPD service for an Action when `mpd.enabled` is true.
`d.mpd.session()` returns the same tagged Session object as the server, with
`disabled`, `unavailable`, or a player state. Every other `d.mpd` call goes to
that local service. A disabled service raises `<function>: MPD is disabled`;
an enabled service before its first sample raises `<function>: MPD connection
is down`. The function set and argument rules are in
[../config/mpd.md](../config/mpd.md).

## Failures

A failure before the request prints the message and exits `1`. No Action runs.

| Case | Message |
| --- | --- |
| the Action is not declared | `Action '<name>' is not registered.` |
| the Entity is not indexed | `Entity ('<media>', '<id>') is not indexed; run 'datamile update'` |
| the Media type is not declared | `Media type '<media>' is not registered.` |
| a `LOCATOR` has bad syntax | `Invalid target path: ...` |
| a `-l` locator names another Media type | `locator names media type '...', but the lock is '...'` |
| the `-l` file cannot be read | `cannot read lock '<path>'` |
| several locks in the working directory | `ambiguous locks in '<cwd>' (<files>); pass -t/--target <LOCATOR> <ID> or -l/--lock <FILE>` |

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
datamile x open_album -t album "Artist - SAW 85-92" -- -f x

# A node and a tag in one run.
datamile x open_terminal -t album.nodes.track.1 "Artist - SAW 85-92" \
  -t album.tags.album "Artist - SAW 85-92"

# Read the id from a lock file.
datamile x open_album -l "~/music/SAW 85-92/album.lock.json"

# The same lock, but target one tag.
datamile x open_terminal -l "~/music/SAW 85-92/album.lock.json" album.tags.album

# A typed info field uses the info path.
datamile x open_album -t album.info.total_discs "Artist - SAW 85-92"

# No flags: one lock in the working directory names the target.
datamile x open_album
```

A path after `--` reaches the Action exactly as written, including a leading
`-`.
