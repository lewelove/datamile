# Server process and system routes

Owns: startup and shutdown order, the instance lock, system HTTP routes, the update request stream, the request guard and CORS, saved UI state, and watcher classification.
Code homes: crates/datamile-server

The daemon loads the configuration, indexes Entities, serves HTTP and the
socket, and watches the filesystem. This document owns the process
lifecycle, the mutating HTTP routes, the request guard, update streams,
the saved UI state, and the watcher.

## Startup

1. Acquire the instance lock. A busy lock fails the daemon start.
2. Load the configuration and discovery; create the cache root, the
   object cache directory, and the state root.
3. Scan Lock files on disk, evaluate Logic for every Entity in one batch,
   and build the Entity index. The first Entity upsert error fails startup.
4. Read the saved UI state from `<state_root>/state.json`.
5. Start the MPD actor when `mpd.enabled`; otherwise install a no-op MPD
   engine.
6. Run one full update pass (`UpdateScope::All`, `ForceMode::Preserve`).
   A pass error logs `Startup auto-update error` and startup continues.
7. Start the watcher and complete its initial watch sync.
8. Bind the listener and begin serving.

The listener accepts only after the index is built, the first update pass
has run, and the watches are active.

The bind address is `server.host` and `default_port(server.port)`, so a
configured port `0` binds port 8000.

Log lines: `Datamile Server listening on http://<addr>` and, on a
graceful end, `Datamile Server stopped`.

## Instance lock

One daemon per machine holds the instance lock at:

```
$HOME/.local/state/datamile/instance.lock
```

- The parent directory is created with mode `0700`.
- The file is opened read/write/create with mode `0600` and taken with an
  exclusive non-blocking file lock.
- On acquisition the file is truncated and holds the process id as decimal
  text.
- A busy lock reports `another datamile holds the instance lock (<path>):
  <holder>`, where the holder is `pid <n>` or `an unknown process holding
  <path>`.

The instance lock is also the presence check for the daemon. A client
reads the holder and compares the server identity as described in
`clients/cli.md`.

## Shutdown

The server ends on its shutdown signal. The watcher and the MPD tasks end
with it. A graceful end returns success and releases the instance lock.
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

### `POST /api/state`

The body is one JSON object. Shallow-merge its top-level keys into the
saved UI state, write the result as pretty JSON to
`<state_root>/state.json`, and advance the state revision. The response is
200 `{"status": "saved"}`.

- A body that is not an object fails 400 `state must be a JSON object`.
- A saved value that is not an object fails 500.
- A write failure fails 500 and leaves the revision unchanged. The merged
  value is already in server memory, so a later `GET /api/init` shows it.
- The revision advance sends no socket publish. The next `GET /api/init`
  or socket `INIT` carries the new value.

The saved file and write rules are in "Saved UI state" below.

### `POST /api/update`

Request body:

```json
{
  "path": "../library/album",
  "media_type": "album",
  "force": false,
  "jobs": 4
}
```

- `path` selects roots equal to, inside, or above that path, narrowed by
  `media_type` when present.
- `media_type` without `path` selects every root of that Media type.
- With neither field, the pass covers all Media types.
- An undeclared Media type fails 400 with `{"error": "<message>"}` naming the
  Media type.
- An unknown body field fails 400 with `{"error": "<message>"}` naming the
  field.

A path alone can match roots of several Media types. One Entity directory can
hold Locks of two Media types, and a path inside a root selects the root above
it. A path with a Media type names one Entity root. Both fields exist for this
reason.

The handler answers 200 with `Content-Type:
application/x-ndjson; charset=utf-8` and streams one JSON event per line
for the pass. The body is the update event stream described below.

### `POST /api/reload`

Reloads the configuration. No request body is read.

- On success: swap the configuration, Lua VM, Logic units, chunks,
  bitmaps, and index together, clear the last reload error, advance the
  revision and publish `CONFIG_UPDATE`, then answer 200 `{"status": "ok"}`.
- On failure: keep the previous configuration, VM, and index active,
  record the reload error in the server identity, log it, and answer 500
  with the error text.
- A changed bind address requests shutdown after the response.

A reload runs no update pass and does not re-read the saved UI state file.

### `POST /api/reset`

Rebuilds the Entity index from the Lock files on disk without running
discovery or compiling. It evaluates Logic for every scanned Entity in one
batch, creates a new index, upserts every Entity, and swaps the index on
success. The first upsert error aborts the reset and keeps the old index.

On success it logs the Entity count and the rebuild time, advances the
revision, sends `CONFIG_UPDATE` to every socket, and answers 200
`{"status": "ok"}`. No request body is read. A rebuild failure answers
500.

### `GET /api/identity`

Answers 200 with:

```json
{
  "config_path": "/home/user/.config/datamile/init.lua",
  "version": "0.1.0",
  "reload_error": null
}
```

`config_path` is the canonical configuration path. `version` is the
server crate version. `reload_error` is present after a failed reload and
cleared by the next successful reload.

## Update request stream

An update pass processes one request at a time in a single task. An HTTP
request submits a path scope or an all scope. The watcher submits an Entity
key scope, or a path scope for vanished paths. A request that arrives during
a pass becomes one pending request:

- Entity scopes union their keys.
- Path scopes with the same Media type union their paths.
- `force` is true when either request forces.
- A present `jobs` replaces the pending value.
- Streams attach to the pending pass.
- Any disagreement on Media type widens the scope to a full pass: `All`
  with a different or absent Media type, paths with different Media
  types, or a path or Entities scope combined with an All scope of
  another Media type. An All scope with a Media type combined with an
  Entities scope keeps that Media type when every Entity key has it, and
  otherwise widens to a full pass.

A queued request answers 200 immediately; its stream stays open until it
runs.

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

- `finished` closes every pass, including a failure. A failed pass sends
  a `failed` line then a `finished` line with counts and `failed: 1` for
  every attached stream. A failure that happens before a pass starts sends
  `{"event":"failed","media_type":"-","dir":null,"error":"<error>"}`
  then a zero-count `finished` line with `failed: 1`.
- A stream whose consumer stops reading is detached and ends.
- A pass whose `jobs` is invalid fails in the spawned task; the stream
  still receives the two failure lines.

When a pass changes the index or a Facet value list, the server advances
the revision and publishes the socket update frames; see `wire/ws.md`.
A pass with no change publishes nothing and advances no revision.

## Saved UI state

The saved UI state is one JSON value in `<state_root>/state.json`:

- A missing file loads as `{}`.
- An unreadable or unparsable file logs and loads as `{}`.
- A file holding any JSON type loads as that value.

The state root is `storage.state`; `server.host` and the guard do not
apply. The value is returned verbatim as `ui_state` in `GET /api/init` and
the socket `INIT` frame.

`POST /api/state` shallow-merges top-level keys into the saved value and
writes pretty JSON. Nested values replace as a whole. The server invents
no defaults and enforces no schema. The web app's saved keys are in
`clients/web-app/ui.md`.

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
- A path under the configured `storage.cache` or `storage.state` root is
  ignored before classification.
- A path in the self-write set is dropped before classification.
- A batch that still holds no path is ignored.

Classification:

1. A path inside a dependency list or under the configuration directory
   requests a configuration reload.
2. A path whose stat matches the recorded state of every media root is
   ignored.
3. A path matching an indexed external dependency selects that Entity.
4. A changed file under a media root selects its Entity root.
5. A removed path widens the scope to the removed paths and the affected
   Entity directories.
6. Otherwise the pass covers the selected Entity keys.

A reload runs the same path as `POST /api/reload`. An update pass runs with
`ForceMode::Preserve` and publishes like any other pass.

## Boundaries

- `config/config.md` owns configuration keys, defaults, and the guard's
  `allowed_origins` and `server.host` inputs.
- `wire/http.md` owns the read-route table, including `GET /api/init`.
- `wire/ws.md` owns socket frames, the revision rule, and frame ordering.
- `engine/update.md` owns pass scope, dirty selection, and atomic publish.
- `library/compile.md` owns the state files and the dirty predicate.
- `library/storage.md` owns atomic writes and the self-write set.
- `clients/cli.md` owns the CLI commands and the client-side identity
  check.
- `playback/mpd.md` owns the MPD actor that starts with the server.
