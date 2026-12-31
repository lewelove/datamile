# Local control socket

Owns: the local control socket path and permissions, the control RPC envelope and methods, the configuration session lease, the configuration digest, and the CLI update request connection.
Code homes: crates/datamile-server, crates/datamile, crates/datamile-domain

One daemon per machine and user serves the local `datamile` CLI over one
private Unix socket. The socket is the operator surface. HTTP and `/ws`
are the client surface (`wire/http.md`, `wire/ws.md`).

## Socket

The daemon creates the control socket at
`$HOME/.local/state/datamile/control.sock`.

- The socket sits in the daemon state directory owned by the daemon user with
  mode `0700` (`wire/system.md`). The socket has mode `0600`.
- Before binding, a path already at the socket path is removed only when it is
  a Unix socket; another file type fails startup naming the path. Graceful
  shutdown unlinks the socket.
- On accept, the daemon checks the peer user id. A connection from another
  user is closed without a reply.
- Connections have no timeout.

## Messages

One connection carries UTF-8 JSON object messages, one per LF-terminated line.
A line over 1 MiB (1048576 bytes), invalid UTF-8, malformed JSON, or a JSON
value that is not an object fails the protocol and closes the connection. A
connection has one request in flight at a time. A request object has a string
`method` field and the method fields.

A fresh connection's first request is `open_session` or `update`. Any other
first method or a failed `open_session` answers an error object naming the
failing identifier and closes the connection. The failing identifier is
`method` for a request outside the accepted methods, the field name for a
request shape error, `version`, or `reload_error`.

After a successful `open_session`, the connection accepts `resolve_targets`,
`mpd_session`, and `mpd_command`. A second `open_session` or `update` on the
session answers an error object naming `method` and closes the connection.
Any other unknown method, unknown field, missing field, wrong field type, or
failed request on an accepted method answers an error object naming `method`,
the field, or the failing identifier, and keeps the connection open.

An ordinary method answers one JSON object:

```json
{ "ok": true, "mpd": { "state": "disabled" } }
```

```json
{ "ok": false, "error": "version mismatch: daemon '0.1.0', CLI '0.2.0'" }
```

An error object has exactly the keys `ok` and `error`. An error message names
the failing identifier: field, method, Media type, Entity id, function, path,
version, or configuration path. A line with `ok` is a method response; a line with
`event` is an update event (`wire/system.md`).

## Session

A session connection sends `open_session` first, at most once, then any number
of `resolve_targets`, `mpd_session`, and `mpd_command` requests. Session
requests use the generation pinned by `open_session` directly and do not take
the commit gate again. A method error keeps the connection open and the gate
held. Connection close releases the gate.

### `open_session`

```json
{ "method": "open_session", "version": "0.1.0" }
```

Checks run in order: request shape, `version`, then the last reload error.
The request accepts only `method` and `version`; an unknown field fails
request shape naming the field and closes the connection.

- `version` is the `datamile` CLI crate version; the daemon version is the
  `datamile-server` crate version. A version mismatch fails naming `version`.
- After the version check, the daemon takes the read side of the server commit
  gate (`wire/system.md`) and holds it until the connection closes.
- Under the gate, a non-null last reload error fails naming `reload_error` and
  releases the gate.
- A reload takes the write side and waits for every open session to close. A
  session open that arrives while a reload is pending waits behind the reload.
- A connection close, process exit, crash, or kill releases the read side.
  Daemon shutdown closes every open control connection.

On success the answer carries the committed configuration:

```json
{
  "ok": true,
  "config_path": "/home/user/.config/datamile/init.lua",
  "config_digest": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
}
```

`config_path` is the configuration path defined in `config/config.md`; its
parent is the canonical configuration directory. The CLI loads its Lua VM from
that path.

### Configuration digest

The daemon and CLI compute `config_digest` through one shared function,
`config_digest`, in `crates/datamile-domain`:

```rust
pub fn config_digest(dir: &Path) -> Result<String>
```

The returned string is opaque. The daemon and CLI compare it for equality; the
digest algorithm and encoding stay in code.

The daemon computes `config_digest` when configuration load begins, before it
evaluates `init.lua`, and stores it with the committed generation. A candidate
reload computes its digest at load start and stores it only on a successful
commit.

The digest covers the canonical configuration directory. For each regular
file, it uses the relative path, modification time, and byte size. It walks
recursively without following directory symlinks. A symlink to a regular file
uses the target's metadata under the symlink path even when the target is
outside the directory. A directory symlink and every other non-regular entry
contributes nothing. A dangling symlink, walk error, or stat error fails the
digest naming the path. Files not reached by this walk are outside the digest.

The CLI receives `config_path` and `config_digest` from `open_session`. It
computes the digest for the parent directory of `config_path` and compares it
with `config_digest` before it loads configuration. A mismatch fails naming
`config_path` before configuration evaluation or any Lua code runs.

### `resolve_targets`

```json
{
  "method": "resolve_targets",
  "name": "play",
  "targets": [
    { "media": "album", "id": "SAW 85-92" }
  ]
}
```

`name` and `targets` are required; `targets` may be empty. The daemon validates
them against the session's committed configuration generation and the current
Entity index. The answer carries `locks` and `targets` in the shape owned by
`config/actions.md` ("Target resolution result"):

```json
{
  "ok": true,
  "locks": [
    { "album": { "id": "SAW 85-92" } }
  ],
  "targets": [
    { "media": "album", "id": "SAW 85-92", "lock_index": 1 }
  ]
}
```

An unknown action, invalid target, undeclared Media type, unindexed Entity,
corrupt stored Lock, or failed resolution task answers an error naming the
identifier defined in `config/actions.md`. HTTP statuses apply to `/api/x`
only.

### `mpd_session`

```json
{ "method": "mpd_session" }
```

The answer carries the session object from `playback/playback.md` in `mpd`.
A build failure answers an error naming the path or cause.

### `mpd_command`

One request carries one `d.mpd` call:

```json
{
  "method": "mpd_command",
  "function": "replace",
  "paths": ["/music/Album/01 Xtal.flac"],
  "start": 0
}
```

- `function` names one command function from the `d.mpd` function set;
  `session()` uses `mpd_session`.
- The remaining fields are the function's named arguments from
  `playback/playback.md`: `paths`, `start`, `at`, `id`, `position`, `seconds`,
  `percent`, `on`, and `mode`. `paths` are absolute paths. `replace` always
  carries resolved `start`; `add` carries `at` when supplied.
- The daemon validates `function` and its fields, types, and ranges. The daemon
  then performs these steps in order:
  1. check that MPD is enabled and connected,
  2. translate `paths` to MPD URIs with the committed `music_directory`,
  3. execute the command on the active run.
- A success answers `{"ok": true}`.
- A failure answers `{"ok": false, "error": "<cause>"}`. The cause is
  `MPD is disabled`, `MPD connection is down`, a relative-path error naming the
  path, an outside-path error naming the path and `mpd.music_directory`, or the
  MPD command failure. For `mpd_command`, the error text is this cause; the Lua
  layer raises `d.mpd.<function>: <cause>`.

Example failure for a disabled service:

```json
{ "ok": false, "error": "MPD is disabled" }
```

## Update connection

An update uses its own connection without `open_session` and carries one
request:

```json
{
  "method": "update",
  "version": "0.1.0",
  "force": false,
  "jobs": 4,
  "config_path": "/home/user/.config/datamile/init.lua"
}
```

- `version` is the `datamile` CLI crate version and equals the
  `datamile-server` daemon version.
- `force` defaults to `false`.
- `jobs` is optional. A present value overrides `compiler.jobs` for the pass.
  An absent value uses `compiler.jobs`, else the available parallelism. A
  non-integer `jobs` or an integer outside the valid range fails with the job
  error defined in `config/config.md` and `engine/runtime.md`. It answers one
  error object and starts no pass.
- `config_path` is an optional configuration path as defined in
  `config/config.md`. A present `config_path` that differs from the daemon's
  committed configuration path fails naming both paths and starts no pass.
- The request accepts only `method`, `version`, `force`, `jobs`, and
  `config_path`; an unknown field fails request shape naming the field and
  closes the connection.
- Request checks run in order: request shape and field types, `version`, then
  integer `jobs` range. A shape, field type, `version`, or `jobs` range error
  answers one error object and closes the connection.
- After the request checks pass, the request waits for the update pass slot.
  When the slot is free, the request takes the commit gate read side for the
  pass and checks, in order: the last reload error, then `config_path`. A
  failure releases the slot and gate, answers one error object naming the
  failing identifier or both paths, starts no pass, and closes the connection.
- A valid pass answers the update event stream from `wire/system.md`, one
  event object per line, ending with `finished`. The event writer runs apart
  from the pass. Socket backpressure delays the writer and not the pass. The
  connection closes after the writer sends `finished`, on a write failure, on
  client close, or on daemon shutdown.
- The pass releases the update slot and commit gate after it emits `finished`
  and publishes its result. The connection writer can still drain queued lines
  after that release. It holds no slot and no gate.

## Boundaries

- `config/config.md` owns configuration file loading, path resolution, and
  configuration keys.
- `config/actions.md` owns Action target validation, target resolution
  results, and the Action context.
- `playback/playback.md` owns the `d.mpd` function set, argument types,
  path translation rules, and the session object.
- `wire/system.md` owns startup and shutdown order, the instance lock, the
  commit gate, and the update event stream.
- `clients/cli.md` owns the CLI commands that use this socket.
