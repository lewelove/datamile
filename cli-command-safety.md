# cli-command-safety

design range: 0587ba3643f310cf6c7b55eae3d1a0dcfaba84ec..707be70b4e1679eace425560cb73b15cd2d9e827
Triage: ready-for-agent

This spec covers the CLI async boundary, logger initialization, and server exit
status moves of the range. It points at `clients/cli.md` and `wire/system.md`.

## Problem Statement

The CLI command runner is async, but `compile` and `interface` run their
blocking work directly on the async runtime. That work includes filesystem
walks, Lua VM compile, the Rayon pool, and waiting on a condition variable.
Other commands already move blocking work to the blocking pool.

`init_logger` drops its initialization error with `.ok()`. A logger that cannot
be initialized looks the same as a logger that works.

The `datamile server` command result also needs the fatal lock rule from
`wire/system.md`: a graceful end exits 0, and a fatal lock error exits 1.

## Solution

Run `compile` and `interface` through the blocking pool, matching `update`,
`eval`, and `x`. Return the logger initialization error from `init_logger` and
report it through the ordinary CLI error path. Map the `datamile server` result
to exit status 0 for a graceful end and 1 for a fatal lock error.

## User Stories

1. As a CLI user, I want `datamile compile` to keep the async runtime free while
   it walks files and compiles Lua, so that startup and other async work do not
   stall.
2. As a CLI user, I want `datamile interface` to run its blocking work off the
   async runtime, so that it matches the other offline commands.
3. As a CLI user, I want a logger initialization failure to print an error and
   exit non-zero, so that a broken log setup is visible.
4. As a CLI user, I want `datamile server` to exit 0 when the daemon ends
   gracefully, so that a normal stop stays a success.
5. As a CLI user, I want `datamile server` to exit 1 when the daemon ends on a
   fatal lock error, so that a service manager sees a failed run.

## Implementation Decisions

- `Commands::execute` sends the blocking work of `compile` and `interface`
  through the Tokio blocking pool, as the existing `update`, `eval`, and `x`
  arms do.
- The blocking closure owns the command inputs and returns the command result
  through the join error. A blocking task panic maps to the ordinary CLI error
  path.
- `init_logger` returns a `Result` for the logger initialization. `main` reports
  the error with the existing error reporting and returns a failing exit code.
- `datamile server` returns `ExitCode::SUCCESS` on a graceful end and a failing
  exit code on a fatal lock error.
- Do not change logging filters, log line text, or the existing commands that
  already use the blocking pool.

## Testing Decisions

- Test `compile` and `interface` through the command runner on a single-thread
  Tokio runtime. Start a concurrent task that records a tick while the command
  is blocked in a slow fixture, and assert the tick runs before the command
  finishes.
- Test logger initialization failure through an isolated built-binary process
  seam that pre-initializes the logger before invoking the CLI startup path.
  Assert the `Error:` line and exit status 1.
- Test `datamile server` exit status at the built-binary process seam. Cover a
  graceful shutdown returning 0 and the fatal lock error from
  `daemon-lock-failure.md` returning 1.
- Existing CLI command tests and the CLI server process fixture are prior art.

## Out of Scope

- Changing command flags, output text, or configuration selection.
- Changing the blocking work inside the commands.
- Server state, watcher, or update pass logic beyond returning a fatal lock
  error to the CLI.
- Lock poison rules inside the domain, server, or MPD crates. They belong to
  `daemon-lock-failure.md`.
- Logger format, level filters, or log destinations.

## Further Notes

- `clients/cli.md` owns the `datamile server` exit status for the graceful and
  fatal lock end paths.
- The fatal lock error itself comes from `daemon-lock-failure.md`. This spec
  covers the CLI result mapping and the CLI async boundary.
- `compile` and `interface` keep their existing command behavior aside from
  running on the blocking pool.
