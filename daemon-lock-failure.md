# daemon-lock-failure

design range: 0587ba3643f310cf6c7b55eae3d1a0dcfaba84ec..707be70b4e1679eace425560cb73b15cd2d9e827
Triage: ready-for-agent

This spec covers the lock ownership and fatal lock failure moves of the range.
It points at `wire/system.md`, `engine/runtime.md`, `library/storage.md`, and
`clients/cli.md`.

## Problem Statement

Shared state in the domain, server, and MPD crates hides locks behind panics or
exposes raw locks to other modules. State and external-index locks on the
Media-shared owner are `pub(crate)` fields, so any module can take a raw lock.
The lint guard only matches plain `pub`, so it misses these `pub(crate)` fields.

A poisoned lock in server state, the MPD bridge, the MPD actor, or the
LogicEngine write path calls `expect` and panics in the middle of a request or
task. The target is one rule: a lock acquisition returns the poison error to its
caller, and the server treats any lock poison inside the daemon process as
fatal. It logs the failing lock and exits with status 1 without the graceful
shutdown sequence.

## Solution

Make the Media-shared state and external-index locks private. Expose owner
methods that read or replace the state and external index under their own lock
discipline. Widen the repository lint guard so it rejects `pub(crate)` lock
fields too.

Replace every lock-poison panic in the server and MPD crates with a returned
poison error. Propagate the error to the server top level. The server logs the
failing lock and exits with status 1. A graceful shutdown signal still ends the
server with status 0.

## User Stories

1. As a maintainer, I want the Media-shared state and external index to have
   private locks, so that other modules use owner methods and cannot bypass the
   lock rule.
2. As a maintainer, I want the lint guard to reject `pub(crate)` lock fields, so
   that the encapsulation rule has one guard for every visibility level.
3. As a daemon operator, I want a poisoned server or MPD lock to log the failing
   lock, so that the cause of the stop is visible.
4. As a daemon operator, I want a fatal lock error to exit with status 1, so that
   a service manager can tell a failed daemon from a graceful stop.
5. As a CLI user, I want `datamile server` to exit 0 on a graceful end and 1 on
   a fatal lock error, so that the command result matches the daemon state.
6. As a library caller, I want the LogicEngine write lock and the self-write set
   lock to return the poison error, so that no caller has to rely on a panic.
7. As a maintainer, I want no lock acquisition in the server and MPD crates to
   use `expect` for poison, so that the fatal policy lives in one owner.

## Implementation Decisions

- The Media-shared owner keeps its state and external-index locks private. Add
  methods for every current read and write use of those fields. Keep the
  existing state-writer lock private under the same owner.
- Keep the self-write set lock private to its owner. A poisoned self-write lock
  returns the poison error to its caller.
- A call that finds the LogicEngine write lock poisoned returns the poison error
  to its caller. The library does not decide to stop the process.
- Replace every server state lock, MPD service lock, and MPD actor sample lock
  poison `expect` with a returned poison error.
- The server top level treats any poison error from a lock in the daemon process
  as fatal. It logs the failing lock, stops the daemon without the graceful
  shutdown sequence, and returns exit status 1.
- The `datamile server` command maps a graceful end to exit status 0 and a fatal
  lock error to exit status 1, as `clients/cli.md` states.
- Widen the repository lint guard to reject `pub(crate) Mutex<T>` and
  `pub(crate) RwLock<T>` fields in the same way it rejects plain `pub` fields.
- Keep the shutdown signal and changed-bind-address paths as graceful shutdown.
  They still release the instance lock and exit 0.

## Testing Decisions

- Test the Media-shared owner methods in the domain suite. Poison the owner lock
  in a test thread, then assert the owner method returns a poison error instead
  of panicking.
- Test the LogicEngine write lock and self-write set lock after a poison. Assert
  the public call returns a poison error.
- Test the server fatal path at the server start seam with a small test seam
  that injects a poison error before the server starts serving. Assert one log
  line names the failing lock and the process returns exit status 1.
- Test the MPD sample store and MPD service lock callers after a poison. Assert
  they return an error to the caller and do not panic.
- Test `datamile server` exit status at the built-binary process seam. Cover a
  graceful stop returning 0 and the injected fatal lock error returning 1.
- Run the repository lint guard and assert it rejects a `pub(crate) RwLock`
  field fixture. The guard script is the seam for this check.
- Existing lock owner, server, MPD, and CLI integration tests are prior art.

## Out of Scope

- Changing which locks exist or replacing locks with new concurrency primitives.
- Changing graceful shutdown order, socket cleanup, or instance lock release
  rules beyond the fatal exit path.
- Adding poison recovery that reuses half-updated state.
- Lock poison behavior in the web app or action programs.
- Changing MPD reconnect rules or sample behavior.

## Further Notes

- `wire/system.md` owns the server end rule: shutdown signal or fatal lock error,
  log the failing lock, exit status 1, no graceful shutdown sequence.
- `engine/runtime.md` states that the LogicEngine write lock returns a poison
  error to its caller and points at the server fatal rule.
- `library/storage.md` states that the self-write set lock returns a poison
  error to its caller.
- `clients/cli.md` states the `datamile server` exit status for the graceful and
  fatal lock end paths.
- The lint guard change touches the same `devenv.nix` script as the action
  wrapper change in `actions-shared-errors.md`. Land these changes in one
  order so the two edits do not conflict.
