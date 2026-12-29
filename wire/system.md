# Server process and system routes

Owns: startup and shutdown order, the instance lock, system HTTP routes, the update event stream, the request guard and CORS, and watcher classification.
Code homes: crates/datamile-server

The daemon loads the configuration, indexes Entities, serves HTTP, `/ws`,
and the local control socket, and watches the filesystem. This document owns
the process lifecycle, the mutating HTTP routes, the request guard, the update
event stream, and the watcher.

## Startup

1. Acquire the instance lock. A busy lock fails the daemon start.
2. Load the configuration and discovery. Create the cache root and the
   object cache directory.
3. Scan Lock files on disk, evaluate Logic for every Entity in one batch,
   and build the Entity index. The first Entity upsert error fails startup.
4. Apply the MPD reconcile rule from `playback/mpd.md` from the Off state
   to the loaded configuration.
5. Run one full update pass (`UpdateScope::All`, `ForceMode::Preserve`).
   The pass callback logs any failure that happens after the pass starts. If
   the pass fails before it starts, startup logs `Startup auto-update error`
   with the error. Startup continues after either failure.
6. Start the watcher and complete its initial watch sync.
7. Create the control socket (`wire/control.md`), bind the HTTP listener,
   and begin serving.

The HTTP listener accepts only after the index is built, the first update
pass has run, the MPD service is installed, and the watches are active. The
control socket serves requests after the same steps complete.

The bind address is `server.host` and `default_port(server.port)`, so a
configured port `0` binds port 8000.

Log lines: `Datamile Server listening on http://<addr>` and, on a
graceful end, `Datamile Server stopped`.

## Instance lock

One daemon per machine and user holds the instance lock at:

```
$HOME/.local/state/datamile/instance.lock
```

- The parent directory is owned by the daemon user and has mode `0700`. The
  daemon creates it when missing and applies mode `0700`.
- The file is opened read/write/create with mode `0600` and taken with an
  exclusive non-blocking file lock.
- On acquisition the file is truncated and holds the process id as decimal
  text. A failure to truncate, write, or flush the file fails acquisition
  with the IO error and the lock path.
- A busy lock reports `another datamile holds the instance lock (<path>):
  <holder>`, where the holder is `pid <n>` for a readable PID file, else the
  PID read or parse failure with the lock path.

The instance lock is the one-daemon rule. The daemon opens the local control
socket defined in `wire/control.md` after acquiring the lock, for local CLI
requests.

## Shutdown

The server ends on its shutdown signal or on a fatal lock error. A thread that
finds a poisoned lock returns the poison error to its caller. The server treats
any poison error from a lock inside the daemon process as fatal. It logs the
failing lock and exits with status 1 without the graceful shutdown sequence. A
fatal lock error during startup logs the failing lock and fails the command
with status 1. For example, a poisoned `LogicEngine` lock
(`engine/runtime.md`) or self-write set lock (`library/storage.md`) ends the
daemon and leaves exit status 1.

Shutdown stops accepting new HTTP and
control connections and stops the watcher. It closes every open control
connection and waits for in-flight HTTP requests, control requests, Actions,
reload, and update work to end. It then unlinks the control socket, stops the active MPD
run and MPD tasks, releases the instance lock last, and returns success. A
graceful end publishes no session frame.
When a configuration reload resolves a different bind address, the server
logs `bound address changed from <old> to <new>; stopping so the next
start binds it` and requests shutdown.

## Request guard and CORS

Every `POST`, `PUT`, and `DELETE` request under `/api/` passes the guard:

- The `Host` header must be valid UTF-8 and name an allowed host.
- An `Origin` header, when present, must carry an allowed host after `://`
  with an optional port.
- A refused request answers 403 with `{"error": "<message>"}`.

An allowed host is one of:

- `localhost`, any case.
- A loopback IP address.
- Any address in `192.168.0.0/16`.
- The configured bind IP address.
- An entry of `server.allowed_origins`.

Hostnames match case-insensitively. IPv6 brackets and ports are stripped
before matching. `GET` routes and `/ws` do not pass the guard.

CORS allows any method, `content-type` headers, and any origin the same
allowed-host rule accepts.

## System routes

Every route answers handler errors as JSON `{"error": "<message>"}`. A
request body extracted as `Json<T>` uses the standard JSON rejection codes:
missing or non-JSON content type is 415, malformed JSON is 400, a wrong shape
or missing field is 422. `POST /api/x` maps its JSON rejections differently;
see `config/actions.md`.

### `POST /api/reload`

Reloads the configuration. No request body is read.

- On success: inside the server commit gate, swap the configuration, Lua VM,
  Logic units, chunks, bitmaps, and index together, and apply the MPD
  reconcile rule from `playback/mpd.md` to the new configuration. Then clear
  the last reload error, advance the revision, publish `CONFIG_UPDATE`, the
  View frames, and a session frame when the session changed, and answer 200
  `{"status": "ok"}`.
- On failure: keep the previous configuration, VM, index, MPD run, sample,
  and session active, record the reload error for the control-session check,
  log it, and answer 500 with the error text.
- A changed bind address requests shutdown after the response.

A reload runs no update pass.

### Server commit gate

One server commit gate orders Actions, control sessions, update passes, and
reload commits. An Action, an open control session, and an update pass hold
the read side for their whole life. A control `update` request waits for the
update pass slot. When the slot is free, the request takes the read side for
its reload-error and `config_path` checks and its whole run. A reload holds
the write side while it installs the new configuration, VM, Logic state,
Entity index, and MPD service state, and while it builds the publish payload.
An Action therefore sees one configuration and its matching MPD service from
start to end. A control `update` pass checks reload error and `config_path`
and runs on one configuration and VM from its start through its publish. A
failed reload releases the gate with the previous state intact. Applying the
MPD reconcile rule changes no Entity record or Lock. A `music_directory` change
updates only the MPD service translation base.

### `POST /api/reset`

Rebuilds the Entity index from the Lock files on disk without running
discovery or compiling. It evaluates Logic for every scanned Entity in one
batch, creates a new index, upserts every Entity, and swaps the index on
success. The first upsert error aborts the reset and keeps the old index.

On success it logs the Entity count and the rebuild time, advances the
revision, sends `CONFIG_UPDATE` to every socket, and answers 200
`{"status": "ok"}`. No request body is read. A rebuild failure answers
500.

## Update event stream

One update pass runs at a time. A pass waits for the update slot and then
runs with its scope, force mode, worker count, and one Update callback. The
callback receives each Update event in emission order. Waiting passes take
the slot in arrival order. A pass never merges with another waiting request.

Startup and watcher passes use a callback that calls `log_event`. A control
`update` request uses a callback that calls `log_event` and hands
`encode_line` to the connection writer. A control request runs an all-root
pass.

Each event is one JSON line tagged by `event`:

| Event | Fields |
| --- | --- |
| `started` | `discovered`, `dirty` |
| `added` | `media_type`, `id`, `dir` |
| `updated` | `media_type`, `id`, `dir` |
| `unchanged` | `media_type`, `id`, `dir` |
| `removed` | `media_type`, `dir` |
| `failed` | `media_type`, `dir` or null, `error` |
| `finished` | `discovered`, `added`, `updated`, `unchanged`, `removed`, `failed` |

- A pass sends `started` first, then the root outcomes, then the `removed`
  events, then `finished` last.
- `started.discovered` is the number of Entity roots in the pass scope.
  `started.dirty` is the number of those roots selected to compile by scope,
  state, and force mode. An `UpdateScope::Removal` pass reports both as zero.
- The pass emits one root outcome event for every root in its pass scope in
  discovery order: `added`, `updated`, `unchanged`, or `failed`. A clean root
  emits `unchanged`.
- Each per-Entity failure emits one `failed` event with that Entity's
  `media_type`. Its `dir` is the Entity dir when one exists, else null.
- `removed` events follow the root outcomes, ordered by `media_type` then
  `dir`.
- A failure that stops a started pass before it produces a result emits one
  `failed` event with `media_type: "-"`, `dir: null`, and the error.
- `finished` closes every pass, including a failure. `finished.discovered`
  equals `started.discovered`. `finished.added`, `updated`, `unchanged`,
  `removed`, and `failed` equal the number of matching event lines in the
  stream.
- A failure before a pass starts is an error object on a control connection.
  It starts no event stream and emits no `failed` or `finished` event.
- A control event stream writes through a queue that never blocks the pass.
  The writer sends the events of one pass in emission order. Socket
  backpressure delays the writer and not the pass.
- A control connection closes after the writer sends `finished`, on a write
  failure, on client close, or on daemon shutdown. The pass continues and logs
  every event.

For example, a pass with two failed Entities sends:

```json
{"event":"started","discovered":2,"dirty":2}
{"event":"failed","media_type":"album","dir":"/music/A","error":"bad hook"}
{"event":"failed","media_type":"album","dir":"/music/B","error":"bad hook"}
{"event":"finished","discovered":2,"added":0,"updated":0,"unchanged":0,"removed":0,"failed":2}
```

When a pass changes the index or a Facet value list, the server advances
the revision and publishes the socket update frames; see `wire/ws.md`.
A pass with no change publishes nothing and advances no revision.

## Watcher

The watcher observes filesystem events and turns them into a config
reload or an update pass.

- Watched paths: the configuration directory and every discovered init
  directory recursively; the parent directory of each external dependency
  non-recursively; the parent directories of external files referenced by
  indexed Entities non-recursively.
- Only modify, create, and remove events arrive. A recursive watch wins
  over a non-recursive watch on the same path.
- On an event the watcher waits 100 ms, drains the queued paths, sorts and
  deduplicates them, and classifies the batch. It then refreshes the
  watch set.
- A path under the configured `storage.cache` root is ignored before
  classification.
- A path in the self-write set is dropped before classification.
- A batch that still holds no path is ignored.

Classification:

1. A path inside a dependency list or under the configuration directory
   requests a configuration reload.
2. A path whose stat matches the recorded state of every media root is
   ignored.
3. A path matching an indexed external dependency selects that Entity.
4. A changed file under a media root selects its Entity root.
5. A removed path asks for the `UpdateScope::Removal` scope defined in
   `engine/update.md`.
6. Otherwise the pass covers the selected Entity keys.

A reload runs the same path as `POST /api/reload`. An update pass runs with
`ForceMode::Preserve` and publishes like any other pass.

## Boundaries

- `config/config.md` owns configuration keys, defaults, and the guard's
  `allowed_origins` and `server.host` inputs.
- `wire/http.md` owns the read-route table, including `GET /api/init`.
- `wire/ws.md` owns socket frames, the revision rule, and frame ordering.
- `engine/update.md` owns pass scope, dirty selection, atomic publish,
  Update event text, `log_event`, and `encode_line`.
- `library/compile.md` owns the state files and the dirty predicate.
- `library/storage.md` owns atomic writes and the self-write set.
- `clients/cli.md` owns the CLI commands.
- `wire/control.md` owns the control socket, the configuration session
  lease, the configuration digest, and the control RPC methods.
- `playback/mpd.md` owns the MPD service, runs, and reconcile rule. This
  document owns the commit gate and the server startup, reload, and shutdown
  steps that apply the rule.
