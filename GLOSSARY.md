# Datamile

A data-driven media library engine that compiles plain-text metadata beside immutable media files into compiled locks, then indexes, queries, and acts on them through Lua configuration.

## Media Schema

**Media root**:
The top-level declaration of a **Media type**, defining its **Init** directory, discovery rule, identity rule, and **Node** tree.
_Avoid_: root, media manifest

**Media type**:
The canonical name of a **Media root** (e.g., `album`, `book`, `movie`). A **Library** or **Shelf** may name one or more of them, each defined by its own **Media root**.

**Init**:
The canonical absolute filesystem directory a **Media root** scans to discover **Entities**. A hook declares it as an absolute path or a `~` path.
_Avoid_: init.lua, root, library

**Entity**:
One compiled instance of a **Media root**, identified by its **Entity key**, owning one **Lock** and one id within its **Media type**.

**Entity dir**:
The canonical directory containing an **Entity**'s **Lock** and local **Entity manifest** files.
_Avoid_: root, album folder

**Entity key**:
The unique identity of an **Entity**: its **Media type** paired with its **Entity dir**.

**Node**:
A nested item inside an **Entity** (e.g., `track`, `season`, `episode`), optionally backed by a **Location**.
_Avoid_: branch media, leaf media

**Location**:
The canonical absolute path where an **Entity** or **Node** lives on disk; absent for virtual **Nodes**. The **Lock** stores it as an absolute path.

**Tag**:
A non-empty text string or non-empty list of non-empty text strings on an **Entity** or **Node**, produced at **Compile** time.

**Info**:
A typed scalar or homogeneous scalar list field on an **Entity** or **Node**, produced at **Compile** time. Its name matches `[a-z0-9_]+` and contains a lowercase letter or underscore. Empty values, nested tables, mixed lists, non-finite numbers, and integers outside signed 64 bits fail.

**Object**:
A structured field on an **Entity** or **Node**, computed lazily at **Compile** time. Its value is verbatim JSON with sorted keys. Empty strings, empty arrays, empty objects, and `null` values stay in the stored **Lock**. A stored `null` reads as an absent key in Lua and is never written back from Lua.

**Image**:
A named artwork namespace on an **Entity** or **Node**. Its hook returns one or more source files and an optional edit (fit mode, target size, filter), and **Compile** renders them into **Image masters**.

**Image master**:
The QOI file that one **Image** renders from a source file. It holds the source pixels unchanged, or the source resized to the size the **Image** hook asks for. It lives under `<cache_root>/images/<Image address>/master.qoi`.
_Avoid_: cached image, copy

**Image address**:
The short content hash that names an **Image master**. It covers the source bytes and the requested resize, so one source with one resize always points at one master. A resize equal to the source size uses the identity address, which means "no resize".
_Avoid_: hash, key

**Derivative**:
A copy of an **Image master** that the **Daemon** renders for one request size. It is served to the client and never written to a **Lock**.
_Avoid_: thumbnail, resize

## Playback

**Owner**:
The identity of an **Entity** or **Node** that holds a **Location** path: its **Media type**, Entity id, and optional steps. A path has at most one **Owner** per **Media type**, and an owner list is sorted by **Media type**, Entity id, and steps.

**MPD service**:
The daemon-owned MPD target, translation base, and active **MPD run**. It follows the committed configuration. Its session state is `disabled`, `unavailable`, or a connected player state.
_Avoid_: actor (unqualified), connection (unqualified)

**MPD run**:
One active MPD connection lifecycle owned by an **MPD service**. It owns one actor task, connection loop, command channel, last sample, sample bridge, stop signal, and unique run id. A retired run publishes nothing.

**Session**:
The tagged MPD playback state object built from one **MPD service** view and the current **Entity index**. It is always an object. `disabled` and `unavailable` carry only `state`; the player states carry the player fields, current item pointer, queue items, and elapsed time. `d.mpd.session()` returns it, and the `SESSIONS` frame carries it in `mpd`.

**SESSIONS frame**:
The `/ws` frame that carries the complete **Session** in its `mpd` field, with `type` `SESSIONS` and the current `revision`. It is sent after `INIT`, on a lifecycle change, and on a reconnect. A session change between player states uses this frame when a delta is not smaller.

**SESSIONS_DELTA frame**:
The `/ws` frame that carries a partial player **Session** against the previous session frame on the socket. It carries `base`, the revision of that previous session frame, and `revision`, the new revision. Present fields replace, absent fields stay, and `items` replaces the whole array. It is used only between two player states.

**Playback Action**:
An **Action** that reads or changes the **Session** through `d.mpd`. The web app calls the fixed names `play_album`, `play_disc`, `play_track`, `queue_album`, `queue_disc`, `toggle_pause`, `next`, `previous`, and `jump`.

## Compilation & State

**Entity manifest**:
A plain-text source file inside an **Entity dir** that **Compile** hooks read (e.g., `album.toml`).
_Avoid_: manifest (unqualified), lock

**Lock**:
The compiled JSON artifact produced for one **Entity** inside its **Entity dir**. Always an output, never a **Compile** input.

**Lock error**:
A typed failure while reading, parsing, or writing a **Lock**. `Read` and `Write` cover file I/O, `ReadOnly` covers a read-only entity path, `RelativeLocation` and `RelativeNodeLocation` cover relative stored locations, `MediaTypeMismatch` covers an envelope without one matching Media type, `InvalidTargetPath` covers bad locator syntax, `Parse` covers invalid JSON text, and `Shape` covers valid JSON that breaks a field or value rule.

**Execution working directory**:
The canonical absolute directory a Lua VM resolves relative `d.fs` paths and `d.system` child directories against. Each scope sets it: the configuration directory for configuration code, Logic hooks, daemon Actions, and Interfaces; the **Init** directory for root `select`; and the **Entity dir** for **Compile** hooks and Node `select`. The CLI `x` and `eval` scopes use the CLI process working directory.

**Compile**:
Evaluating a **Media root**'s hooks over one **Entity dir** to produce its **Lock**.

**Discovery**:
Running each **Media root**'s selection rule over its **Init** directory to find **Entity dirs**.

**Update pass**:
A full **Discovery** followed by incremental **Compile** over **Dirty** **Entities**.
_Avoid_: pass (unqualified), sync

**Update event**:
One typed progress record of an **Update pass**. It is `started`, `added`, `updated`, `unchanged`, `removed`, `failed`, or `finished`. It has one `Display` text and one JSON object line. The shared domain functions `log_event` and `encode_line` own its log text and wire line.
_Avoid_: update frame, progress line

**Update log**:
The stderr log stream of **Update events**. `failed` writes at error level, `unchanged` at debug level, and every other event at info level. The CLI and the **Daemon** use the same text and level for each event, and each process logger filter selects the visible lines.
_Avoid_: update output, update stdout

**State entry**:
Per-**Entity** cached file fingerprints used to detect whether an **Entity** is **Dirty** without recompiling it. An **Update pass** writes it only after the **Entity index** accepts the pass.

**Dirty**:
An **Entity** whose **State entry** no longer matches disk and must be recompiled during an **Update pass**.
_Avoid_: stale

**External index**:
The in-memory map from external input files (outside any **Entity dir**) to the **Entities** that read them.
_Avoid_: index (unqualified), dependency index

**Entity index**:
The **Daemon**'s in-memory catalog of discovered **Entities** and their compiled **Locks**, holding their **Locations**, and image references.
_Avoid_: index (unqualified), database

**Hot reload**:
Recompiling affected **Entities** or reloading configuration automatically in response to filesystem events.

## Logic

**Logic manifest**:
The declared set of **Filters**, **Facets**, **Orders**, and **Presets** in configuration.
_Avoid_: manifest (unqualified)

**Filter**:
A named predicate over the value of its reads restricting which **Entities** appear in a **View**.

**Facet**:
A named selector over the value of its reads that produces ordered facet values for sidebar buckets. Its optional `values` table or hook orders the observed values for buckets and the **Init snapshot**.

**Order**:
A named sort-key selector defining how **Entities** are ordered in a **View**.

**Preset**:
A named interface record with identity `(role, name)` that carries optional `label`, `description`, `action`, `predicate`, `sequence`, `split`, and ordered child **Preset** references. The logic layer validates it at configuration evaluation time and the server emits it verbatim.

**Preset role**:
The first part of a **Preset** identity. The client uses it to choose a renderer. The domain carries it as data.

**Preset reference**:
A two-element array `[role, name]` that names one **Preset**.

**View**:
The result of one View query: the matching targets in sequence order, optional projected trees, and optional split buckets.

**View target**:
One entry in a View response `targets` array. It carries `media` and the Entity `id`.

**View tree**:
The **Lock** value returned for one target under the View response `trees` object, keyed by Media type and Entity id. The root is the full **Lock** envelope when the Media type branch list is empty, and the **Entity** object otherwise.

**Bucket**:
One split node with its **Facet** name, facet value, member targets in canonical identity order, and optional nested buckets for the next split level.

**Read chunk**:
Lua bytecode for one **Entity** and one read. It returns the value at the read's steps, or nil.

**Full-lock chunk**:
Lua bytecode for one **Entity** that returns the whole **Lock** envelope, `{ [media] = entity }`. **Actions** use it.

**Bytecode cache**:
The in-memory full-lock and read chunks stored in the **Entity index**. Build-tied and never written to disk.

**Worker pool**:
The shared pool shape that runs one Lua VM per thread over a shared work cursor.

**Path memo**:
The per-VM map from locator text to parsed steps used by `d.get`.

**Order set bitmap**:
The bitmap rebuilt with an **Order** sequence from keyed **Entities** whose hook tuple has at least one non-null slot.

## Actions & Interfaces

**Daemon**:
The long-running server process hosting the **Entity index**, **Hot reload** watcher, and HTTP/WebSocket API.

**Control socket**:
The private Unix socket at `$HOME/.local/state/datamile/control.sock` that the **Daemon** owns for local CLI commands. The state directory has mode `0700` and the socket has mode `0600`. One LF-terminated UTF-8 JSON object message runs per line. A fresh connection sends `open_session` or `update`; a session connection sends `resolve_targets`, `mpd_session`, or `mpd_command`.

**Control session**:
One open **Control socket** connection pinned to a committed configuration generation. `open_session` checks the CLI version and last reload error, returns `config_path` and `config_digest`, and holds the read side of the server commit gate until the connection closes. A configuration reload waits for every open session to close.

**Configuration digest**:
The opaque digest of the canonical configuration directory that the **Daemon** stores with the committed generation and a CLI computes before loading configuration. The shared domain function `config_digest` covers each regular file's relative path, modification time, and byte size.

**MPD host**:
The seam for every `d.mpd` call in one **Action** or `eval` run. `MpdHost` exposes `session` and one `call` for `MpdCall`. The **Daemon** host validates and runs the call on the active **MPD run**; the CLI host sends `mpd_command` through its **Control session**.

**Action target**:
`{ media, id, steps? }`. `steps` is optional. An omitted `steps` and `steps: []` select the unwrapped **Lock**, the whole **Entity** object. A non-empty `steps` selects one value path.

**Action**:
A named user-defined Lua operation invoked once over every **Action target** (or targetlessly) with a runtime **Action context** and trailing **Options**.

**Action context**:
`{ targets, options, isatty }`. Each target carries `media`, `id`, optional `steps`, `lock`, and `value`, in request order with duplicates preserved.

**Action list**:
The sorted array of declared **Action** names in the **Init snapshot**. Action display text lives in action **Presets**.

**Init snapshot**:
The object returned by `GET /api/init` and the socket `INIT` frame. It carries `revision`, declared `media` names, `filters`, `orders`, `facets`, `presets`, and `actions`.

**Interface**:
A named client launcher declared in configuration (such as the web app).

**Option**:
Trailing command arguments passed verbatim to an **Action** inside its **Action context**.

## Relationships

- A **Media root** defines one **Media type**, scans one **Init** directory, and discovers many **Entities**
- An **Entity** is keyed by its **Entity key**, lives in an **Entity dir**, and compiles to one **Lock**
- An **Entity** contains nested **Nodes**, **Tags**, **Info**, **Objects**, and **Images**
- An **Image** compiles to an **Image master** named by its **Image address**; the **Daemon** serves **Derivatives** from that master
- A **Logic manifest** defines **Filters**, **Facets**, **Orders**, and **Presets**
- An **Update pass** checks **State entries** to find **Dirty** **Entities**, runs **Compile**, records **State entries**, and updates the **External index**
- An **Update pass** sends its progress as **Update events** through one callback
- The **Daemon** then ingests the changed **Locks** into the **Entity index** and broadcasts them
- The **Daemon** builds a **Session** from the last MPD sample and the **Entity index**, and sends it in a `SESSIONS` or `SESSIONS_DELTA` frame
- A **Playback Action** reads or changes the **Session** through `d.mpd`
- An **Action** receives an **Action context** whose **Action targets** are resolved from the **Entity index**
- The **Action list** names declared **Actions** for clients, and action **Presets** carry their labels and descriptions

## Flagged ambiguities

- **Root**: overloaded between **Media root**, **Init** directory, **Entity dir**, and the filesystem root. Always qualify it.
- **Manifest**: overloaded between **Entity manifest** (`album.toml`) and **Logic manifest**. Always qualify it.
- **Index**: overloaded between **Entity index** and **External index**. Always qualify it.
- **ctx**: overloaded in Lua across **Compile** hooks, **Action context**, and **Interface** launchers. Always qualify in prose as compile context, **Action context**, or interface context.

