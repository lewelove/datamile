## Problem Statement

When a user edits their Lua configuration and triggers a configuration reload (`POST /api/reload`) or rebuilds the Entity index from disk (`POST /api/reset`), the Daemon takes ~300–342 ms on a ~950-album collection even with `tikv-jemallocator` enabled.

That latency comes from two structural bottlenecks in how Logic manifest evaluation crosses thread and serialization boundaries:

1. **Redundant decode and cloning:** Each compiled Lock is stored in the Entity index as raw JSON text (`raw_json`). On reload, every Entity is parsed into a full typed Lock tree, deep-cloned, sent across a channel to the Lua thread, re-serialized into Lua tables, and dropped on the remote thread. The index can instead own Lua bytecode: one full-lock chunk for Actions and one chunk per declared read for Logic. Reset and startup scans then build the chunks once.
2. **Single-threaded lockstep round-trips:** All Entities are evaluated sequentially one at a time across synchronous channel round-trips to the single Lua actor thread, leaving available CPU cores idle and forcing per-Entity cross-thread wakeups.

## Solution

Replace the `Lock` tree round-trip and single-thread serialization with a batched data flow over bytecode:

1. **Precompiled bytecode in the Entity index:** Each Entity owns its full-lock Lua bytecode chunk and one chunk per distinct read declared for its Media type. A VM loads the chunk and calls it to get a fresh Lua value. No typed Lock tree and no JSON-to-Lua conversion runs during evaluation.
2. **Parallel evaluation with a measured gate:** Evaluate full-collection passes (configuration reload, index reset, and startup index build) in parallel across worker VMs when the measured cost gate says the pool wins, and in one batched call on the warm Lua actor VM otherwise.

## User Stories

1. As a collector tuning filters, groupers, orders, or shelves in Lua configuration, I want `POST /api/reload` and Hot reload configuration edits to finish nearly instantaneously so live interface iteration feels immediate.
2. As a collector rebuilding the Entity index from disk (`POST /api/reset`) or starting the Daemon, I want full-collection logic evaluation to use all configured worker threads so startup and reset scale with CPU cores just like Compile does.
3. As a collector whose collection grows with large per-track metadata (such as lyrics and MusicBrainz payloads), I want logic evaluation to reuse the Entity's read bytecode instead of cloning and re-normalizing full typed Lock trees across threads, so memory stays flat and reload latency stays low.
4. As a user with a small collection or running integration tests, I want small-batch reloads to reuse the already-loaded Lua VM in a single batch call so they pay zero thread-pool or extra-VM startup cost.
5. As a user of the Daemon, I want a broken Lock or a failing Logic hook on one Entity to isolate cleanly to that Entity during parallel evaluation, just as it does during serial evaluation, without aborting the rest of the reload or reset.

## Implementation Decisions

1. **Bytecode boundary on the VM:**
   - The media VM evaluates one Entity from its read bytecode chunks, not from `raw_json` or a typed Lock tree.
   - For each read, the VM loads the chunk and calls it to get a fresh Lua value, then passes that value to the hook. A failed load fails that Entity loudly.
   - The always-present full-lock chunk is loaded only for Actions, which may read any schema-valid steps.
   - No intermediate typed `LockFile`, `EntityLock`, `Objects::normalize()`, or `serde_json::Value` tree is allocated for logic evaluation.
2. **Eliminate cross-thread `EntityLock` ownership and clones:**
   - The Lua actor and worker VMs accept read chunk handles (`Arc<[u8]>`) instead of owning or cloning `Box<EntityLock>`.
   - During incremental Update pass ingest, the compiled Lock and its chunks are built once and stored in the Entity record.
3. **Direct imperative evaluation contract on `LogicEngine` (no closure inversion):**
   - `LogicEngine` exposes lightweight evaluation inputs (`(uid, media_type, read chunks)` handles, with zero JSON work) and a direct method to apply evaluated results and rebuild bitmaps/sort caches.
   - `LogicEngine` remains free of Lua, domain VM types, and async/thread-pool dependencies, preserving the strict acyclic crate layering.
4. **Unified batch evaluation strategy across reload, reset, and startup:**
   - All three full-index flows (configuration reload, `POST /api/reset`, and Daemon startup) share one batch evaluation path in the server layer.
   - The path uses the measured `PoolCost` gate from `specs/logic-worker-pool`: above the measured break-even it runs a Rayon worker pool where each worker opens one config-only VM and evaluates its share of Entities from read chunks; below it, the server sends one batched command to the warm Lua actor VM.
   - Per-Entity failures (corrupt bytecode or raising Lua hook) are logged and yield an empty evaluation for that Entity rather than aborting the reload or reset.
5. **Failure and atomicity invariants:**
   - On configuration reload, the Lua actor still validates and reloads `init.lua` + Discovery first; if configuration loading fails, evaluation never runs and the previous configuration, VM, and Entity index remain intact.
   - The `LogicEngine` write lock guards the swap of `config_path`, `manifest`, and evaluated results so an index query or concurrent Update pass never observes half-reloaded logic state.
   - Evaluation on worker VMs never mutates or re-evaluates the Lua actor's own action/interface VM state beyond the single configuration reload.

## Testing Decisions

1. **Test only observable behavior at the real seams**—never mock internal VMs, channels, or JSON deserializers.
2. **Primary testing seams (confirm these match your expectations):**
   - **Domain VM seam (`MediaVm`):** Assert that read-chunk evaluation produces the exact `EvaluatedEntity` across scalars, lists, nested objects, `null`s, and node lists, gives each run a fresh value, and rejects malformed bytecode.
   - **Domain parallel batch seam:** Assert that parallel batch evaluation produces identical `EvaluatedEntity` results to single-VM evaluation across worker counts (`1` and `> 1`), and isolates a failing Entity without dropping valid siblings.
   - **Logic index seam (`LogicEngine`):** Assert that extracting evaluation inputs and applying evaluated outputs updates filters, groupers, orders, and shelves while dropping stale evaluations on reload.
   - **Daemon HTTP & WebSocket seam (`TestServer` / `TestSocket`):** Exercise `POST /api/reload`, `POST /api/reset`, and `lua_actor` reload invariants against a real Daemon, confirming views/shelves/actions update, `LOGIC_UPDATE` broadcasts, invalid configs preserve the prior state, and the action VM evaluates `init.lua` once per reload.
3. **Prior art:** Existing `lua_tests`, `datamile-logic` unit tests, `reload_api` tests, `http_routes` tests, and `lua_actor` tests, plus `bench server` and `bench ws` for throughput verification after implementation, and `exp/research/2026-12-14-locks-as-bytecode/` for the bytecode measurements.

## Out of Scope

- Changing `logic.lua` internals (pre-compiling unit dispatch lists, batch Lua loops, or reducing `pcall` count—Level 1 step 3).
- Removing subprocess calls or double-canonicalization in discovery/helpers, or parallelizing `build_cache()` (Level 1 step 4).
- Lazy `UserData` JSON proxies, SIMD JSON parsers, or per-hook bytecode/upvalue hashing (Level 2).
- Modifying the on-disk `<media_type>.lock.json` schema. `EntityRecord` gains the full-lock chunk and read chunks; see `specs/logic-model`.

## Further Notes

- Bytecode is build-tied. It lives in RAM only and is never written to disk. A changed Lock text replaces the chunks for that Entity.
- Worker VMs evaluate `init.lua` once per worker thread, relying on the already-documented configuration contract that `init.lua` has no once-only side effects.

