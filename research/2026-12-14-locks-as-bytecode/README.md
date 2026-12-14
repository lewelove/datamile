# Locks as Lua bytecode: how much RAM, how much time

Date: 2026-12-14

Question: if every lock is stored twice, once as raw JSON (ADR-0001) and once in
a form the Lua VM can use without conversion, how much more RAM does that cost,
and how much faster does logic evaluation get?

Short answer: a Lua table costs about **2.2× the same data as compact JSON**, or
**1.4× the pretty text datamile stores**. For this library that is **+4 MB to
+8 MB**, not hundreds. The bigger finding is that a stored **LuaJIT bytecode
chunk** is both smaller than the JSON and three times faster to instantiate than
the current decoder, and it can be shared by every VM without copying.

## TL;DR

1. **Bytecode is the right storage form.** It is a plain `Arc<[u8]>`, so it is
   `Send + Sync` and legal in `EntityRecord` without touching the DAG guard. It
   is **0.64× the size of the stored JSON**. Instantiating it costs **93 ms for
   the whole library** against **270 ms** for today's JSON decoder. And it moves
   the table build inside the VM instead of across the FFI boundary, which is
   where 85% of today's decode time goes.
2. **Bytecode does not remove the per-VM cost of a table.** It removes the
   text-to-table cost only. A table held in a VM costs **14 MB per VM**. So the
   choice is "6.38 MB shared and rebuild" or "14 MB per VM and never rebuild".
3. **"Cache per logic unit" should be "cache per path".** Units share paths. One
   table per unit copies every shared parent (`album.tags` for twenty units is
   twenty copies). One table per declared path, shared by every unit that names
   it, is the same saving done once.
4. **Projections make the saving legal.** The saving that "drop the track nodes"
   would give is available through `targets` without dropping anything: a
   tags-only projection costs **1.42 MB and 12 ms** where the full lock costs
   **17.52 MB and 270 ms**. One unit that names `album` removes that saving for
   every unit of the media type, so the penalty is worth reporting at load time.
5. **Full-lock bytecode for formatters is cheap.** Formatters declare no targets
   and can read anything, so they need the whole lock. The full-lock chunk costs
   +6.38 MB shared and is built once at compile or scan time (257–347 ms for 953
   locks).
6. **The one hard caveat:** LuaJIT bytecode is tied to the LuaJIT build, the
   GC64 mode and the word size. Generate it with the running binary, keep it in
   RAM, never persist it across upgrades, and let a failed load fail loudly.

## Machine and data

Everything below was measured on one machine. Absolute milliseconds on another
machine will differ; the ratios should not.

- CPU: **AMD A6-7310 APU with AMD Radeon R4**. Four cores, one thread per core,
  1.0–2.0 GHz (measured at 90% of 2000 MHz during the runs). x86_64, 128 KiB L1d
  and 128 KiB L1i per core, one 2 MiB L2. A 2015 low-power laptop part.
- RAM: 6 GiB.
- Toolchain: Rust nightly from `devenv`, `mlua 0.12.3` with `luajit` and
  `vendored`, so the embedded Lua is LuaJIT 2.1.
- Data: the real library at
  `/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!/`,
  read-only. **953 `album.lock.json` files, 9.94 MB of pretty JSON**, mean
  10.2 KB per lock, 6.34 MB of the same data as compact JSON.
- Config: the real `init.lua` from `~/.config/datamile`, which declares 20-odd
  logic units over `album`.

The machine is a laptop and its load average moved between 0.6 and 2.4 while
these runs happened. Timings are therefore quoted from a run at load 0.62 and
should be read as ±40%. **Memory numbers are exact and identical across runs**,
because they come from a counter and not a clock.

## Method

Two harnesses, both kept in `rust/` and both reading the real library without
writing to it.

- **`luamem`** answers the RAM question and the storage-form question. It copies
  the production decoder from `crates/datamile-domain/src/lock_json.rs`, so the
  "JSON → Lua" column measures the real code path. Memory is read from
  `mlua::Lua::used_memory()` after a full `gc_collect`, with the value kept
  reachable from a registry handle. That counts Lua-side bytes only: the string
  text, the `GCtab` headers, the array part and the hash nodes.
- **`hooktime`** answers the "how fast can a pass get" question. It calls
  `evaluate_on_vm` and `evaluate_in_parallel` from `datamile-domain`, so it
  measures the production functions rather than a copy.

Two things to keep in mind when reading the numbers:

- Memory was measured two ways. **Per entity** means each lock was decoded into
  a fresh Lua state, which is what a per-VM store pays when every VM holds every
  lock. **Whole library in one state** means all 953 tables in one state, which
  is what a single-VM cache pays. The second is smaller because LuaJIT interns
  strings: `"tags"`, `"title"` and `"Aphex Twin"` are stored once for all 953
  locks instead of once per lock.
- Timings are best of three. A "pass" is one evaluation of all 953 locks.

## RAM: what a decoded lock costs

| What is held | Bytes | Against stored JSON | Against compact JSON |
| --- | --- | --- | --- |
| Stored JSON (`Arc<str>`) | 9.94 MB | 1.00× | 1.57× |
| Same text kept as Lua strings | 9.99 MB | 1.01× | 1.58× |
| Lua tables, whole library in one VM | **13.94 MB** | **1.40×** | **2.20×** |
| Lua tables, each lock in its own fresh VM | **17.52 MB** | **2.01×** | 2.76× |
| — of which table structure | 13.65 MB | 1.37× | |
| — of which strings | 3.87 MB | 0.39× | |

Per lock: **10.2 KB of JSON becomes 18.0 KB of table**, so **+7.8 KB per lock**.

The spread between locks is wide, and it is not driven by size. The largest lock
in the library (98.7 KB) becomes 104 KB, only 1.06×, because most of its bytes
are long lyrics strings that cost almost nothing beyond their text. A small lock
full of short fields is the expensive case, because each field pays for a hash
node in its parent table.

The structure is the expensive part, not the text: **78% of the table bytes are
table headers, array slots and hash nodes**, and only 22% are string data.

## Speed: the storage forms

One shared copy in Rust, instantiated into a fresh Lua state per lock.

| Stored form | Size | Instantiate all 953 | Per-VM RAM |
| --- | --- | --- | --- |
| JSON text (today) | 9.94 MB | 270 ms | 0 |
| Lua source text, `return {…}` | 6.83 MB | 293 ms | 0 |
| **LuaJIT bytecode** | **6.38 MB** | **93 ms** | **0** |
| Bytecode, chunk functions kept per VM | 6.38 MB | 29 ms | +15.04 MB |
| Table kept per VM | 0 | 0 ms | +13.94 MB |

Two rows here decide the design.

**Lua source text is slower than JSON.** Lua's own parser reads 6.83 MB in
293 ms while `serde_json` lexes 9.94 MB in 32 ms. So "just write the lock as a
Lua literal and `load` it" is a dead end, and it is worth recording because it is
the obvious first idea.

**Keeping the chunk functions costs as much as keeping the tables.** 15.04 MB
against 13.94 MB, because a LuaJIT `Proto` owns its constant table and every
string in it stays interned for as long as the function lives. So there is no
cheap middle ground between "6.38 MB shared" and "14 MB per VM".

## Speed: what bytecode actually buys

| Step, 953 locks | Time |
| --- | --- |
| `lua.load(bytecode)` — parse the chunk | 88 ms |
| calling a kept function — build the table | 29 ms |

So of the 93 ms, **94% is loading the bytecode** and only 29 ms is building
tables. That is the reverse of the JSON path, where 240 of 270 ms is building
tables. The bytecode loader runs at about 73 MB/s inside LuaJIT; the FFI-free
table build is nearly free.

This also explains why the current decoder is slow in the first place. Lexing
the whole library costs 32 ms. Turning those lexed values into Lua values costs
the other ~240 ms, because every `table.set` and every `create_string` crosses
the Rust/C boundary and does a hash insert plus a GC write barrier.

## Where the decode cost sits

| Variant | Decode time | Lua tables |
| --- | --- | --- |
| Full entity | 270 ms | 17.52 MB |
| Track tags removed | 170 ms | 13.06 MB |
| All track nodes removed | **36 ms** | **5.56 MB** |
| `tags` only | 23.5 ms | 1.42 MB |

**Track nodes are 84% of the decode time and 68% of the table RAM.** In this
config one order reads `nodes.track`, and only `location.mtime` from each track.
No hook reads track tags, and nothing reads lyrics, which are most of the bytes.

Removing them "because no hook reads them" is not an option: a hook may read
anything, and formatters read everything. But a **projection** declared by
`targets` reaches the same saving legitimately, because the config states what it
reads instead of the engine guessing.

## Projections

A projection is the union of every target path declared for one media type,
built once per entity (`specs/logic-model/spec.md` §7). Its cost:

| Projection | Lua tables | Bytecode | JSON decode | Bytecode load + run |
| --- | --- | --- | --- | --- |
| `album.tags` only | 1.42 MB | 0.43 MB | 23.5 ms | **12 ms** |
| album level (tags, objects, images, location) | 5.56 MB | 1.00 MB | 36 ms | **19 ms** |
| full lock, every track node | 17.52 MB | 6.38 MB | 270 ms | **93 ms** |

A leaf projection costs **8% of the RAM and 4% of the time** of a full lock.

The union rule is all-or-nothing per media type. **One unit that names `album`
costs every album unit the full 17.52 MB and 270 ms instead of 5.56 MB and
36 ms** — a 5× penalty from one shelf. The loader should report which media type
is pinned to the root, and the docs should say what it costs.

## Per-path caching, not per-unit caching

A unit declares `targets = { "album.tags.genre", "album.tags.styles" }`. Cache
per unit and `album.tags` is built twice for that one unit, then again for every
other unit that names anything under `tags`. In this config `tags` is read by
roughly twenty units, so per-unit caching means twenty copies of the same
1.42 MB.

Cache per path instead:

- one table per **distinct declared path**, built once per entity, handed to
  every unit that names it;
- longest-prefix rule: when two declared paths share a parent and nothing names
  the parent itself, build the parent once and let each hook index into it;
- the union of the declared paths is exactly the projection in §7, so per-path
  caching and the projection are the same mechanism seen from two sides. The
  cache key §7 already names, `(Lock text, Media type, sorted path set)`, is
  right.

## The decision bytecode does not make

Do the worker VMs **rebuild** tables from bytecode each pass, or **hold** them?

| | Rebuild from bytecode | Hold tables per VM |
| --- | --- | --- |
| RAM, one VM | 6.38 MB shared, once | 14 MB |
| RAM, four worker VMs | 6.38 MB shared, once | 56 MB |
| Cost per pass | 93 ms full, 19 ms projection, divided by threads | 0 |
| Hook mutation | fresh table every run, same as today | a hook can poison the cache |
| Config reload | nothing to invalidate | the cache dies with the VM |
| One changed entity | generate one chunk (0.3 ms) | push to every VM |

For a four-thread pass, rebuilding costs 93/4 ≈ 23 ms of wall time. Holding
costs 56 MB plus the mutation and invalidation problems. Rebuild wins on every
axis except raw speed, and the speed difference is one thread's worth of bytecode
loading.

The exception is **formatters**. A formatter declares no targets and receives the
View's ordered targets, so it instantiates full lock tables at *request* time:
about 30 µs per lock, so a 500-album View with one formatter pays roughly 15 ms
per request. That is the one place where holding tables per VM would pay for its
RAM. Decide before the formatter lands: either give formatters a declared read
set after all, or accept ~15 ms per large View.

What the formatter path pays **today** is worse than that, because it does not
have bytecode. `crates/datamile-server/src/state.rs` builds each target's lock
with `LockFile::from_json_str` and then encodes the typed tree into Lua. The
typed parse alone, with no Lua conversion at all, costs **201 ms for 953 locks**
(211 µs per lock, measured at load 2.6; about 145 ms scaled to an idle machine).
Bytecode load and run is 93 ms for the same 953. So bytecode is already faster
than merely parsing the typed tree that the action and formatter path needs
before it can hand anything to Lua.

## What the current code allows

Three facts from the code shape the options.

- **A table belongs to one Lua state.** `MediaVm` owns `mlua::Lua` privately and
  `mlua::Table` is not `Send`. A table cannot live in `EntityRecord`, and
  `datamile-logic` may not depend on `mlua`. A stored table is therefore a
  per-VM cache and not an index field. Bytecode has no such problem: it is bytes.
- **The actor VM is replaced on every reload** (`lua_actor.rs` sets
  `vm = Some(new_vm)`), so a table cache dies exactly on the pass that would use
  it. A bytecode cache does not die, because it lives in the index.
- **Worker pools are built per pass** (`run_on_each_thread` creates a new pool
  and new VMs on every call), so tables cached there are gone before the next
  pass. Bytecode survives that too.

So bytecode fits the ownership model that already exists: an opaque blob in
`EntityRecord` next to `raw_json`, produced where a VM is already in hand
(`CompiledRoot` at compile time, `scan_locks` at startup and reset), interpreted
only inside a VM.

## Full pass, end to end

For scale, on the same machine, the real config over the real locks:

| Shape | Wall time |
| --- | --- |
| decode + hooks, one warm VM | 473 ms |
| decode + hooks, two worker VMs | 292 ms |
| decode + hooks, four worker VMs | 197 ms |
| decode only, all 953 | 270 ms |
| hooks only, by subtraction | ~200 ms |

And the real daemon on this machine, `POST /api/reload` three times:
1.46 s, 1.18 s, 1.17 s. Reading all 953 lock files with a warm cache takes
156 ms, and the directory walk another 264 ms. **The evaluation pass is about
17% of a reload**, so even a free decode gives about 10% off a reload. If reload
latency is the target, the decode is not where the time is.

## Caveats

- **Bytecode is build-tied.** The format depends on the LuaJIT version, the GC64
  mode and the word size. In RAM only, this is a non-issue. If it ever goes to
  disk, key it by build id, regenerate on mismatch, and let a bad load fail the
  entity loudly instead of falling back to JSON.
- **Bytecode is executable data.** We generate it from lock JSON, so it is ours.
  Loading a blob from disk would let a corrupted lock crash the VM instead of
  failing as JSON. Another reason to keep it in RAM.
- **Hooks may write to the table they receive.** Today every run gets a fresh
  table, so a write is invisible. A held table would carry that write into the
  next run. The config measured here is read-only, but that is a property of one
  config and not of the engine.
- **`lua.load` of a large chunk is not free.** 88 ms per pass for the full
  library. If a future LuaJIT loads bytecode faster, this improves for free; if
  not, the only lever is keeping the function, at 15 MB per VM.
- **The 6.38 MB is on top of the 9.94 MB of JSON**, which stays because
  `GET /api/media/{type}/{id}` serves it verbatim. If that growth is unwelcome,
  the projection bytecode alone is 1.00 MB and covers everything Logic does, and
  the full-lock chunk can be built lazily for the locks a formatter touches.

## The index ledger for the proposed shape

What an index that serves JSON on the wire and Lua bytecode to the VM would hold
for these 953 albums, all measured above. Everything here is shared and
immutable, so it does not multiply by the number of worker VMs.

| Component | Size | Why it exists |
| --- | --- | --- |
| Full lock JSON, pretty (today) | 9.94 MB | `GET /api/media/{type}/{id}`, served verbatim |
| Full lock JSON, minified | 6.34 MB | the same job, 3.60 MB smaller |
| Surface JSON, `dict_raw` (today) | 0.89 MB | `/ws` INIT and the media list |
| Full-lock LuaJIT bytecode | 6.38 MB | formatters and actions, which read anything |
| Projection bytecode, album level | 1.00 MB | Logic units with declared targets |
| Projection bytecode, `tags` only | 0.43 MB | the narrow case |

Today the index holds 10.83 MB of those strings. The proposed shape holds
**14.61 MB**: minified full JSON, the surface, the full-lock bytecode and one
projection. That is **+3.78 MB, or +35%**, and it buys a 3× faster decode and a
faster formatter path. Keeping the pretty text instead of minifying makes it
18.21 MB, so minifying is what pays for the bytecode.

Held per VM instead, the tables cost 13.94 MB for the full lock and 5.56 MB for
the album-level projection, on every VM that keeps them.

One property is worth keeping because it deletes a whole class of bugs: **a
bytecode chunk is a pure function of the stored lock text.** It is built where
the lock is built or read, and it never changes while the text does not. So the
"projection cache keyed by (lock text, media type, path set)" in
`specs/logic-model` §7 needs no cache at all: the prebuilt artifact is the
cache, with no eviction, no TTL and no invalidation protocol. A changed lock is
a changed `Arc<str>`, which is a changed chunk.

## Not measured

- The `d.get` string-path parse, the largest single item inside the hooks
  (~24 ms of a pass per `specs/logic-worker-pool/bench.md`). It sits on the hook
  side and no storage change touches it. With `targets` handing a value directly
  it disappears anyway, but I did not measure that.
- Whether hook time drops on a projection. It should, because a hook indexes a
  small table instead of calling `d.get` with a dotted path, but the real config
  has no targets yet and cannot be run that way.
- Cold-cache file reads. All reads here were warm.
- Whether two evaluations can ever share one entity at the same time. A shared
  table would have to answer that; bytecode does not.
- The full action and formatter path. I timed `LockFile::from_json_str` alone,
  which is its floor, and did not add the serde-to-Lua encode on top, because
  `MediaVm::encode` is crate-private.
- The cost of building a projection chunk at index time. It is compiled from the
  same text as the full chunk, and the full chunk takes 257–347 ms for 953 locks,
  so the pair is that plus a smaller chunk. Not measured separately.
- A View response. The `targets` array is about 57 KB of JSON for 953 albums and
  is built from caches that already exist, so it was not worth a harness.

## Reproducing

From a devenv shell, with the library mounted:

```fish
devenv shell -- bash exp/research/2026-12-14-locks-as-bytecode/rust/run.sh luamem \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!"

devenv shell -- bash exp/research/2026-12-14-locks-as-bytecode/rust/run.sh hooktime \
  ~/dotfiles/.config/datamile/new/init.lua \
  "/run/media/lewelove/x2000/backup-everything/FB2K/Library Historyfied!"
```

`run.sh` copies the workspace `Cargo.lock` into the harness first. That is not
decoration: `serde 1.0.229` is yanked on crates.io, so a fresh resolve fails even
offline, while the lock the workspace already has is accepted. `run.sh` also
points `CARGO_TARGET_DIR` at the workspace `target/`, so the harness reuses the
crates the project already built.

`luamem` prints memory and timing for every storage form. `hooktime` prints the
real pass on one warm VM, then on two and four worker VMs.

Neither harness writes to the library, and neither is part of the workspace, so
`devenv shell -- lint` and `devenv shell -- tests` do not see them.
