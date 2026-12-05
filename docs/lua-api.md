# Datamile Lua API & Media Engine Reference

> **Scope:** Full API reference for `d.*`, `d.media`, the media engine, the HTTP/WebSocket server, and the `datamile` CLI.  
> **Core Rule:** Rust owns performance, parallelism, caching, filesystem watching, indexing, HTTP/WS transport, and MPD control—with **zero** knowledge of specific media types (`album`, `track`, `movie`, `book`, etc.), aside from MPD's temporary `"album"` consumer exception. Lua defines what every media type is, how it is discovered, compiled, queried, and acted upon.

## 1. Global Namespaces & Crate Responsibilities

In Lua, `_G.d` and `_G.datamile` are interchangeable aliases of the exact same table (`_G.d == _G.datamile`).

| Layer | Crate | Responsibility |
| --- | --- | --- |
| Runtime + Stdlib | `datamile-lua-stdlib` | Pure `d.*` stdlib (`fn`, `fmt`, `fs`, `get`, `json`, `list`, `str`, `system`, `tbl`, `toml`) with no Datamile dependency. It mounts into any `mlua::Lua` and exposes the `FsHooks`, `Memo` and `EnvHooks` host seams. See [`docs/lua-api/stdlib/`](lua-api/stdlib/README.md). |
| Lock Envelope | `datamile-lock` | The canonical `<media_type>.lock.json` shape (`LockFile`, `lock_path`, `EntityKey`), strict tags, normalized objects and images, atomic writes. |
| Media Capabilities | `datamile-fs`, `datamile-cache`, `datamile-images` | Pure atomic FS/path utilities, content-addressed object cache, master QOI + derivative image rendering. |
| Media Engine | `datamile-media` | The whole Lua host (`MediaVm`, `EngineState`, `CompileGuard`, `DomainConfig`, actions and interfaces, `resolve_config_path`, `core.lua`/`config.lua`/`logic.lua`), `d.media.root` / `d.media.node` registration, Phase 0 static validation, Phase 1 discovery & verification, Phase 2 parallel tree compiler, state-entry tracking (`stat`), generic `inotify` watcher, generic lock ingestion, concrete `MediaEngine`, and the config-only / discovered load entrypoints. It is fully synchronous: it has no `tokio`, no HTTP/WebSocket transport and no `LogicEngine`. It returns typed records, and the server owns the async queue and the entity index. |
| Query Index | `datamile-logic` | Lua-free per-`media_type` `RoaringBitmap` index, `SortKey`/`SortOrder`/`SortSection`/`value_to_sort_key`, `LogicManifest` and its `*Def` structs (multi-media units), flat grouper buckets, search, multi-owner playable & CAS image lookups. |
| Transport & Playback | `datamile-mpd`, `datamile-server` | Reconnecting MPD actor, raw status broadcast, Axum HTTP/WS server, `Host`/`Origin`/CORS enforcement, `ImageTaskRegistry`, generic debounced `notify` watcher loop, and the coalescing update queue. `datamile-server` also owns the one blocking Lua actor thread. That thread keeps a single `MediaVm` alive across config reload, discovery, watch resolution and action batches, so `init.lua` runs once per reload instead of once per request or event. |

## 2. Configuration (`d.config`)

```lua
d.config({
  storage = {
    cache = "~/.cache/datamile",       -- default
    state = "~/.local/share/datamile", -- default
  },
  server = {
    host = "127.0.0.1",                -- default (set to "0.0.0.0" or LAN IP for LAN access)
    port = 8000,                       -- default
    allowed_origins = {                -- optional; extends built-in defaults
      "10.0.0.0/8",
      "box.local",
    },
  },
  mpd = {
    enabled = true,                    -- default
    host = "127.0.0.1",                -- optional; falls back to MPD_HOST env or 127.0.0.1
    port = 6600,                       -- optional; falls back to MPD_PORT env or 6600
    music_directory = "~/library",     -- must match MPD's; subtracted from every URI
  },
  compiler = {
    jobs = nil,                        -- optional usize; defaults to available parallelism
  },
})
```

### Rules
- `d.config` is closed: its only sections are `storage`, `server`, `mpd` and `compiler`. Any other
  key, at the top level or inside a section, is a typo and fails the config instead of being ignored.
- `server.host` and `server.port` are bound directly by `datamile server`. The
  host must be an IP address (`127.0.0.1`, `0.0.0.0`, `fd00::1`); a hostname
  fails config load.
- `server.allowed_origins` accepts hostnames, single addresses (`10.0.0.5`,
  `[fd00::1]`) and `ip/prefix` CIDR blocks. A port never belongs here: the
  guard strips the request port before it compares, so `box.lan:8080` fails
  config load.
  Built-in defaults always allow loopback (`localhost`, `127.0.0.1`, `[::1]`) and `192.168.0.0/16`;
  entries in `server.allowed_origins` extend those defaults. Malformed entries fail config load.
- Across all mutating `/api/*` routes, the server checks `Host` (matching loopback, the bound host,
  or `allowed_origins`) and `Origin` (rejecting `Origin: null` and origins outside the allowlist).
- `storage` contains **no** `music_directory`; each `d.media.root` owns its own `init` root directory.
- `mpd.music_directory` must equal MPD's own setting: a playable URI is the lock's absolute path
  (the entity's `location.path` joined with the node's own `location.path`) with that base
  subtracted. A file outside the base is sent as an absolute path, which MPD refuses and datamile
  logs — nothing guesses a different base.
- All `storage` and `mpd.music_directory` paths resolve relative to `config_dir` when relative, and expand `~`.

## 3. Standard Library (`d.*` / `datamile.*`)

The full per-module reference lives in [`docs/lua-api/stdlib/`](lua-api/stdlib/README.md). The modules below are the parts the media engine depends on. Every module is media-agnostic.

### 3.1 `d.fs`
- **Pure paths:** `d.fs.basename`, `d.fs.dirname`, `d.fs.normalize`, `d.fs.joinpath`, `d.fs.abspath`, `d.fs.relpath`, `d.fs.parents`.
- **Readers:** `d.fs.exists(path)`, `d.fs.read(path)`, `d.fs.read_lines(path)`, `d.fs.read_dotenv(path)`, `d.fs.read_json(path)`, `d.fs.read_toml(path)`.
  - `d.fs.read_lines` returns a clean 1-based array of trimmed, non-empty, non-comment lines. It has no reverse lookup. Build one with `d.tbl.invert(d.fs.read_lines(path))` when you need it.
  - `d.fs.read_json` and `d.fs.read_toml` accept any file extension and parse with the reader's own format. A missing file returns `nil`; invalid text raises an error.
- **Discovery helpers:**
  - `d.fs.roots(dir, marker, opts?)` — walks `dir` (following symlinks) and returns canonical directory paths containing the marker. `marker` is a marker path below `dir` (e.g., `"album.toml"` or `"Info/meta.json"`) or a flat array of names. Markers must be relative and may not contain `.` or `..` components. `opts.prune = true` stops the walk below a matched directory (default `false`). Bad `dir`, `marker` or `opts` raise an error.
  - `d.fs.files(dir, opts?)` — returns naturally-sorted (`alphanumeric-sort`) file entries under `dir` (`opts`: `{ ext = { ... } | "flac", recursive = true | false, paths_only = true | false }`). Each entry is stat-enriched in a single `readdir`/`walkdir` pass: `{ path, name, stem, ext, mtime, byte_size }` (or plain paths when `paths_only = true`), avoiding redundant `stat()` syscalls.
  - `d.fs.dirs(dir, opts?)` — naturally-sorted subdirectory entries under `dir`.
  - `d.fs.files`, `d.fs.dirs` and `d.fs.roots` return an empty list for a missing directory. They never raise for a missing root.
- **Audio reader (injected by `datamile-media`):**
  - `d.fs.read_audio(path)` — probes audio tags and stream physics through the audio module inside `datamile-media`, backed by `<cache_root>/objects/` (`datamile-cache`). The stdlib remains blind to this probing code; `datamile-media` injects the reader.
- **Image reader (injected by `datamile-media`):**
  - `d.fs.read_image(path)` — probes the image header via `datamile-images`, backed by `<cache_root>/objects/` (the same probe a **Compile** render reuses). It returns `{ width, height, format }`, where `format` is the lowercase format name (`"png"`, `"jpeg"`), or `nil` when `path` is `nil`, empty, not a file, or not a decodable image. The stdlib remains blind to `datamile-images` and its codecs; `datamile-media` injects the reader.
- **Per-entity in-memory memoization:**
  - During compilation of a single entity, `d.fs.read_toml`, `d.fs.read_json`, `d.fs.read_audio`, and `d.fs.read_image` memoize their Lua result in the stdlib `Memo` keyed by reader kind and canonical file path, so repeated reads across entity/nodes (`tags`, `objects`, etc.) hit RAM once. The memo is cleared immediately after the entity finishes compiling.
- **Compile-time lock-read ban (`CompileGuard`):**
  - While an entity is compiling, reading any `*.lock.json` file via `d.fs` fails at the host `FsHooks::on_read` hook as a config error, while the directory walkers (`files`, `dirs`, `roots`) hide `*.lock.json` entries through `FsHooks::allow_entry`. Raw Lua `io.open` is outside `d.fs` and is neither tracked nor guarded. Locks are outputs, never inputs.
- **Function helpers:** `d.fn.check(value, kind)` returns `nil` for `nil` and `""` and raises on a value that does not match a strict kind such as `"string"`, `"integer"`, `"datetime"`, `"path"` or `"url"`. `d.tbl.invert` builds a reverse map and raises on a duplicate value.

### 3.2 `d.str`, `d.list`, `d.fmt`
- `d.str.leading_int(s)` — parses an integer prefix (e.g., `"01.flac"` → `1`, `"3/12"` → `3`, or `nil`).
- `d.list.sum(xs, fn?)` — sums numbers (or `fn(item)` over `xs`).
- `d.fmt.duration(ms)` / `d.fmt.bytes(n)` — pure display formatting (replaces Rust-side `format_ms`).

## 4. Media Schema DSL (`d.media.root` & `d.media.node`)

### 4.1 `d.media.root(name, def)`
Registers a top-level media type (e.g., `"album"`, `"movie"`, `"show"`, `"book"`).

```lua
local tracks = d.media.node("track", { ... })

local album = d.media.root("album", {
  init = "~/library",

  -- Called with `init` on full scan, or with a target directory during hot reload.
  -- Must return an array of directory paths (strings).
  select = function(dir)
    return d.fs.roots(dir, { "album.toml", "virtual.toml" })
  end,

  -- Optional body hook: runs after `path` and `location` are seeded.
  -- Populate `ctx` here so `.tag`, `.object`, `.image`, and child nodes pull from `ctx`.
  ctx = function(ctx)
    local meta = d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")) or {}
    ctx.album = meta.album or {}
    ctx.entries = meta.tracks or {}
    ctx.files = d.fs.files(ctx.path, { ext = { "flac", "mp3" }, recursive = true, paths_only = true })
    local function existing(dir, name)
      local path = d.fs.joinpath(dir, name)
      return d.fs.exists(path) and path or nil
    end
    ctx.cover = existing(ctx.path, "cover.jpg") or existing(ctx.path, "cover.png")
  end,

  -- Unique identifier within this media_type.
  id = function(ctx)
    return ctx.tags.albumartist .. " - " .. ctx.tags.album
  end,

  nodes = { "track" },
})

album.tag("album", function(ctx) return ctx.album.album end)
album.tag("albumartist", function(ctx) return ctx.album.albumartist end)
album.object("info", function(ctx) ... end)
album.image("main", function(ctx)
  return {
    edit = { fit = { "crop", 1080, 1080 }, filter = "lanczos" },
    sources = ctx.cover,
  }
end)
```

`edit` is optional. Without it, the image copies the source pixels and keeps the source size. With it, `fit` is required and `filter` defaults to `"catmullrom"`. A hook may read the source header first and pick the edit from it:

```lua
album.image("main", function(ctx)
  local info = d.fs.read_image(ctx.cover)   -- nil when there is no cover
  if info == nil then return nil end
  local size = math.min(info.width, info.height, 1080)
  return { edit = { fit = { "crop", size, size } }, sources = ctx.cover }
end)
```

#### Entity Invariants (Enforced by Rust)
1. **Per-type directory uniqueness & nesting:** Within one `media_type`, `select` cannot select duplicate dirs or nested dirs (one entity dir inside another). Across *different* `media_type`s, shared directories (`album.lock.json` and `vinyl.lock.json` in one dir) and cross-type nesting are allowed.
2. **Entity `location`:** Every entity always emits `location = { kind = "dir", path = "<canonical abs dir>" }`.
3. **Output lock file:** Written atomically inside the entity dir as `<name>.lock.json` (e.g., `album.lock.json`, `movie.lock.json`). Leftover locks from removed entities are never deleted or renamed.
4. **Unique `(media_type, id)`:** Duplicate `id`s within the same `media_type` fail with a clear error naming both conflicting directories. Two *different* `media_type`s may share the same `id` without collision.

### 4.2 `d.media.node(name, def)`
Defines a child node referenced by literal name in `root.nodes` or nested inside another `node.nodes` (arbitrary depth: e.g., `show -> season -> episode`, `album -> track`).

```lua
local track = d.media.node("track", {
  -- Receives parent `ctx` (`path`, `location`, `tags`, `objects`, `parent`, plus user fields).
  -- Return array of string paths (physical nodes -> `location` attached)
  -- OR array of tables (virtual/logical nodes -> NO `location` attached).
  select = function(ctx) return ctx.files end,

  -- Optional body hook: prepare per-node data on `ctx` once for downstream hooks.
  ctx = function(ctx)
    ctx.audio = d.fs.read_audio(ctx.path)
  end,

  -- Optional: order this node list in the compiled lock. Runs after tags and
  -- objects are ready. See the `sort` rules below.
  sort = function(ctx) return { ctx.tags.disc, ctx.tags.track } end,
})

track.tag("title", function(ctx) ... end)
track.object("info", function(ctx) ... end)
```

#### Node `select` Return Contract
- **String path (`"01.flac"` or `"/abs/path/01.flac"`):**
  - Rust resolves relative to the entity dir, stats the target, and attaches `location`:
    - File: `{ kind = "file", path = "<rel_to_root>", mtime = <u64_secs>, byte_size = <u64> }`
    - Directory: `{ kind = "dir", path = "<rel_to_root>" }` (no stats; a dir's mtime moves when the lock is written)
  - `ctx.location` and `ctx.path` (resolved path) are passed into `ctx(ctx)`, `tag(ctx)`, `object(ctx)`, `image(ctx)`, and nested `nodes`.
- **Table (`{ title = "Intro", ... }`):**
  - Virtual / logical node: **`location` is omitted**.
  - `ctx.item` (the returned table) is passed alongside `ctx.parent` into `ctx(ctx)`, `tag(ctx)`, `object(ctx)`, `image(ctx)`, and nested `nodes`.

#### Node `sort`
`sort` is optional. When you omit it, `nodes.<name>` keeps the order `select` returned. When you declare it, the compiler runs `sort(ctx)` after `tags` and `objects` are ready, so the hook can read `ctx.tags`, `ctx.objects`, `ctx.location`, `ctx.item`, and `ctx.parent`.

A sort key is one scalar (`nil`, `boolean`, `number`, `string`) or a flat 1-based list of scalars of any length, such as `{ disc, track }`. The list may hold `nil` holes, and those slots stay in place. These values fail the compile with an error that names the node:

- A nested table, such as `{ { 1 }, 2 }`.
- A dictionary table, such as `{ disc = 1 }`.
- A key below 1, such as `{ [0] = 1 }`.
- `NaN` or an infinite number.
- A function or any other Lua type that is not a scalar.

Keys compare as follows:

- Numbers compare as numbers, and strings compare naturally (`"track 2"` before `"track 10"`).
- Booleans order `false` before `true`.
- Lists compare element by element. A shorter prefix comes first: `{ 1 }` before `{ 1, 1 }`.
- `nil`, a missing key, and `{}` come after every present value (`NULLS LAST`).
- Equal keys break ties in this order: physical nodes by `location.path` compared naturally, then virtual nodes in their original `select` order. Physical nodes come before virtual nodes. If two nodes are still equal (such as duplicate paths), the index from `select` breaks the tie. This is a strict total order, so a given `select` result always compiles to the same lock.

`sort` runs at every nested node level, so each level keeps its own order. There is no `reverse`: negate a number key if you need descending order. A sort key never appears in `<media_type>.lock.json`.

### 4.3 Evaluation Context (`ctx`) & Dependency Order
`ctx` is built hybridly—auto-seeded by the compiler, optionally enriched by your `ctx(ctx)` hook, and progressively filled as phases run (one Rust↔Lua boundary crossing per entity):
1. **Auto-seeded fields:** Root entities start with `{ path, location }`; child nodes start with `{ parent = parent_ctx, item?, path, location? }`.
2. **Manual `ctx(ctx)` hook (optional):** Mutates `ctx` in place before any `.tag`, `.object`, `id`, `.image`, or child `nodes` run.
   - **Recommended pattern:** Run directory scans (`d.fs.files`), shared manifest reads, and shared derivations once inside `ctx(ctx)` and pull from `ctx` in `.tag` / `.object` / `.image`. While `d.fs.read_toml`, `d.fs.read_json`, `d.fs.read_audio`, and `d.fs.read_image` are memoized per entity, `d.fs.files`, `d.fs.dirs`, `d.fs.read`, and Lua derivations are not; only call `d.fs.read` directly inside a hook when that single hook consumes the file.
3. **Registered `.tag(name, fn)` hooks:** Run against `ctx` and populate `ctx.tags` (`.tag` hooks run before `ctx.objects` and `ctx.id` exist). A tag value is one scalar (`string`, `integer`, finite `float`, `boolean`) or a flat list of scalars of one kind. `nil`, `""`, `[]`, and empty `{}` are omitted. A nested table, a dictionary table, a non-finite number, or a mixed list fails **Compile** with an error that names the tag.
4. **Registered `.object(name, fn)` hooks:** Wrapped in a lazy `ctx.objects` proxy (accessing `ctx.objects.other` evaluates `objects.other(ctx)` once and caches it; cycles raise an immediate error). `.object` hooks can read `ctx.tags` and other `ctx.objects`.
5. **`id(ctx)` (root entity only):** Runs with `{ path, location, tags, objects, ... }` and sets `ctx.id`.
6. **Registered `.image(name, fn)` hooks:** Run with `{ path, location, tags, objects, id?, ... }` on the root entity and on every child node, at any depth. Returning `nil` omits that namespace. Returning `{ edit = { fit = { mode, width, height }, filter? }, sources }` delegates to `datamile-images`: `edit` is optional, `filter` defaults to `"catmullrom"`, and an edit that renders to the source size collapses to the identity master. Each emitted entry is `{ address, width, height, edit?, source = { file = { path, byte_size, mtime } } }` (no `hash`). `edit` holds only `fit` and `filter`; a missing `edit` means an untouched copy of the source, and the **Daemon** rebuilds a wiped master by rendering the source straight to the entry's `width` and `height`.
7. **Child `nodes`:** Evaluates each child node recursively with `ctx.parent = current_ctx`, then materializes any remaining lazy objects.
8. **Serialization:** Empty tables/nulls/empty strings are stripped, object keys sorted deterministically, and the finished entity is converted once from Lua to JSON and wrapped under `{ "<media_type>": { ... } }`.

## 5. Compiled Lock JSON Format (`<type>.lock.json`)

Literal JSON on disk (and returned verbatim by `GET /api/media/{type}/{*id}`):

```json
{
  "album": {
    "id": "Artist - Album",
    "location": { "kind": "dir", "path": "/library/Artist - Album" },
    "tags": { "album": "Album", "albumartist": "Artist", "date": 2024 },
    "objects": {
      "info": { "total_discs": 1, "total_tracks": 2, "duration_milliseconds": 360000 }
    },
    "images": {
      "main": [
        {
          "address": "abc123...",
          "width": 1080,
          "height": 1080,
          "edit": { "fit": "crop", "filter": "lanczos" },
          "source": {
            "file": { "path": "cover.jpg", "byte_size": 1048576, "mtime": 1700000000 }
          }
        }
      ]
    },
    "nodes": {
      "track": [
        {
          "location": { "kind": "file", "path": "01.flac", "byte_size": 31000000, "mtime": 1700000000 },
          "tags": { "title": "Opening", "tracknumber": 1, "discnumber": 1 },
          "objects": { "info": { "duration_milliseconds": 180000, "duration_formatted": "3:00" } }
        },
        {
          "tags": { "title": "Virtual Bonus Track", "tracknumber": 2, "discnumber": 1 }
        }
      ]
    }
  }
}
```

- Top-level key is always the `<media_type>` name (`"album"`, `"movie"`, `"show"`, etc.).
- Empty `nodes`, `images`, `objects`, `tags` are omitted via empty-value stripping.
- An image entry carries `edit` only when the source was resized; a copy of the source pixels (including an edit that matches the source size) omits it.
- Virtual nodes omit `location` completely.
- Keys keep a fixed, opinionated order, so a lock diffs cleanly. `EntityLock` and `NodeLock` emit `id`, `location`, `tags`, `objects`, `images`, `nodes` (a node has no `id`). `Location` emits `kind`, `path`, `byte_size`, `mtime`. `ImageEntry` emits `address`, `width`, `height`, `edit { fit, filter }`, `source.file { path, byte_size, mtime }`.

## 6. Execution Pipeline (Phases 0, 1, 2)

1. **Phase 0 — Static Validation (at config load, before touching `init` directories):**
   - Validates all `d.media.root` definitions (`init` path present, `select`/`id` functions present, valid `nodes` definitions).
   - Restricts every media type name to `[a-z0-9_-]+`, so the name is safe as a path segment under the cache.
   - Validates every `library`, `filter`, `grouper`, `order`, `shelf`, `cabinet`, and `action` media declaration against registered `media` types via `require_media`, then evaluates per-media `label`/`description` callbacks on `d.action`.
   - Validates `mpd`, `storage`, and `server` (`host`, `port`, `allowed_origins`) settings.
2. **Phase 1 — Discovery & Incremental Verification:**
   - Calls `root.select(init)` per `d.media.root`, canonicalizes & dedupes entity dirs per `media_type`, and rejects same-type nested entity dirs (cross-type dir sharing and nesting are allowed).
   - Loads one state file per media root: `<cache>/configs/<hash(config path)>/roots/<media_type>/<hash(init)>/state.json`. Each `RootState` entry records input `files` (excluding `*.lock.json`) plus `lock_stat: Option<FileStat>` of `<dir>/<media_type>.lock.json`.
   - An entity is dirty (`root_is_dirty`) when it has no entry, `lock_stat` is `None`, the walked or external files changed/vanished, `<media_type>.lock.json` is missing on disk, or its on-disk `FileStat` differs from `lock_stat`. Removed entities are `state.keys() - discovery`. A config change never marks an entity dirty: rebuild the locks with `datamile update --force` after editing compile hooks.
3. **Phase 2 — Parallel Compilation (`rayon`, 1 Lua VM per worker chunk):**
   - The pass splits the dirty root entities into at most one chunk per worker thread. A chunk opens one `MediaVm` on first use and reopens it after a failed compile, so `init.lua` runs once per chunk instead of once per entity.
   - Before each entity a compile clears dependencies, per-entity memoization, and resets the isolated environment to the state `init.lua` left it in; it collects the entity's external dependencies after the entity runs. The stdlib `EnvHooks` seam keeps the config baseline as a Lua table, so a global a hook adds (under a string or any other key), overwrites or deletes never reaches the next entity. Nested tables a hook changes in place (`SHARED.x = ...`), closure upvalues captured at `init.lua` time, and a `rawset(_G, ...)` write are outside that guarantee, which is why a failed compile reopens the VM. The compile activates `CompileGuard` (`EngineState`) to forbid reading any `*.lock.json` via `d.fs`.
   - Writes `<media_type>.lock.json` atomically only when the serialized JSON differs from disk (failing only that entity on `PermissionDenied`/`EROFS` read-only paths). Records `lock_stat` in `RootState` for **every** compiled entity, written or unchanged.

## 7. Hot Reloading & Single Write Path (`datamile-media` + `datamile-server`)

Hot recompilation is media-agnostic and routes through one serialized pipeline (the serialized update pipeline):

1. **Watch Set:**
   - `config_dir` (recursive) + non-recursive parent dirs of `config_deps` (external Lua files `require`d / read by `init.lua`).
   - Every `d.media.root`'s canonical `init` directory (recursive).
   - Non-recursive parent dirs of the external files listed in the state files. The `ExternalIndex` (`BTreeMap<PathBuf, BTreeSet<EntityKey>>`) is rebuilt from those state files at boot; nothing on disk duplicates it.
2. **Self-Write Suppression (`active_writes`):**
   - Any `<media_type>.lock.json` written by `datamile-media` is registered in `active_writes` as a latency optimization so self-triggered `inotify` events are skipped. Matching `lock_stat` ensures termination regardless.
3. **Config Dependency Changes:**
   - Any event matching `config_deps` reloads `init.lua` and swaps one `ConfigSnapshot` (server config, storage paths, `ActionMap`, `InterfaceDef` map, `LogicManifest`, watch roots and dependencies). The Lua actor replaces its one `MediaVm`, every indexed entity is re-evaluated against the new manifest, and the server broadcasts `LOGIC_UPDATE { manifest, actions }`. It never recompiles locks: most config edits (actions, interfaces, logic) do not change compiled output, and the rest are rebuilt by `datamile update --force`. A reload that changes `server.port` or `server.host` logs it and exits so the next start binds the new address. A new `server.allowed_origins` takes effect at once: the request guard and the CORS policy read one allowlist that the reload replaces in place. A failed reload is remembered and reported by `GET /api/identity`.
4. **Media & External Dependency Events → the serialized update pipeline:**
   - The watcher does not compile or write locks/state on its own, and holds no entity-index lock across submits. Instead, it resolves affected targets and submits them into the serialized update pipeline:
     - External dependency hits read `ExternalIndex` directly into a `BTreeSet<EntityKey>`.
     - Watch-root events resolve affected `(media_type, init)` pairs via `known_root_ancestor` and `select_roots` into `EntityKey`s (or scoped `Paths` when an ancestor directory disappears).
   - The serialized update pipeline runs discovery on the actor's long-lived VM, compiles dirty targets on the Rayon pool, and writes the entity index under the one index write lock that `ServerState` owns. It records `lock_stat` and `files` for every compiled entity, updates `LogicEngine` and `ExternalIndex`, and broadcasts `MEDIA_UPDATED` only for entities whose lock changed or that were added/removed. One queue in `ServerState` makes sure only one pass runs at a time, and folds a request that arrives during a pass into the next one.

## 8. Logic DSL (`library`, `filter`, `grouper`, `order`, `shelf`, `cabinet`)

Every logic unit **must** declare `media`: one media type (`media = "album"`) or a non-empty list (`media = { "album", "book" }`). The list is deduplicated. A unit applies to every media type it names; each media type keeps its own partition. `nil`, `""`, and `{}` are declaration errors.

```lua
d.library("library", {
  media = "album",
  label = "Music Library",
  match = function(album) return true end,
})

d.filter("owned", {
  media = "album",
  label = "Owned",
  match = function(album) return album.objects.info.owned end,
})

-- Groupers have NO `format` callback. `select(entity)` returns a string or string[].
d.grouper("genre", {
  media = "album",
  label = "Genres",
  select = function(album) return album.tags.genre end,
})

d.order("alpha", {
  media = "album",
  label = "Title",
  reverse = false,
  sort = function(album) return album.tags.album end,
})

d.shelf("recent", {
  media = "album",
  label = "Recently Added",
  reverse = true,
  match = function(album) return true end,
  sort = function(album) return album.tags.date end,
})

d.cabinet("default", {
  media = "album",
  label = "Music",
  shelves = { "recent" },
  orders = { "alpha" },
})
```

Phase 0 validates the declarations: a `library` or `cabinet` may only reference a filter, grouper, order, or shelf that exists, and the target's `media` must cover every media type of the referencing unit.

### Logic Engine Behavior (`datamile-logic`)
- **Partitioned per `media_type`:** Each registered `media` root has its own isolated namespace (`(media_type, id)`), bitmaps, orders, shelves, and groupers.
- **Sort keys:** `d.order` and `d.shelf` accept the same sort keys as `d.media.node`: one scalar or a flat 1-based list of scalars, with `nil` holes kept in place. Nested tables, dictionary tables, keys below 1, non-finite numbers, and unsupported Lua types fail evaluation with an error that names the order or shelf. `nil` and `{}` sort last (`NULLS LAST`).
- **Tie-breaking:** When orders or shelves have equal keys, ties break naturally by the entity `id`, not by insertion order. The result stays the same after hot reload recompiles an entity.
- **`reverse = true`:** Applies to `d.order` and `d.shelf` only. It reverses the finished ascending list, so `NULLS LAST` becomes `NULLS FIRST`.
- **Flat Groupers:** `grouper` builds `HashMap<String, RoaringBitmap>` buckets directly from `select(entity)`, sorted via `SortKey` on the key string (`reverse = true | false`). Output nodes are `{ value, label, count, children = {} }` (`sublabel` is omitted). Zero Lua calls happen during `build_cache` or `GROUP_REQUEST`.
- **Generic Search:** `search` matches against the entity's `id` plus the entity's indexed tag strings.
- **Multi-owner Playable & CAS Image Lookups:**
  - `playable_lookup` maps each URI (`path`) to `Vec<PlayableLookupItem>` (`{ media_type, media_id, node_index, node_path, path, meta }`), retaining all owners when multiple media types share one file. `meta` is a typed `PlayableMeta` with only `title`, `artist`, `track_no`, `disc_no`, `duration` and `duration_ms`; lyrics and the other tags stay in the lock and are not copied here. As a temporary exception until MPD is retired in favour of `datamile-mpv`, `mpd_bridge` queries `playable_lookup` for `"album"`.
  - `image_lookup` maps each CAS `address` to `{ spec: { edit }, sources: Vec<(EntityKey, PathBuf)> }`, where `edit` is `{ fit, filter, width, height }` (width and height are the rendered size from the entry) or `null` for an untouched copy. When `<cache_root>/images/<address>/master.qoi` is missing from disk, the server tries `sources` in order until an existing file is found.

## 9. Actions & Interfaces (`d.action`, `d.interface`)

```lua
d.action("open_terminal", {
  media = { "album", "movie" },
  label = function(media)
    return media == "album" and "Open Album Terminal" or "Open Movie Terminal"
  end,
  description = "Open terminal in entity directory",
  run = function(ctx)
    d.system({ "alacritty" }, { cwd = ctx.lock[ctx.media].location.path, detach = true })
  end,
})

d.action("open_config_in_terminal", {
  label = "Open Config in Terminal",
  run = function(ctx)
    d.system({ "alacritty" }, { cwd = "~/.config/datamile", detach = true })
  end,
})

d.interface("default", {
  label = "Web UI",
  run = function(ctx)
    -- ctx = { server = { host, port, url, ws_url } }
  end,
})
```

- **No built-in actions.** Datamile ships none; every action is declared by the user in `init.lua`.
- **Canonical action names:** `d.action` normalizes `-` -> `_` at declaration time and errors on duplicate canonical names.
- **`media` scope (`nil | string | string[]`):** `media = nil` is generic; otherwise scoped to the listed media types. `media` drives load-time validation, client UI `ActionMap` generation (`{ label, description, media?: { [type]: { label, description } } }`), and the execution guard: `POST /api/x` rejects an explicit `media` outside the declared scope with `400 Bad Request` before any run, while a generic action accepts every registered media type. The scope never decides the target: a generic action resolves against a dir the same way a scoped one does.
- **`run(ctx)` context:** `ctx = { lock, media, options, isatty }`, where `ctx.lock` is the parsed `<dir>/<media>.lock.json` JSON (`nil` when targetless), `ctx.media` is the resolved media type (`nil` when targetless), `ctx.options` is the trailing `--` argument array, and `ctx.isatty` is `true` when CLI stdin is a terminal (`false` on daemon-executed HTTP runs).

## 10. WebSocket & HTTP API Contract

### 10.1 WebSocket (`/ws`)
**Server → Client:**
- `INIT`: `{ type = "INIT", media = { "<type>": { "<id>": SurfaceItem } }, manifest, actions: ActionMap, shelves, ui_state }`. A fresh state directory has no `state.json`, so `ui_state` is `{}` and the web app applies its own layout defaults.
- `MEDIA_UPDATED`: `{ type = "MEDIA_UPDATED", media_type, updated: { "<id>": SurfaceItem }, removed: ["<id>"], shelves }`
- `LOGIC_UPDATE`: `{ type = "LOGIC_UPDATE", manifest, actions: ActionMap }`
- `VIEW_DATA`: `{ type = "VIEW_DATA", media_type, ids: ["<id>"] }`
- `SHELF_DATA`: `{ type = "SHELF_DATA", media_type, ids: ["<id>"] }`
- `GROUP_RESULT`: `{ type = "GROUP_RESULT", media_type, key, result: [{ value, label, count, children }] }`
- `MPD_STATUS`: `{ type = "MPD_STATUS", state, media_type, media_id, node_index, file, elapsed, duration, title, artist, queue }`

**Client → Server:**
- `VIEW_REQUEST`: `{ type = "VIEW_REQUEST", media_type, library, library_filter, sort, reverse, filter }`
- `SHELF_REQUEST`: `{ type = "SHELF_REQUEST", media_type?, shelf, order, reverse }`
- `GROUP_REQUEST`: `{ type = "GROUP_REQUEST", media_type, library, library_filter, key }`

### 10.2 HTTP (`/api/...`)
- `GET /api/media` → `{ types: { "<type>": count } }`
- `GET /api/media/{type}?q=...` → `[{ type, id, path }]`
- `GET /api/media/{type}/{*id}?depth=<n>` → Literal `<type>.lock.json` from disk, optionally truncated to `depth` levels of `nodes`.
- `POST /api/media/{type}/update/{*id}` → Forces recompile of one `(type, id)` entity.
- `POST /api/media/{type}/play/{*id}?start=&count=&offset=` → Plays playable slice in MPD.
- `POST /api/media/{type}/queue/{*id}?start=&count=` → Appends playable slice to MPD queue.
- `POST /api/playback/{jump/{index},next,prev,stop,clear,toggle-pause}`
- `POST /api/x` → Unified action endpoint (`{ name, dirs?, media?, options?, execute? }`, `execute` defaults to `true`; `media` is one optional media type; returns `{ runs: [{ media, dir, lock?, error? }] }`). Enforces `application/json`, `Host`, and `Origin`/`CorsLayer` policy; `execute: false` returns resolved lock targets for CLI execution and rejects browser `Origin`/`Sec-Fetch-Site` headers. A scoped action rejects any requested `media` outside its declared scope with `400 Bad Request` before resolving targets. Each dir resolves in this order: the explicit `media` wins; else exactly one indexed media type at that dir wins and fills `media` and `lock`; else several indexed types are an error that names `--media`; else a generic action runs targetless and a scoped action reports the dir as unindexed or outside its scope. No dirs at all is one targetless run for a generic action and `400 Bad Request` for a scoped one.
- `GET /api/images/{file}?size=&filter=&quality=` & `POST /api/images/cache`
- `POST /api/state` (merges one JSON object into `state.json`; a non-object body is `400 Bad Request`), `POST /api/update` (`{ path?, media_type?, entities?, force, jobs? }`, NDJSON event stream), `GET /api/identity`, `POST /api/reset`

## 11. CLI Contract (`datamile`)

Global flags: `--config <dir>`, `-v` (log filter to debug, which is what shows `Unchanged`), `--silent` (print nothing).

Config resolution accepts only `--config <dir>`, the `DATAMILE_CONFIG_PATH` directory, or `~/.config/datamile`. There is no working-directory search: an override that does not resolve is an error, never a fallback to another config.

- `datamile server` — runs `datamile-server` backed by `datamile-media`, binding `server.host` and `server.port` from config. One daemon per user, enforced by a kernel lock at `~/.local/state/datamile/instance.lock` (`$HOME` only; `XDG_STATE_HOME` is ignored on purpose).
- `datamile compile <path> [--type <media_type>] [--pretty]` — renders the lock and prints it. It never writes a lock file and takes no instance lock; rendered images still land in the content-keyed cache.
- `datamile update [<path>] [--type <media_type>] [--force] [--jobs <n>]` — full discovery plus incremental compilation. A config change alone never makes an entity dirty, so use `--force` after editing compile hooks. A free instance lock means no daemon: the pass runs here holding the lock. A held lock means the configured port is asked; the daemon's `config_path`, version and reload state must match, or the command fails instead of writing locally. Any failure exits non-zero, including under `--silent`.
- `datamile x <action> [--dir <entity-dir>...] [--media <media_type>] [-- <args>...]` — requires a matching running daemon (`InstanceLock` + `/api/identity`). Canonicalizes `--dir` locally (an omitted `--dir` sends `[cwd]` for every action), sends `POST /api/x` with `execute: false`, and invokes `run(ctx)` locally in the CLI process for each resolved run. `--media` takes one media type and repeats are a parse error. Exits non-zero if the daemon is offline or any run fails.
- `datamile interface [<name>]` — loads the config only (no discovery) and runs the named `d.interface` `run` function, defaulting to `default`.
