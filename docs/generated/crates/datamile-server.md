# `datamile-server`

The daemon: the HTTP and WebSocket API, the entity index, the Lua actor thread,
the update queue, and the watcher. The crate depends on `datamile-fs`,
`datamile-images`, `datamile-lock`, `datamile-logic`, `datamile-domain`, and
`datamile-mpd`.

This crate runs the daemon on a Tokio async runtime. The media engine is
synchronous, so every engine call runs on a blocking thread.

The HTTP and WebSocket contract is documented in `../web/`. This page documents
the Rust API.

## Starting a daemon

```rust
pub struct Server { /* the shared server state */ }

impl Server {
    pub async fn load(config_path: PathBuf) -> anyhow::Result<Self>;
    pub async fn run(self) -> anyhow::Result<()>;
    pub async fn run_on(self, listener: tokio::net::TcpListener) -> anyhow::Result<()>;
    pub fn shutdown(&self) -> ShutdownSignal;
}

pub async fn run(config_path: PathBuf) -> anyhow::Result<()>;
```

`load` does every startup step that must finish before the first request:

1. Start the Lua actor thread and load the config on it.
2. Create the cache directory.
3. Scan every lock on disk into a fresh `LogicEngine` and build its caches.
4. Start the MPD actor, or use `MpdEngine::unavailable()` when `mpd.enabled`
   is `false`.
5. Run the first update pass over everything. Existing state is kept.
6. Start the watcher.

`run` binds `server.host:server.port` and serves. `run_on` serves on a caller's
listener, so a test binds `127.0.0.1:0` and never races for a port.

`run` and `run_on` return `Ok(())` only after a clean shutdown. Returning lets
the caller drop the instance lock and exit.

`shutdown` returns a clone of the stop signal. A caller can request a stop and
await it.

## Playback session pipeline

When MPD is enabled, the server starts one session bridge beside the MPD actor.
The bridge reads each raw `MpdSample` and builds one `SessionObject` with
`build_session`. The build takes the current `mpd.music_directory` and the
Entity index `path_owners` map.

The pipeline publishes one session frame in three cases:

- An MPD sample arrives from a `Player`, `Queue`, or `Options` change or from a
  successful `d.mpd` command. The publish stores the new item owners.
- An index publish (Update pass, Reload, or Reset) rebuilds the item owners
  from the last raw sample. When any item owner list differs from the owners
  of the previous session object, the publish sends one session frame after
  the update and View frames with the same revision and stores the new
  owners. When all owner lists equal, the publish sends no session frame and
  still advances the revision. Only item owners take part in the comparison;
  player fields and elapsed time do not.
- A new socket connects. The socket gets `INIT` and then a full `SESSIONS`
  frame at the current revision.

Each socket keeps the revision of its last session frame as a base. On a later
session change the server builds `SESSIONS_DELTA` from the old session to the
new session. It sends the delta only when the encoded delta is smaller than the
encoded full `SESSIONS` frame. A missing base sends a full frame. `base` can be
less than `revision - 1` because a publish with no session frame still advances
the revision. A delta carries present fields, keeps absent fields, writes
explicit nulls, and replaces the whole `items` array when present.

The MPD actor keeps the last raw sample, and the Entity index keeps the owners.
The full `SESSIONS` frame and `d.mpd.state()` return the same session object.
When MPD is enabled and no raw sample has arrived, both return the empty
stopped session from `SessionObject::empty()`. With MPD disabled, the full
frame carries `mpd: null` and `d.mpd.state()` fails with the disabled error.
See [../web/playback.md](../web/playback.md).

### `client_authority`

```rust
pub fn client_authority(host: &str, port: u16) -> String;
```

The `host:port` a client dials for a daemon bound to `host`.

- A wildcard bind is not a destination, so it becomes loopback: `127.0.0.1` or
  `[::1]`.
- An IPv6 literal is wrapped in brackets.
- An empty host becomes `127.0.0.1`.
- Port `0` becomes `default_port(0)`, which is `8000`.

## The instance lock

```rust
pub struct InstanceLock { /* the locked file */ }

impl InstanceLock {
    pub fn acquire() -> Result<Self, InstanceError>;
    pub fn holder() -> Result<Option<u32>, InstanceError>;
}
```

An exclusive, kernel-held lock for the whole life of the holder. The lock lives
at `~/.local/state/datamile/instance.lock`, resolved from `$HOME` only, so cron,
systemd, SSH, and a desktop session all see one lock.

- `acquire` takes the lock or reports who holds it. Liveness is the lock
  itself. The pid in the file is only there for the error message.
- `holder` answers whether a daemon is live, without keeping the lock. It
  returns the pid when one holds it and `None` when the lock is free.
- The lock file is mode `0600` and its directory is mode `0700`.
- Dropping the value releases the lock.

```rust
pub enum InstanceError {
    Busy { path: PathBuf, holder: String },
    Io { path: PathBuf, source: std::io::Error },
}
```

`Busy` carries a description of the holder, such as `pid 4242`. `Io` covers a
lock path that cannot be created, opened, or locked.

## Identity

```rust
pub struct Identity {
    pub config_path: String,
    pub version: String,
    pub reload_error: Option<String>,
}

impl Identity {
    pub fn check(&self, config_path: &Path, version: &str) -> Result<(), IdentityMismatch>;
}
```

What a daemon says about itself at `GET /api/identity`. A CLI compares it before
it delegates work.

`check` canonicalizes the given config path and compares three things:

1. The canonical config path must equal `self.config_path`.
2. `version` must equal `self.version` exactly.
3. `reload_error` must be `None`.

The error type is `IdentityMismatch`. It is not exported by name, so a caller
matches on the `Display` text or uses the `Err` value as is.

A mismatch has one of three causes:

| Variant | Meaning |
| --- | --- |
| `Config(String)` | the daemon serves another config |
| `Version { running, mine }` | the daemon runs another version |
| `Reload(String)` | the daemon failed its last config reload |

## Shutdown

```rust
pub struct ShutdownSignal { /* a watch channel */ }

impl ShutdownSignal {
    pub fn request(&self);
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<bool>;
    pub async fn wait(&self);
}
```

The stop signal every long-lived task listens to.

- `request` asks every waiter to stop. The request is stored, so a stop asked
  for before anyone waits still reaches the next waiter.
- `subscribe` returns a receiver another task can select on, such as the MPD
  actor.
- `wait` resolves once a stop was requested, now or earlier.

The type implements `Default`, so a test can build one and never request a stop.

## Update requests

```rust
pub struct UpdateRequest {
    pub force: bool,
    pub jobs: Option<usize>,
}

impl UpdateRequest {
    pub fn new(force: ForceMode, jobs: Option<usize>) -> Self;
}
```

One update request, as the HTTP API and the CLI send it.

- The body is closed: `force` and `jobs` are the only fields. An unknown
  field fails 422 naming the field.
- The request covers every discovered root.
- `force` asks for a recompile of every root, even a clean one. Without it,
  only dirty roots compile.
- `jobs` overrides the configured worker count for the pass.
- `new` builds one request and maps `force` to the wire boolean.

## The action API

```rust
pub struct XRequest {
    pub name: String,
    pub targets: Vec<ActionTarget>,
    pub options: Option<Vec<String>>,
    pub execute: bool,
}

pub type XResponse = ActionTargets;
```

The `POST /api/x` body and answer.

- The body is closed: an unknown field or malformed target shape is a `400`.
- `execute` defaults to `true`. A CLI sets it to `false` to receive the resolved
  locks instead of running the action. Every caller gets the same `execute:
  false` response.
- `options` is a string list or `null`; `null` and an omitted field both mean no
  options.
- Every target is checked against the in-memory index, never the file on disk.
  The target shape and Media type check answers `400`, a missing Action or
  Entity is `404`, and an unreadable stored lock is `500`.
- `execute: true` loads and calls each Entity's full-lock bytecode chunk once
  per distinct `(media, id)`, runs the action once, and answers
  `{ "status": "ok" }`.
- `execute: false` loads no bytecode and runs no Lua. It answers `ActionTargets`
  from `raw_json`: each lock once, and every target in request order with its
  optional `steps` and 1-based `lock_index`.

## Re-exports

The crate re-exports the types a caller needs to drive it:

| Re-export | Source |
| --- | --- |
| `EntityKey`, `Step` | `datamile-lock` |
| `ActionInput`, `ActionLock`, `ActionNames`, `ActionTarget`, `ActionTargets`, `ConfigSnapshot`, `ForceMode`, `MediaEngine`, `ResolvedActionTarget`, `UpdateScope`, `default_port` | `datamile-domain` |
| `XRequest`, `XResponse` | this crate's action API |
| `Identity`, `InstanceError`, `InstanceLock` | this crate's instance lock |
| `ShutdownSignal` | this crate's state |
| `UpdateRequest` | this crate's update queue |

A caller that builds a daemon needs only `datamile-server` and its re-exports.

## Thread rules

- The Lua actor owns one `MediaVm` for its whole life. Config reload, discovery,
  watch resolution, and action batches all run on that one thread, so `init.lua`
  runs once per reload instead of once per request.
- The async side never touches a Lua value. It sends one typed command to the
  actor and blocks one blocking task until the answer arrives. The actor never
  calls back into a caller, so a command cannot deadlock on the caller's lock.
- The entity index lives behind one lock. A read takes it briefly and clones
  what it needs.
- A long compile runs on a blocking worker pool with its own per-worker VMs, so
  it never blocks an action. It holds no index lock.
