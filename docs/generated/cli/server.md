# `datamile server`

```text
datamile server
```

Runs the Daemon in the foreground. The command takes no arguments.

## What it does

1. Takes the instance lock at `~/.local/state/datamile/instance.lock`. A busy
   lock is an error that names the holder.
2. Loads the configuration, the schema, and the discovered root Entities.
3. Creates the cache and state directories.
4. Reads every Lock on disk into the Entity index.
5. Reads the saved UI state from `<state_root>/state.json`.
6. Starts the MPD actor, or uses `MpdEngine::unavailable()` when
   `mpd.enabled` is `false`.
7. Runs the first Update pass over everything, keeping existing state.
8. Starts the watcher.
9. Binds `server.host:server.port` and serves.

Steps 1 to 8 finish before the listener accepts a request.

## The lock

One Daemon per user. The lock is a kernel lock, so a crashed Daemon releases it
at once. The pid inside the file is only there for the error message of the next
start.

A second `datamile server` fails with the holder description, for example
`another datamile holds the instance lock (...): pid 4242`.

## The address

The Daemon binds the address in `server.host` and the resolved port. A port of
`0` becomes `8000`.

A reload that changes `server.host` or `server.port` cannot move the live
socket. The Daemon logs it, asks for a clean stop, and exits after the open
connections finish. The next start binds the new address.

## Stopping

The command runs until the process stops. There is no stop subcommand.

- A bind change asks for a clean stop, and the process exits with `0`.
- A stop signal ends the process. The kernel releases the lock.
- A startup failure prints `Error: <message>` and exits with `1`.

A startup failure covers a missing `init.lua`, a configuration error, a
discovery failure, and a bind failure.

## What it serves

Which routes and frames the WebSocket serves are documented in `../web/`. In
short:

- `/api/*` answers init, view, action, image, state, identity, reload, reset,
  and update routes.
- `/ws` pushes the `INIT` snapshot, the `SESSIONS` or `SESSIONS_DELTA` playback
  frame, config and media updates, View frames, and errors.
- `/api/identity` reports the configuration path, the version, and the last
  reload error. Every delegating command compares it before it sends work.

## Related configuration

| Setting | Effect |
| --- | --- |
| `server.host` | The bind address. Must be an IP address. |
| `server.port` | The bind port. `0` means `8000`. |
| `server.allowed_origins` | Extra hosts and ranges allowed to reach the Daemon. |
| `storage.cache` | Objects, image masters, and state files. |
| `storage.state` | The saved UI state. |
| `mpd` | The MPD connection, or `enabled = false` for no actor. |
