# The Daemon process

The Daemon loads the configuration, builds the Entity index, serves HTTP, `/ws`,
and the local control socket, and watches the filesystem. This page describes
startup, shutdown, configuration reload, the commit gate, the Update event
stream, and watcher classification. The HTTP route table is in the
[README](README.md).

## Startup

1. Acquire the instance lock. A busy lock fails the start.
2. Load the configuration and discovery, then create the cache root and the
   object cache directory.
3. Scan Lock files on disk, evaluate Logic for every Entity in one batch, and
   build the Entity index. The first Entity upsert error fails startup.
4. Apply the MPD reconcile rule from the Off state to the loaded configuration.
5. Run one full Update pass over every root in preserve mode. A pass failure
   is logged and startup continues.
6. Start the watcher and complete its initial watch sync.
7. Create the control socket, bind the HTTP listener, and begin serving.

The listener accepts only after the index is built, the first Update pass has
run, the MPD service is installed, and the watches are active. The control
socket serves requests after the same steps complete.

## Shutdown

The Daemon stops on its shutdown signal. It stops accepting new HTTP and
control connections and stops the watcher. It closes every open control
connection and waits for in-flight HTTP requests, control requests, Actions,
reloads, and Update work to end. It then unlinks the control socket, stops the
active MPD run, releases the instance lock, and returns success.

A configuration reload that resolves a different bind address logs
`bound address changed from <old> to <new>; stopping so the next start binds it`
and requests shutdown.

## Configuration reload

The watcher starts every configuration reload. A reload reads the configuration
again and runs no Update pass.

- On success: inside the commit gate, the Daemon swaps the configuration, Lua
  VM, Logic units, chunks, bitmaps, and Entity index together. It applies the
  MPD reconcile rule to the new configuration. It then clears the last reload
  error, advances the revision, and publishes `CONFIG_UPDATE`, the View frames,
  and a session frame when the session changed.
- On failure: the previous configuration, Lua VM, Entity index, MPD run,
  sample, and session stay active. The Daemon records the reload error for the
  control session check and logs it.

A bind change requests shutdown.

## Commit gate

One commit gate orders Actions, control sessions, Update passes, and reload
commits.

- An Action, an open control session, and an Update pass hold the read side for
  their whole life.
- A reload holds the write side while it installs the new configuration, Lua
  VM, Logic state, Entity index, and MPD service state, and while it builds the
  publish payload.
- A control `update` request waits for the Update pass slot. When the slot is
  free, the request takes the read side for its reload-error and `config_path`
  checks and its whole run.

An Action therefore sees one configuration and its matching MPD service from
start to end. A failed reload releases the gate with the previous state intact.

## Update event stream

One Update pass runs at a time. A pass waits for the Update pass slot and then
runs with its scope, force mode, worker count, and one Update callback. Waiting
passes take the slot in arrival order. A pass never merges with another waiting
request.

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

- A pass sends `started` first, then the root outcomes, then any state record
  failure events, then the `removed` events, then `finished` last.
- `started.discovered` is the number of Entity roots in the pass scope.
  `started.dirty` is the number of those roots selected to compile. An Update
  pass with the removal scope reports both as zero.
- Each root in the pass scope emits one outcome event in discovery order:
  `added`, `updated`, `unchanged`, or `failed`. A clean root emits `unchanged`.
- Each per-Entity failure emits one `failed` event with that Entity's
  `media_type`. Its `dir` is the Entity dir when one exists, else null.
- A root whose state entry write fails after the Entity index accepts the pass
  keeps its root outcome and emits one more `failed` event after the root
  outcomes and before the `removed` events. The old state entry stays, so the
  next preserving pass retries the root.
- `removed` events follow the root outcomes, ordered by `media_type` then
  `dir`.
- A failure that stops a started pass before it produces a result emits one
  `failed` event with `media_type: "-"`, `dir: null`, and the error.
- `finished` closes every pass, including a failure. Its counts equal the
  matching event lines in the stream.
- A failure before a pass starts is an error object on a control connection.
  It starts no event stream and emits no `failed` or `finished` event.

A control connection closes after the writer sends `finished`, on a write
failure, on client close, or on Daemon shutdown. The pass continues and logs
every event.

When a pass changes the index or a Facet value list, the Daemon advances the
revision and publishes the socket update frames. A pass with no change
publishes nothing and advances no revision.

## Watcher

The watcher observes filesystem events and turns them into a configuration
reload or an Update pass.

- Watched paths: the configuration directory and every discovered Init
  directory recursively; the parent directory of each external dependency
  non-recursively; the parent directories of external files referenced by
  indexed Entities non-recursively.
- Only modify, create, and remove events arrive. A recursive watch wins over a
  non-recursive watch on the same path.
- On an event the watcher waits 100 ms, drains the queued paths, sorts and
  deduplicates them, and classifies the batch. It then refreshes the watch set.
- A path under the configured `storage.cache` root is ignored before
  classification.
- A path in the self-write set is dropped before classification.
- A batch that still holds no path is ignored.

Classification:

1. A path inside a dependency list or under the configuration directory
   requests a configuration reload.
2. A path whose stat matches the recorded state of every Media root is
   ignored.
3. A path matching an indexed external dependency selects that Entity.
4. A changed file under a Media root selects its Entity root.
5. A removed path selects the removal scope.
6. Otherwise the pass covers the selected Entity keys.

A configuration reload follows `## Configuration reload`. An Update pass runs in
preserve mode and publishes like any other pass.
