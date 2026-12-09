## #1: [x] One worker-pool helper, and compile adopts it

**What to build:**
Add `crates/datamile-domain/src/worker_pool/` with one function that builds a
Rayon pool, runs a worker closure once per thread with `broadcast`, and returns
one result per thread, plus one sizing rule, `thread_count(workers, items)`:
the available parallelism when no count is given, never more than the work, and
never zero.

Add `config::validate_jobs(jobs)`: zero and any count above
`available_parallelism` are errors that name both numbers. Run it at every
boundary a count enters: `CompilerConfig::validate` at config load, the
`compile` subcommand's `-j`, the `update` subcommand's `-j`, the local update
pass, and the server's update request. Delete the silent reductions that stood
in for this check: the compile subcommand's `worker_count`, the `.max(1)` in
`render_slots`, and the clamp inside the sizing rule.

`compile_roots` and the `compile` subcommand use the helper instead of building
their own pools. Compile behaviour does not change: same worker loop, same lazy
VM open, same shared cursor, same drop-after-failure rule.

Fixtures that hard-code a worker count above the machine limit must use a
count this machine can run, so the suite does not depend on the core count of
the machine that runs it.

Write `docs/adr/0003-one-worker-pool.md`: why the repository has one parallel
Lua shape, why a worker count is checked at the boundary instead of reduced
quietly, and why the pool is rebuilt per pass instead of kept for the process.

**Blocked by:** None.

**Status:** done

**Acceptance criteria:**
- [x] `worker_pool::run_on_each_thread` is the only place that builds a Rayon pool for Lua work outside logic evaluation, which ticket #2 moves onto it.
- [x] A unit test covers `thread_count` at its bounds: it never exceeds the item count and never drops to zero.
- [x] `compiler.jobs` above the machine limit, and `compiler.jobs = 0`, both fail the config load with a message naming the count and the limit.
- [x] `compile -j <too many>` and `update -j <too many>` exit non-zero with that message, and no silent reduction remains at any of those boundaries.
- [x] No test asserts Rayon's `broadcast` contract or fakes a worker; the compile suites cover the shape.
- [x] Compile tests pass unchanged, including the shared-cursor ordering and the failed-compile VM drop.
- [x] `devenv shell -- lint` and `devenv shell -- tests` pass.

---

## #2: [x] Logic evaluation on the worker pool, gated by measured cost

**What to build:**
Replace the chunked logic evaluator with the worker-pool shape and replace the
fixed `PARALLEL_THRESHOLD` with the break-even it stands for.

- Use `worker_pool::thread_count` and `PoolCost` for the sizing and the gate.
- Delete `evaluate_batch`, `evaluate_chunk`, `worker_count` and the chunk
  arithmetic from `datamile-domain/src/evaluate.rs`. The parallel entry point
  takes an opener closure, a request slice and a thread count, and returns one
  `Result<EvaluatedEntity>` per request in request order. Workers return
  `(index, result)`; the caller sorts by index.
- Delete `PARALLEL_THRESHOLD` from `datamile-server/src/evaluate.rs`. Decide
  per pass with `count × per_item × (threads − 1) / threads > boot`, in
  integer nanoseconds.
- Measure `boot` from the config load the caller already paid, replaced by the
  newest worker VM open, which is what a worker actually pays.
- Measure `per_item` by timing one entity on the actor's warm VM at the
  start of the pass, and keep that result as the first one.
- A failed VM open fails the whole pass. A failed lock or a throwing hook
  fails that entity alone, is logged, and becomes an empty evaluation. The
  worker keeps its VM.
- A small pass, or a single thread, runs on the actor.

**Blocked by:** `#1`

**Status:** done

**Acceptance criteria:**
- [x] `datamile-domain` no longer builds a pool of its own for logic, and the old public API is gone: `evaluate_batch`, `evaluate_chunk`, `worker_count` and `PARALLEL_THRESHOLD`.
- [x] Parallel evaluation over 1 and over several threads returns identical `EvaluatedEntity` values, in request order, for every lock in the test set.
- [x] One broken lock does not drop its valid siblings, and one failing worker open fails the pass loudly.
- [x] The gate unit test covers the boundary: one entity below it uses the actor, one above it uses the pool, `threads == 1` always uses the actor.
- [x] A counting opener shows at most one VM opened per worker thread and none for a thread that gets no entity.
- [x] `/api/reload`, `/api/reset` and startup still update views, shelves and actions; an invalid config still keeps the previous state; `init.lua` still runs once per VM per reload.
- [x] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
- [ ] `bench server` reports reload and reset at or below the current numbers. The evaluation stage is measured in `bench.md`; the HTTP round-trip needs a daemon whose config matches the collection.
