# `datamile-domain`

`datamile-domain` builds the media engine: one `init.lua`, the media roots it
declares, discovery, the compile pass, the state files, and the watcher.

The crate depends on `datamile-cache`, `datamile-fs`, `datamile-images`,
`datamile-lock`, `datamile-logic`, `datamile-stdlib`, and `datamile-mpd`.

Two rules shape the whole crate:

- It is fully synchronous. It has no `tokio` and no HTTP. A caller runs it on a
  blocking thread.
- It never builds a `LogicEngine`. It produces and consumes logic types and
  returns typed records. The server owns the entity index.

The crate sets the execution working directory for each Lua scope:

| Scope | Execution working directory |
| --- | --- |
| `init.lua` and configuration chunks | canonical configuration directory |
| Media root `select` | canonical Init directory |
| Compile hooks, Node `select`, and Image hooks | canonical Entity dir |
| Logic hooks | canonical configuration directory |
| Interface run | canonical configuration directory |
| Action run | caller-supplied directory |

## `d.config`

```rust
pub struct DomainConfig {
    pub storage: StorageConfig,
    pub server: ServerConfig,
    pub mpd: MpdConfig,
    pub compiler: CompilerConfig,
}
```

The whole surface of `d.config`. The type rejects an unknown key, so a typo
fails the load instead of being carried along unused.

### `StorageConfig`

The `storage` block of `DomainConfig`. The type is not exported by name. Read it
through `DomainConfig::storage`.

```rust
pub struct StorageConfig {
    pub cache: String,
}
```

| Field | Default |
| --- | --- |
| `cache` | `~/.cache/datamile` |

An empty value takes the default, expanded. Any other value resolves against the
config directory through `datamile_fs::resolve_path`.

### `ServerConfig`

```rust
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub allowed_origins: Vec<AllowedOrigin>,
}

impl ServerConfig {
    pub fn validate(&self) -> Result<(), String>;
}
```

| Field | Default |
| --- | --- |
| `host` | `"127.0.0.1"` |
| `port` | `8000` |
| `allowed_origins` | empty |

`validate` checks that `host` parses as an IP address, because the server binds
it as one.

```rust
pub const DEFAULT_PORT: u16 = 8000;
pub fn default_port(configured: u16) -> u16;
```

A configured port of `0` means "use the default". The function returns `8000`
for `0` and the configured value otherwise.

### `CompilerConfig`

The `compiler` block of `DomainConfig`. The type is not exported by name. Read
it through `DomainConfig::compiler`.

```rust
pub struct CompilerConfig {
    pub jobs: Option<usize>,
}
```

`jobs` is the number of compile workers. `None` means the available parallelism.

### `AllowedOrigin`

```rust
pub enum AllowedOrigin {
    Host(String),
    Cidr(IpAddr, u8),
}

impl AllowedOrigin {
    pub fn allows(&self, ip: IpAddr) -> bool;
}
```

One parsed `server.allowed_origins` entry. A hostname is compared against a
request host. An address or CIDR block is compared against a request IP.
Parsing happens once at config load.

Text forms accepted by `FromStr`:

| Text | Meaning |
| --- | --- |
| `music.example` | a hostname |
| `10.0.0.5` | one IPv4 address, prefix 32 |
| `192.168.0.0/16` | an IPv4 block |
| `[::1]` | one IPv6 address, prefix 128 |
| `fd00::/8` | an IPv6 block |

Rules:

- An empty entry is an error.
- A prefix above the address width is an error.
- A hostname holds only ASCII letters, digits, `.`, `-`, and `_`.
- A port never belongs in an entry. The request guard strips request ports
  before it compares.

`allows` is true only for a `Cidr` entry that holds `ip`. A hostname matches no
address, because a hostname needs a DNS lookup the guard does not do. A prefix
wider than the address width matches nothing, so a hand-built value cannot mean
"every address".

`Display` prints a bare address when the prefix covers the whole address, so
`10.0.0.5/32` reads back as `10.0.0.5`.

### Actions and interfaces

```rust
pub type ActionNames = BTreeSet<String>;

pub struct ActionTarget {
    pub media: String,
    pub id: String,
    pub steps: Option<Steps>,
}

pub struct ResolvedActionTarget {
    pub media: String,
    pub id: String,
    pub steps: Option<Steps>,
    pub lock_index: usize,
}

pub struct ActionTargets {
    pub locks: Vec<LockFile>,
    pub targets: Vec<ResolvedActionTarget>,
}

pub enum ActionLock {
    Lock(LockFile),
    Bytecode(BytecodeChunk),
}

pub struct ActionInput {
    pub locks: Vec<ActionLock>,
    pub targets: Vec<ResolvedActionTarget>,
    pub options: Vec<String>,
    pub isatty: bool,
}

pub struct InterfaceDef {
    pub label: String,
    pub description: Option<String>,
}
```

- `ActionNames` is the set of declared Action names.
- `ActionTarget` is one request target. `steps` is optional; omitted and `[]`
  both select the whole Entity object.
- `ResolvedActionTarget` adds the 1-based `lock_index` into the `locks` list.
- `ActionTargets` is the `execute: false` answer: each lock once, and every
  target in request order with duplicates kept.
- `ActionLock` is one lock source: typed locks from a delegated response, or the
  Entity's full-lock bytecode chunk for a daemon run.
- `ActionInput` is one run: the locks, the targets, the options, and the terminal
  flag.

## Loading

```rust
pub fn resolve_config_path(flag_dir: Option<&Path>) -> anyhow::Result<PathBuf>;
```

Finds the `init.lua` to run from the `--config` directory, or from
`~/.config/datamile` when no flag is given.

- The selected directory is canonicalized.
- The directory must exist and hold `init.lua` as a regular file or a symlink to
  a regular file. `config_path` is `<dir>/init.lua`, with `<dir>` canonicalized
  and the final `init.lua` name kept.
- An explicit directory that does not resolve is an error, never a fallback.
- There is no working-directory search.

```rust
pub struct ConfigOnly {
    pub vm: MediaVm,
    pub config: DomainConfig,
    pub interfaces: HashMap<String, InterfaceDef>,
}

pub fn load_config_only(config_path: &Path) -> anyhow::Result<ConfigOnly>;
pub fn load_config_only_matching_digest(
    config_path: &Path,
    expected_digest: &str,
) -> anyhow::Result<ConfigOnly>;
```

Loads `init.lua` only. It runs no discovery and no schema check, because a
command that can delegate to a running daemon needs nothing more.

```rust
pub struct DiscoveredStandalone {
    pub vm: MediaVm,
    pub state: MediaState,
    /* the evaluated config and dependencies are crate-private */
}

pub fn load_discovered(config_path: &Path) -> anyhow::Result<DiscoveredStandalone>;
```

Loads `init.lua`, validates the media schema (Phase 0), and discovers every root
(Phase 1). It touches no shared lock, so a reload can run it in a blocking task
before it swaps anything. The first discovery failure is returned as an error.

```rust
impl DiscoveredStandalone {
    pub fn run_update(
        &self,
        force: ForceMode,
        jobs: Option<i64>,
        on_event: &dyn Fn(&UpdateEvent),
    ) -> anyhow::Result<PassResult>;
}
```

Runs one local update pass over the discovered roots and calls the callback
for every Update event. It emits the closing `Finished` event too, so a CLI
reads the counts from one place.

## Compile

```rust
pub struct CompiledRoot {
    pub dir: PathBuf,
    pub lock: LockFile,
    pub lock_json: Arc<str>,
    pub dependencies: Vec<PathBuf>,
    pub modified: bool,
    pub lock_stat: FileStat,
}

pub fn compile_root(
    engine: &MediaVm,
    media_type: &str,
    root_dir: &Path,
    cache_root: &Path,
    active_writes: Option<&SelfWrites>,
) -> anyhow::Result<CompiledRoot>;

pub fn preview_root(
    engine: &MediaVm,
    media_type: &str,
    root_dir: &Path,
    cache_root: &Path,
) -> anyhow::Result<Arc<str>>;
```

`compile_root` compiles one canonical Entity dir and writes its Lock when bytes
change. `preview_root` returns the same Lock text without writing the Lock or a
state entry. Compile runs with the canonical Entity dir as the Lua execution
working directory. Hook output paths for Locations and Image sources must be
absolute after `~` expansion; the compiler canonicalizes them before storing.

## `MediaVm`

```rust
pub struct MediaVm { /* the Lua VM is private */ }

impl MediaVm {
    pub fn execute_interface(&self, name: &str, ctx: &serde_json::Value) -> anyhow::Result<()>;
    pub fn execute_action_with_host(
        &self,
        name: &str,
        input: &ActionInput,
        host: Option<&Arc<dyn MpdHost>>,
        working_dir: &Path,
    ) -> anyhow::Result<()>;
    pub fn evaluate_logic_chunks(
        &self,
        media_type: &str,
        read_chunks: &BTreeMap<String, BytecodeChunk>,
    ) -> anyhow::Result<EvaluatedEntity>;
    pub fn evaluate_facet_values(
        &self,
        observed: &HashMap<String, Vec<String>>,
    ) -> anyhow::Result<HashMap<String, Vec<String>>>;
    pub fn build_read_chunks(
        &self,
        media_type: &str,
        raw_json: &str,
        read_locators: &BTreeMap<String, Steps>,
    ) -> anyhow::Result<BTreeMap<String, BytecodeChunk>>;
    pub fn execute_eval(
        &self,
        code: &str,
        host: &Arc<dyn MpdHost>,
        working_dir: &Path,
    ) -> anyhow::Result<()>;
}
```

The one Lua host. It owns the `mlua::Lua` privately: nothing outside the crate
can touch a Lua type.

A caller never builds a `MediaVm`. `load_config_only`, `load_discovered`, and
`MediaEngine::load` return one.

- `execute_action_with_host` runs one action once over every target in `input`
  with `working_dir` as the execution working directory. It builds
  `ctx = { targets, options, isatty }`, turns each lock source into one Lua
  table per distinct Entity, shares that table across its targets, and sets
  `value` to `d.get(lock[media], steps)`. A bytecode lock is loaded and called
  fresh for each run. It installs the `d.mpd` table around the call and removes
  the table before it returns. The table exists only during the Action call.
  An unknown name or a missing `run` function is an error that names the entry.
- `execute_interface` runs one interface with the canonical configuration
  directory as its execution working directory.
- `execute_eval` runs one Lua chunk with `working_dir` as the execution working
  directory.
- `evaluate_logic_chunks` loads the Entity's read chunks, calls them per read,
  and returns the typed result. A malformed chunk fails that Entity.
- `evaluate_facet_values` runs each Facet `values` hook once over the observed
  facet values and returns the ordered lists.
- `build_read_chunks` builds read chunks for the given locators from the stored
  Lock text.

One VM belongs to one thread. It is not `Send`.

## Playback and `d.mpd`

```rust
pub trait MpdHost: Send + Sync {
    fn session(&self) -> Result<SessionObject, String>;
    fn call(&self, call: MpdCall) -> Result<(), String>;
}
```

The seam behind `d.mpd` during one Action or `eval` call. The server supplies
the daemon MPD service. The CLI supplies a host for its own local service.

- `session` builds the current session object for `d.mpd.session()`. It reads
  the service view and returns `Disabled` or `Unavailable` for lifecycle
  states.
- `call` runs one `d.mpd` command and waits for its result. A failed call
  returns a message that names the operation.

The crate installs the `d.mpd` table only while one Action or `eval` call runs.
The function set and argument rules are in [../config/mpd.md](../config/mpd.md).

```rust
pub enum SessionObject {
    Disabled,
    Unavailable,
    Player(PlayerSession),
}

pub struct PlayerSession {
    pub state: PlayerState,
    pub volume: u8,
    pub repeat: bool,
    pub random: bool,
    pub single: SingleMode,
    pub consume: bool,
    pub crossfade: f64,
    pub elapsed: f64,
    pub duration: Option<f64>,
    pub current: Option<SessionCurrent>,
    pub items: Vec<SessionItem>,
}

pub struct SessionCurrent {
    pub position: usize,
    pub id: u64,
}

pub struct SessionItem {
    pub id: u64,
    pub position: usize,
    pub path: String,
    pub duration: Option<f64>,
    pub tags: BTreeMap<String, Vec<String>>,
    pub owners: Vec<OwnerTarget>,
}
```

The session object is the `mpd` field of a full `SESSIONS` socket frame and
the value of `d.mpd.session()`. It is always an object with a `state` tag.
`Disabled` and `Unavailable` carry only that tag. `SESSIONS_DELTA` carries a
partial player object against the previous session frame on the socket.

```rust
pub fn build_session(
    sample: &MpdSample,
    music_directory: &Path,
    now: Instant,
    path_owners: &HashMap<PathBuf, Vec<OwnerTarget>>,
) -> anyhow::Result<SessionObject>;
```

`build_session` projects one raw MPD sample into one session object. It
computes `elapsed` at `now`, translates each local MPD URI with
`music_directory`, and looks up each path in `path_owners`. A remote URL stays
as MPD reports it and has an empty owner list. The session shape is in
[../web/playback.md](../web/playback.md).

## `MediaEngine`

```rust
pub struct MediaEngine { /* the shared slot and the config path */ }

impl MediaEngine {
    pub fn new(config_path: PathBuf) -> Self;
    pub fn shared(&self) -> Arc<MediaShared>;
    pub fn load(&self) -> anyhow::Result<(ConfigSnapshot, MediaVm)>;
    pub fn prepare_load(&self) -> anyhow::Result<(ConfigSnapshot, MediaVm)>;
    pub fn install_state(&self, state: &MediaState);
    pub fn state(&self) -> anyhow::Result<MediaState>;
    pub fn scan_locks<'a>(
        &self,
        vm: &'a MediaVm,
    ) -> anyhow::Result<impl Iterator<Item = ParsedEntity> + 'a>;
    pub fn ingest<'a>(
        &self,
        outcome: &'a PassOutcome,
    ) -> anyhow::Result<impl Iterator<Item = ParsedEntity> + 'a>;
    pub fn commit_pass(
        &self,
        outcome: &PassOutcome,
        on_event: &dyn Fn(&UpdateEvent),
    ) -> anyhow::Result<StateCommit>;
    pub fn drop_state_entries(&self, media_type: &str, dirs: &[&Path]) -> anyhow::Result<()>;
    pub fn extra_watch_dirs(&self) -> anyhow::Result<(Vec<PathBuf>, Vec<PathBuf>)>;
    pub fn resolve_watch(
        &self,
        paths: &[PathBuf],
        config_dir: &Path,
        dependencies: &HashSet<PathBuf>,
        indexed: &BTreeSet<EntityKey>,
        vm: &MediaVm,
    ) -> WatchOutcome;
}
```

The concrete engine. It knows nothing about HTTP, WebSocket payloads, or the
entity index.

`open_logic_vm(config_path)` opens a config-only `MediaVm` for a logic
evaluation pass.

- `new` stores the `init.lua` path. A reload re-reads exactly this file.
- `shared` returns the shared slot that holds the loaded state and the external
  index. The type is opaque. Keep the `Arc` and pass it back.
- `load` re-reads the config, re-runs discovery, and swaps the media state. It
  returns the snapshot and the VM that already evaluated `init.lua`. The caller
  keeps that VM for logic, discovery, and actions, so the config runs once.
- `install_state` installs one prepared media state and rebuilds the external
  index.
- `state` returns the state the last load installed. It fails when nothing is
  loaded.
- `scan_locks` parses every lock on disk, one at a time, and builds its
  bytecode chunks on `vm`. A missing or unreadable lock is skipped: a lock is
  never an input. The iterator owns its state, so only one parsed lock exists
  after each step.
- `ingest` parses the locks one pass compiled. It checks every schema before it
  builds the iterator, so the entity index never takes half a pass and then
  stops.
- `commit_pass` writes the state entries and external index changes of one
  accepted pass. Call it only after the entity index accepts every record.
- `drop_state_entries` forgets the state of roots the entity index refused. A
  kept entry is trusted as clean, so the next pass must compile them again.
- `extra_watch_dirs` returns `(recursive, non-recursive)` extra targets: the
  parent directories of external dependencies. Nothing is recursive today.
- `resolve_watch` returns the typed outcome for one batch of filesystem
  events.

### `ConfigSnapshot`

```rust
pub struct ConfigSnapshot {
    pub server: ServerConfig,
    pub config_digest: String,
    pub dependencies: Vec<PathBuf>,
    pub interfaces: HashMap<String, InterfaceDef>,
    pub actions: ActionNames,
    pub manifest: LogicManifest,
    pub state: MediaState,
}
```

Everything one config load resolves, in one place. `server.port` is already
resolved. `config_digest` is the digest of the committed configuration
directory. `dependencies` holds every file the config read plus `init.lua`
itself.

## `MediaState`

```rust
pub struct MediaState {
    pub config_path: PathBuf,
    pub cache_root: PathBuf,
    pub roots: Vec<DiscoveredRoot>,
    /* the manifest, the mpd block, and the job count are crate-private */
}

impl MediaState {
    pub fn discover(&self, vm: &MediaVm) -> anyhow::Result<Discovery>;
    pub fn config_dir(&self) -> &Path;
    pub fn media_types(&self) -> &[String];
    pub fn mpd(&self) -> &MpdConfig;
    pub fn compiler_jobs(&self) -> Option<usize>;
}
```

Everything loaded from `init.lua` plus the discovered roots. The type is
`Clone`, so a caller can hold a copy.

- `config_path` is canonical once the engine loaded it. `GET /api/identity`
  reports this path and every CLI compares it.
- `discover` runs `select` for every declared root on a caller-supplied VM.
- `media_types` returns the declared media types in declaration order.

## Discovery

```rust
pub struct DiscoveredRoot {
    pub media_type: String,
    pub init: PathBuf,
    pub dir: PathBuf,
}

pub struct Discovery {
    pub roots: Vec<DiscoveredRoot>,
    /* failures are crate-private */
}
```

- `init` is the canonical init directory.
- `dir` is the canonical entity directory.
- A media root that fails on its own is listed in `failures` instead of
  aborting the pass. The first failure becomes an error at load time.

Two rules apply to a discovered set:

- Root entities of one media type cannot nest, so every file belongs to at most
  one root entity of that type.
- Nesting across media types is allowed. A film entity can hold its soundtrack
  album entity.

## State entries

```rust
pub struct FileStat {
    pub mtime: u128,
    pub size: u64,
}

impl FileStat {
    pub fn read(meta: &std::fs::Metadata) -> std::io::Result<Self>;
}

pub struct RootState {
    pub files: BTreeMap<PathBuf, FileStat>,
    pub lock_stat: Option<FileStat>,
}

pub type RootStates = BTreeMap<PathBuf, RootState>;

pub fn load_state(path: &Path) -> anyhow::Result<RootStates>;
pub fn save_state(states: &RootStates, path: &Path) -> anyhow::Result<()>;
```

One root entity's fingerprint: its walked files plus the external files it read.

- A path outside the entity directory is an external dependency.
- Compiled locks are skipped by the walk. A lock is an output, so it never
  fingerprints an entity.
- `lock_stat` is the stat of `<dir>/<media_type>.lock.json` at the end of the
  last pass. `None` means the entry predates lock tracking, so the root
  recompiles once after an upgrade.

`load_state` returns an empty map for a missing file. An unparsable file is an
error, because treating it as empty reports every root entity as removed.

`save_state` writes atomically, sorted, and skips the write when the bytes
already match.

A root is dirty when any of these is true:

- it has no state entry,
- the entry has no `lock_stat`,
- the walked set changed,
- an external file changed or vanished,
- the lock is missing or changed on disk.

A pass writes state entries and deletes vanished entries only after the entity
index accepts the pass. A failed ingest leaves the previous state entries in
place, so the next preserving pass compiles and ingests the affected roots
again.

## The update pass

```rust
pub enum ForceMode {
    Force,
    Preserve,
}

pub enum UpdateScope {
    All,
    Removal { paths: HashSet<PathBuf> },
    Entities(BTreeSet<EntityKey>),
}
```

- `ForceMode::Force` recompiles every root. `Preserve` compiles only dirty
  roots. `From<bool>` maps `true` to `Force`.
- `UpdateScope` is what a pass covers: every root, a removal scope over
  vanished and affected directories, or explicit Entity keys. A removal scope
  reports zero `discovered` and zero `dirty` roots.

```rust
pub struct PassResult {
    pub discovered: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub failed: usize,
}

impl PassResult {
    pub const fn ok(&self) -> bool;
}

pub enum PassCompletion {
    Complete,
    Aborted,
}

pub struct PassOutcome {
    pub result: PassResult,
    pub completion: PassCompletion,
    pub changed: BTreeSet<EntityKey>,
    pub removed: Vec<EntityKey>,
    /* the compiled roots are crate-private */
}

pub struct StateCommit {
    pub removed: usize,
    pub failed: usize,
}
```

`ok` is true when `failed` is zero. A command exit status comes from this field,
never from counting received lines.

`completion` is `Aborted` when a failure stopped the pass after it emitted
`Started`. The caller emits `Finished` for the result counts and ingests
nothing.

`changed` holds the entities whose lock bytes changed or that are new. Only
these are broadcast, so a re-verified root stays quiet for clients.

`StateCommit` reports how many removed roots lost their state entry and how
many state writes failed.

### `run_update`

```rust
pub fn run_update(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    discovery: &Discovery,
    scope: &UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    on_event: &dyn Fn(&UpdateEvent),
) -> anyhow::Result<PassOutcome>;

pub fn compile_update(
    shared: &Arc<MediaShared>,
    state: &MediaState,
    discovery: &Discovery,
    scope: &UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    on_event: &dyn Fn(&UpdateEvent),
) -> anyhow::Result<PassOutcome>;
```

`run_update` runs one pass over an already discovered root set and records the
state after compile. It emits `Started` first, then one root outcome per root in
scope in discovery order, including root failures, then `Removed` events
ordered by Media type and Entity dir. The caller emits `Finished` after any
Entity index ingest work.

`compile_update` stops after compile and returns the outcome. A caller that
owns an Entity index ingests and validates the records, then calls
`MediaEngine::commit_pass` to write the state. A failed ingest writes no state
entry, so the next preserving pass retries the roots.

`started.discovered` is the number of roots in scope and `started.dirty` is the
number selected to compile. A clean root emits `Unchanged`.

A failure that stops the pass after `Started` emits one `Failed` event with
media type `-`, no dir, and the error, then returns an aborted outcome.

### `run_local`

```rust
pub fn run_local(
    shared: &Arc<MediaShared>,
    force: ForceMode,
    jobs: Option<i64>,
    on_event: &dyn Fn(&UpdateEvent),
) -> anyhow::Result<PassResult>;
```

Runs one pass in this process, for a CLI that holds the instance lock. The call
is reachable as `datamile_domain::update::run_local`, and `MediaShared` comes
from `MediaEngine::shared`.

The config was loaded moments ago and a load rejects any discovery failure, so
the roots it found are the whole picture. The call reuses them, so `init.lua`
runs once and the library is walked once. The pass covers every discovered
root and emits `Started` and `Finished`.

### Events and shared output functions

```rust
pub enum UpdateEvent {
    Started { discovered: usize, dirty: usize },
    Added { media_type: String, id: String, dir: PathBuf },
    Updated { media_type: String, id: String, dir: PathBuf },
    Unchanged { media_type: String, id: String, dir: PathBuf },
    Removed { media_type: String, dir: PathBuf },
    Failed { media_type: String, dir: Option<PathBuf>, error: String },
    Finished {
        discovered: usize,
        added: usize,
        updated: usize,
        unchanged: usize,
        removed: usize,
        failed: usize,
    },
}

pub fn emit_finished(on_event: &dyn Fn(&UpdateEvent), result: &PassResult);
pub fn emit_whole_pass_failure(
    on_event: &dyn Fn(&UpdateEvent),
    result: &mut PassResult,
    error: &str,
);

pub fn log_event(event: &UpdateEvent);
pub fn encode_line(event: &UpdateEvent) -> String;
```

One typed line of a pass. The JSON form tags each event with `event` in snake
case, so the control stream and the CLI read the same shape.

`Display` renders the human line, for example
`Added album 'saw-85-92' (/music/.../saw-85-92)`.

`log_event` writes the event through the `log` facade. `Failed` uses error,
`Unchanged` uses debug, and every other event uses info. `encode_line` returns
one JSON line without a trailing newline. `emit_finished` and
`emit_whole_pass_failure` share the closing and whole-pass failure events
between the CLI and the server.

## The watcher

```rust
pub enum WatchOutcome {
    Ignore,
    ReloadConfig,
    RunUpdate(UpdateScope),
}
```

What one batch of filesystem events asks the caller to do.

- `Ignore` means nothing indexed was touched, or every path was this process's
  own write.
- `ReloadConfig` means a config dependency changed. Locks are rebuilt only by an
  explicit forced update, because most config edits never touch a compile hook.
- `RunUpdate` carries the scope to run. A batch that removed an entity asks
  for a removal scope, so the pass can report the removal.

## Preview

```rust
pub fn preview_root(
    engine: &MediaVm,
    media_type: &str,
    root_dir: &Path,
    cache_root: &Path,
) -> anyhow::Result<Arc<str>>;
```

Compiles one root and returns the lock text without writing it. A CLI uses it to
show what a compile produces.

## `ParsedEntity`

```rust
pub struct ParsedEntity {
    pub entity: EntityRecord,
    pub images: Vec<ImageUpsert>,
}
```

One entity, ready for the entity index. The record was built from the same
lock, so a caller needs no second parse.

## Concurrency rules

- The engine is synchronous. Call it from one blocking thread.
- `MediaEngine` is safe to share behind an `Arc`, but its `load` and `state`
  calls take the shared slot's lock. A long compile holds no lock: it works on
  the state copy it was given.
- A `MediaVm` stays on the thread that built it.
- The state writer lock is taken for one state file write, never across a
  compile.
