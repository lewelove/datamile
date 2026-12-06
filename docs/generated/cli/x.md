# `datamile x`

```text
datamile x <NAME> [--dir <ENTITY_DIR>]... [--media <MEDIA_TYPE>] [-- <OPTION>...]
```

Runs one Action against one or more targets. The Daemon resolves the targets,
because only the Daemon owns the Entity index. The Action itself runs in this
process, so an interactive Action keeps your terminal and working directory.

## Arguments

| Argument | Meaning |
| --- | --- |
| `<NAME>` | Required. The Action name. `-` and `_` are the same name. |
| `--dir <ENTITY_DIR>` | A target directory. Repeat it for several targets. |
| `--media <MEDIA_TYPE>` | The Media type of every target. |
| `-- <OPTION>...` | Everything after `--` reaches the Action unchanged. |

- `--dir` expands `~` and resolves `.` to an absolute path.
- With no `--dir`, the working directory is the target.
- `--media` takes one value. Repeating the flag is a parse error.

## What it does

1. Load the configuration only. The Daemon owns the index, so this command
   never runs discovery.
2. Make sure that a Daemon holds the instance lock. Without one, the command
   refuses with `datamile daemon is not running; start it with 'datamile
   server'`.
3. Compare the Daemon identity at `/api/identity`.
4. Ask the Daemon to resolve the targets with `POST /api/x` and
   `execute: false`.
5. Run the Action for each resolved target, in request order, in this process.
6. Exit `1` when any target or any run failed.

## The Action context

The Action receives the Action context from `../config/actions.md`:

| Field | Value |
| --- | --- |
| `lock` | The parsed Lock file, or `nil` for a targetless run. |
| `media` | The resolved Media type, or `nil` for a targetless run. |
| `options` | Everything after `--`, as a list of strings. |
| `isatty` | `true` when standard input is a terminal. |

The whole batch runs on one VM, so `init.lua` runs once and the runs share the
globals they write.

## Whole-request failures

Two failures reject the whole request before any target resolves. The CLI
prints the message and exits `1`.

| Case | Message |
| --- | --- |
| the Action is not declared | `Action '<name>' is not registered.` |
| `--media` outside a scoped Action | `Action '<name>' is scoped to <types>; media type '<type>' is outside its scope.` |

## Per-target failures

The Daemon returns one result per requested directory. A bad target becomes an
error for that target and does not stop the rest:

| Case | Message |
| --- | --- |
| the directory does not exist | `target directory '<dir>' does not exist; run 'datamile update'` |
| several indexed types, no `--media` | `ambiguous target at '<dir>' (<types>); pass --media` |
| `--media` names a type the directory does not hold | `entity ('<media>', '<dir>') is not in the entity index; run 'datamile update'` |
| no indexed Entity and no `--media` | `no indexed entity in '<dir>'; run 'datamile update'` |
| no indexed type inside the Action scope | `no matching entity at '<dir>' (indexed: ...; action allows: ...)` |
| the Lock is missing or unreadable | `lock file '<path>' is missing or invalid; run 'datamile update'` |

A `run(ctx)` that raises prints `error: ...` and does not stop the rest. The
command exits `1` after every target had its chance.

## Output

The Action prints to standard output. The command adds nothing to a successful
run.

| Stream | Carries |
| --- | --- |
| standard output | whatever the Action prints |
| standard error | whole-request errors, target errors and run errors |

`--silent` turns off the command's log lines. It does not hide the Action's own
output, because that output is not a log line.

## Exit codes

| Code | When |
| --- | --- |
| `0` | Every target resolved and every run succeeded. |
| `1` | A target failed, a run failed, the request was rejected, no Daemon is running, or the identity comparison failed. |
| `2` | The arguments did not parse, for example a repeated `--media`. |

## Examples

```sh
# One album, with two trailing options.
datamile x open_album --dir "~/music/SAW 85-92" --media album -- -f x

# Every target in argument order.
datamile x open_folder --dir "~/music/A" --dir "~/music/B"

# A generic Action in the working directory. A directory with no indexed
# Entity runs it targetless.
datamile x open_folder
```

A path after `--` reaches the Action exactly as written, including a leading
`-`.
