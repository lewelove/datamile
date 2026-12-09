## Problem Statement

When a user edits their Lua configuration and triggers a configuration reload (`POST /api/reload`) or rebuilds the Entity index from disk (`POST /api/reset`), the Daemon takes ~300–342 ms on a ~950-album collection even with `tikv-jemallocator` enabled.

That latency comes from two structural bottlenecks in how Logic manifest evaluation crosses thread and serialization boundaries:

1. **Redundant intermediate representation and cloning:** Each compiled Lock is already stored in memory inside the Entity index as raw JSON text (`raw_json`). On reload, every Entity is parsed into a full typed Lock tree (re-normalizing maps that are already normalized), deep-cloned into a boxed value (including all track nodes and lyrics that no Logic hook reads), sent across a channel to the Lua thread, re-serialized into Lua tables, and dropped on the remote thread. Reset and startup Lock scans perform the same full tree clone and cross-thread drop.
2. **Single-threaded lockstep round-trips:** All Entities are evaluated sequentially one at a time across synchronous channel round-trips to the single Lua actor thread, leaving available CPU cores idle and forcing per-Entity cross-thread wakeups.

## Solution

Replace the `Lock` tree round-trip and single-thread serialization with a direct, batched data flow:

1. **Direct JSON-to-Lua decoding:** Decode each Entity directly from its stored `raw_json` lock envelope into a Lua table inside the VM in a single streaming pass, verifying the single-key `Media type` envelope and omitting `null` fields without constructing an intermediate typed Lock tree, running map normalization, or building an intermediate JSON AST.
2. **Parallel evaluation with a small-batch fast path:** Evaluate full-collection passes (configuration reload, index reset, and startup index build) in parallel across worker VMs using the configured compiler concurrency when the Entity count exceeds a small-batch threshold, and in a single batched call on the existing Lua actor VM when at or below that threshold.

## User Stories

1. As a collector tuning filters, groupers, orders, or shelves in Lua configuration, I want `POST /api/reload` and Hot reload configuration edits to finish nearly instantaneously so live interface iteration feels immediate.
2. As a collector rebuilding the Entity index from disk (`POST /api/reset`) or starting the Daemon, I want full-collection logic evaluation to use all configured worker threads so startup and reset scale with CPU cores just like Compile does.
3. As a collector whose collection grows with large per-track metadata (such as lyrics and MusicBrainz payloads), I want logic evaluation to avoid cloning and re-normalizing full typed Lock trees across threads so memory stays flat and reload latency stays low.
4. As a user with a small collection or running integration tests, I want small-batch reloads to reuse the already-loaded Lua VM in a single batch call so they pay zero thread-pool or extra-VM startup cost.
5. As a user of the Daemon, I want a broken Lock or a failing Logic hook on one Entity to isolate cleanly to that Entity during parallel evaluation, just as it does during serial evaluation, without aborting the rest of the reload or reset.

## Implementation Decisions

1. **Direct `raw_json` → Lua entity boundary on the VM:**
   - The media VM exposes a direct lock-JSON logic evaluation entry point taking `(media_type, raw_json)` and returning `EvaluatedEntity`.
   - A single-pass streaming JSON deserializer reads directly from borrowed slices of `raw_json` into Lua values (`table`, `string`, `integer`, `number`, `boolean`, `nil`), enforcing the single-key `{ "<media_type>": { ... } }` Lock envelope and failing loudly on a missing, multi-key, or mismatched envelope.
   - No intermediate typed `LockFile`, `EntityLock`, `Objects::normalize()`, or `serde_json::Value` tree is allocated for logic evaluation.
2. **Eliminate cross-thread `EntityLock` ownership and clones:**
   - The Lua actor accepts `(media_type, Arc<str>)` (or a batch of those) instead of owning or cloning `Box<EntityLock>`.
   - During incremental Update pass ingest, the compiled Lock JSON string already carried by the Entity record is passed straight to the actor without keeping or cloning a separate `LockFile` on the parsed ingest record.
3. **Direct imperative evaluation contract on `LogicEngine` (no closure inversion):**
   - Instead of inverting control through a per-Entity callback while parsing `raw_json` internally, `LogicEngine` exposes a direct read of lightweight evaluation inputs (`(uid, media_type, Arc<str>)` handles—refcount increments only, zero JSON work) and a direct method to apply evaluated results and rebuild bitmaps/sort caches.
   - `LogicEngine` remains free of Lua, domain VM types, and async/thread-pool dependencies, preserving the strict acyclic crate layering.
4. **Unified batch evaluation strategy across reload, reset, and startup:**
   - All three full-index flows (configuration reload, `POST /api/reset`, and Daemon startup) share one batch evaluation path in the server layer.
   - Above a small-collection threshold (and when worker concurrency > 1, honoring `compiler.jobs`), the domain crate runs a Rayon worker pool where each worker opens one config-only VM (via `load_config_only`) and evaluates its share of `(media_type, raw_json)` slices directly, matching the worker pattern already proven by `compile`.
   - At or below the threshold (or with `jobs == 1`), the server sends one batched command to the already-warm Lua actor VM, eliminating per-Entity channel round-trips while paying zero extra VM startup cost.
   - Per-Entity failures (corrupt Lock envelope or raising Lua hook) are logged and yield an empty evaluation for that Entity rather than aborting the reload or reset.
5. **Failure and atomicity invariants:**
   - On configuration reload, the Lua actor still validates and reloads `init.lua` + Discovery first; if configuration loading fails, evaluation never runs and the previous configuration, VM, and Entity index remain intact.
   - The `LogicEngine` write lock guards the swap of `config_path`, `manifest`, and evaluated results so an index query or concurrent Update pass never observes half-reloaded logic state.
   - Evaluation on worker VMs never mutates or re-evaluates the Lua actor's own action/interface VM state beyond the single configuration reload.

## Testing Decisions

1. **Test only observable behavior at the real seams**—never mock internal VMs, channels, or JSON deserializers.
2. **Primary testing seams (confirm these match your expectations):**
   - **Domain VM seam (`MediaVm`):** Assert that direct JSON logic evaluation produces the exact `EvaluatedEntity` across scalars, lists, nested objects, `null`s, and node lists, and rejects malformed JSON or wrong/multi-key envelopes.
   - **Domain parallel batch seam:** Assert that parallel batch evaluation produces identical `EvaluatedEntity` results to single-VM evaluation across worker counts (`1` and `> 1`), and isolates a failing Entity without dropping valid siblings.
   - **Logic index seam (`LogicEngine`):** Assert that extracting evaluation inputs and applying evaluated outputs updates filters, groupers, orders, and shelves while dropping stale evaluations on reload.
   - **Daemon HTTP & WebSocket seam (`TestServer` / `TestSocket`):** Exercise `POST /api/reload`, `POST /api/reset`, and `lua_actor` reload invariants against a real Daemon, confirming views/shelves/actions update, `LOGIC_UPDATE` broadcasts, invalid configs preserve the prior state, and the action VM evaluates `init.lua` once per reload.
3. **Prior art:** Existing `lua_tests`, `datamile-logic` unit tests, `reload_api` tests, `http_routes` tests, and `lua_actor` tests, plus `bench server` and `bench ws` for throughput verification after implementation.

## Out of Scope

- Changing `logic.lua` internals (pre-compiling unit dispatch lists, batch Lua loops, or reducing `pcall` count—Level 1 step 3).
- Removing subprocess calls or double-canonicalization in discovery/helpers, or parallelizing `build_cache()` (Level 1 step 4).
- Lazy `UserData` JSON proxies, SIMD JSON parsers, or per-hook bytecode/upvalue hashing (Level 2).
- Modifying the on-disk `<media_type>.lock.json` schema or `EntityRecord`'s idle memory layout (ADR-0001).

## Further Notes

- Streaming JSON directly into `mlua::Value` requires a focused `DeserializeSeed` / `Visitor` adapter because `mlua` does not expose a direct JSON-string-to-Lua deserializer without building an intermediate `serde_json::Value` tree; its purpose is strictly zero-intermediate-DOM streaming, not custom error formatting.
- Worker VMs evaluate `init.lua` once per worker thread, relying on the already-documented configuration contract that `init.lua` has no once-only side effects.

