# Stop the process on a panic under a lock guard

A panic while a lock guard is alive means shared state may be half-updated. The
shared lock guard in `datamile-fs` checks `std::thread::panicking()` when it
drops. On a panic, the guard writes a fatal lock report that names the lock to
stderr and exits with status 1 without the graceful shutdown sequence.

A panic without a lock guard follows the Rust task boundary. Tokio catches the
panic, the task fails, and the daemon continues. Image render and metadata
tasks, control connection tasks, watcher tasks, and pure view work keep their
ordinary task-failure path.

This is the one process-exit exception to the standard rule against
`std::process::exit`. Ordinary libraries and command code return typed errors or
`ExitCode`. The shared lock guard owns the process stop.

## Context

The daemon keeps a derived in-memory index built from disk. A panic during a
mutation can leave several pieces of that index out of step. The disk files stay
whole because atomic writes replace a target in one rename.

`std::sync::Mutex` and `RwLock` mark themselves poisoned when a thread panics
while it holds a guard. A process-wide panic hook stopped every task panic,
including pure image work that already had a 500 response path. That cost
availability where the task held no shared state. A guard-level check keeps the
fatal rule at the ownership boundary: the panic is fatal only where a lock
protects shared state.

## Decision

Every long-lived `std::sync` lock is acquired through the shared guard helper in
`datamile-fs`. The guard carries the lock name and checks for an active panic on
drop. A panic while the guard is alive stops the process with status 1.

A panic in a task with no lock guard unwinds to the Tokio task boundary. The
task fails and returns its ordinary task error. The daemon keeps serving.

Library code does not return lock poison as a domain error. Domain error types
carry only operational failures.

## Considered Options

- **One process-wide panic hook:** this is simple, but it stops the daemon for a
  panic in pure work such as image decode or view formatting. A single bad
  image would take down every connection.
- **Return a typed poison error through every layer:** this covers only
  `std::sync` locks, detects the panic only when a later call touches the lock,
  and puts a process-level failure into domain result types.
- **Use locks without poisoning, such as `parking_lot`:** this removes the
  poison check inside a lock owner, but it also drops the signal that a panic
  happened under shared state.
- **Catch every task panic and continue serving:** pure tasks already have this
  behavior through Tokio. A panic under a lock is different because shared state
  is suspect, so the process stops instead.

## Consequences

- A panic under a lock stops the daemon with exit status 1. The service manager
  sees a failure and restarts it.
- A panic in image rendering, image metadata, control framing, watcher work, or
  another task that holds no lock fails that task only. HTTP routes can answer
  500 and the daemon keeps serving.
- Graceful shutdown and destructors are skipped when a lock panic stops the
  process. A process that stops during an atomic write can leave a temp file,
  while the target path holds either the old bytes or the new bytes.
- A fatal lock report names the lock. The default panic report names the source
  location and message.
