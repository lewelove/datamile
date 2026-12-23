# `datamile update`

```text
datamile update [PATH] [--type <MEDIA_TYPE>] [--force] [-j <N>]
```

Runs one Update pass: discovery, then an incremental Compile. It prints one
line per event.

## Arguments

| Argument | Meaning |
| --- | --- |
| `[PATH]` | Optional. Narrow the pass to the root Entities that overlap this path. |
| `--type <MEDIA_TYPE>` | Narrow the pass to one Media type. |
| `--force` | Recompile every root Entity in scope, even a clean one. |
| `-j <N>`, `--jobs <N>` | Number of compile workers. Default: `compiler.jobs`, or the available parallelism when that is unset. |

`PATH` expands `~`, then canonicalizes when it exists. A path inside a root
Entity matches that Entity. A path above several root Entities matches all of
them. A `PATH` that matches no root Entity is an error and exits `1`, with
`no root entity matches the given path`.

## Daemon or standalone

The command tries the instance lock first.

### A free lock

No Daemon is running. The command takes the lock and runs the pass in its own
process:

1. Load the configuration and run discovery.
2. Run the pass over the discovered root Entities.
3. Print `Started`, an event line for each Compile that produces one, and
   `Finished`.
4. Release the lock.

A discovery failure stops the command before the pass, with exit `1`.

The command holds the lock for the whole pass, so a Daemon cannot start halfway
through.

### A held lock

A Daemon is live. The command asks it for the pass:

1. Load the configuration only. Discovery walks a library the Daemon already
   knows.
2. Compare the Daemon identity at `/api/identity`.
3. Post the request to `/api/update`.
4. Print every event of the stream, and take the counts from `Finished`.

A stream that ends without `Finished` is an error. A dropped final event must
never turn a failure into a success.

A discovery failure through a Daemon becomes a `Failed` event, and the rest of
the pass continues.

## Output

| Level | Lines |
| --- | --- |
| info | `Started`, `Added`, `Updated`, `Removed`, `Failed`, `Finished` |
| debug (`-v`) | the same, plus `Unchanged` |

```text
Verifying 12 roots (2 dirty)...
Added album 'Aphex Twin - SAW 85-92' (/music/SAW 85-92)
Finished: 12 discovered, 1 added, 0 updated, 11 unchanged, 0 removed, 0 failed.
```

`--silent` prints nothing. The exit code still reports the result.

## Exit codes

| Code | When |
| --- | --- |
| `0` | The pass finished and `failed` is `0`. |
| `1` | The pass reported at least one failure, or the command failed. |
| `2` | The arguments did not parse. |

The status comes from the `failed` count of the pass, never from the number of
lines received. A failure exits `1` even under `--silent`.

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

# Recompile every album after editing a hook.
datamile update --type album --force

# One album, with four workers.
datamile update "~/music/SAW 85-92" -j 4

# A quiet pass from a script. The exit code still reports the result.
datamile --silent update --force
```

The command expands a leading `~` itself, so a quoted path still works.
