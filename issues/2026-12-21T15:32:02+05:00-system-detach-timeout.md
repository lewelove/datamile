# `d.system` has detached pipe deadlocks and broken timeout handling

- Severity: Must fix
- Area: Lua stdlib system runner
- Date: 2026-12-21T15:32:02+05:00
- Status: open

## Problem

`d.system` accepts combinations that cannot work. Detached children can keep
pipes with no reader. Timeout kills only the direct child, so grandchildren can
hold the output pipes open forever.

## Evidence

- `crates/datamile-stdlib/src/functions/system/mod.rs:365` `spawn_detached`
  applies `stdout` and `stderr` pipe modes but starts no reader.
- `spawn_detached` accepts `timeout` and ignores it.
- `crates/datamile-stdlib/src/functions/system/mod.rs:500` `wait_for_exit`
  calls `kill(pid)` on timeout.
- `crates/datamile-stdlib/src/functions/system/mod.rs:570` `join_reader`
  waits for output threads to finish.
- `execute_sync` at `:527` does not put the child in its own process group.

## Example

`d.system({"sh", "-c", "sleep 100 & sleep 100"}, { timeout = 100 })` kills the
shell. The background `sleep` still holds stdout and stderr open, so
`join_reader` blocks until the background process exits.

## Fix

Reject `detach = true` with pipe output or a timeout. Put synchronous children
in their own process group and kill the whole group on timeout. Close pipes
after a timeout so reader threads can finish.

## Acceptance criteria

- Detach with pipe output fails loudly.
- Detach with a timeout fails loudly.
- A timed-out child with background descendants returns within a small margin
  after the deadline.
- Tests cover both detached rejection cases and a background grandchild.
