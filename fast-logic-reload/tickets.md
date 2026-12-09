## #1: [ ] Direct `raw_json`-to-Lua logic evaluation without intermediate Lock trees

**What to build:**
Replace the `LockFile` deserialization, `Objects` normalization, and cross-thread `EntityLock` cloning in logic evaluation with a direct streaming JSON-to-Lua path. Every place the Daemon evaluates logic (configuration reload, index reset, Daemon startup, and incremental Update pass ingest) hands the Entity's stored `raw_json` directly to the VM, which decodes the `<media_type>` Lock envelope straight into Lua tables and returns `EvaluatedEntity`.

**Blocked by:** None (can start immediately).

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `MediaVm` evaluates logic directly from `(media_type, raw_json)` in one streaming pass into Lua tables, verifying the single-key `<media_type>` envelope and failing loudly on malformed JSON or envelope mismatches.
- [ ] Neither `LogicEngine` reload nor `LuaActor` parses `LockFile`, normalizes `Objects`, builds an intermediate `serde_json::Value` tree, or clones `EntityLock` when evaluating logic.
- [ ] `LogicEngine` exposes direct input-extraction and result-application methods (no closure callback) while keeping `datamile-logic` free of `mlua` and `datamile-domain`.
- [ ] Parsed ingest records no longer carry a redundant `LockFile` solely for logic evaluation, and incremental Update pass ingest evaluates via `raw_json` without cloning an entity tree across threads.
- [ ] All existing `datamile-logic`, `datamile-domain`, and `datamile-tests` suites pass, plus new tests at the `MediaVm` and `LogicEngine` seams covering scalar/list/nested/null fidelity, envelope rejection, and per-Entity error isolation.
- [ ] `devenv shell -- lint` and `devenv shell -- tests` pass cleanly.

---

## #2: [ ] Parallel and batched full-index logic evaluation for reload, reset, and startup

**What to build:**
Eliminate the 953 sequential channel round-trips during `POST /api/reload`, `POST /api/reset`, and Daemon startup. Above a small-collection threshold, full-index logic evaluation runs in parallel across a Rayon worker pool of config-only `MediaVm`s honoring `compiler.jobs`; at or below the threshold (or with `jobs == 1`), it runs in a single batched command on the existing `LuaActor` VM.

**Blocked by:** `#1`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `datamile-domain` exposes a parallel batch evaluator over `(media_type, raw_json)` slices that opens one config-only VM per worker thread and collects per-Entity `Result<EvaluatedEntity>` in order.
- [ ] `LuaActor` supports a single batched evaluation command for small collections (reusing its already-warm VM with zero extra VM spawns or thread-pool overhead).
- [ ] `POST /api/reload`, `POST /api/reset`, and Daemon startup share one server batch-evaluation path, isolating individual failing Entities while keeping invalid-config reload rollback and `lua_actor` single-init invariants intact.
- [ ] Tests at the domain parallel-batch seam verify identical results between single-VM and multi-worker evaluation and per-Entity error isolation; `TestServer` reload/reset/actor tests pass.
- [ ] `devenv shell -- lint`, `devenv shell -- tests`, and `devenv shell -- build` pass cleanly.


