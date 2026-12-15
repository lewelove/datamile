# One worker pool for compile and logic evaluation

## Problem Statement

The repository runs parallel Lua work in three places, with two different
shapes:

1. **Domain compile** (`crates/datamile-domain/src/update/compile.rs`) and the
   **`compile` subcommand** (`crates/datamile/src/compile.rs`) build a Rayon
   pool, run one closure per thread with `broadcast`, walk the work with a
   shared `AtomicUsize` cursor, and open one VM per thread on that thread's
   stack the first time it takes an item. Each keeps its own copy of the thread
   count rule.
2. **Logic evaluation** (`crates/datamile-domain/src/evaluate.rs` plus
   `crates/datamile-server/src/evaluate.rs`) builds a Rayon pool, cuts the
   request list into `threads` fixed chunks, and opens one VM **per chunk**.

Both shapes also reduce a worker count they cannot honour: a configured count
above the core count becomes the core count, and zero becomes one, with nothing
reported. The run then disagrees with the config.

The logic shape has three defects that follow from its chunking:

- **The VM count follows the chunk count, not the work.** `threads` is
  `min(worker_count(jobs), requests.len())`, so `compiler.jobs = 100` with 129
  locks gives `threads = 100`, chunk size 2, and 65 VM boots. Each boot runs
  the whole config.
- **No work stealing.** `par_chunks(len.div_ceil(threads))` produces exactly
  one task per thread, so a slow chunk cannot hand work to an idle thread.
- **A fixed threshold decides between two paths.** `PARALLEL_THRESHOLD = 128`
  encodes the break-even between one VM boot and the work it saves. That
  break-even depends on the machine, the config and the lock size, so the
  constant is wrong by a factor of about three in both directions.

The threshold exists for a real reason: opening a VM runs the whole
configuration, so a small pass is cheaper on the actor's already warm VM. It
is the constant, not the idea, that is wrong.

## Solution

Use one shape for both: a shared worker-pool helper that runs a closure once
per thread over a shared cursor, with one VM opened lazily per thread.

Replace the fixed threshold with the break-even it stands for, measured at
runtime:

```
pool wins when  count × per_item × (threads − 1) / threads  >  boot
```

`per_item` and `boot` are measured, not guessed, so the same rule holds for
any machine, any config and any lock size.

## Goals

- One way to run N Lua VMs in parallel, used by compile and by logic
  evaluation.
- The number of VMs is bounded by the work, and a worker count the machine
  cannot run is refused at the boundary instead of quietly reduced.
- Work stealing inside a pass, so one slow entity cannot hold up a thread.
- The pool-versus-actor decision follows the measured cost of a VM boot on
  this machine and this config, with no tuned constant.
- Delete code: `evaluate_batch`, `evaluate_chunk`, `worker_count`,
  `PARALLEL_THRESHOLD`, and the chunk arithmetic.

## Non-goals

- Persistent VMs across passes. A config reload must re-run `init.lua` in
  every VM, so persistence only removes the boot on `/api/reset`, where the
  config did not change. It needs a `thread_local` keyed by pool identity or a
  second VM-ownership pattern next to `LuaActor`. Not now.
- Moving evaluation out of the `LogicEngine` write lock.
- Batching the incremental Update pass ingest (`ingest_outcome` still makes
  one actor round-trip per entity).
- Changing `logic.lua`, `d.get`, or the read bytecode cache.

## Anti-goals

- A second thread-pool shape that only logic uses.
- A tuned constant anywhere in the decision.
- Media-specific shortcuts: nothing may depend on the media type, the lock
  schema, or which fields a hook reads.

## Implementation Decisions

1. **A shared helper in `datamile-domain`.**
   `worker_pool::run_on_each_thread(threads, worker) -> Result<Vec<T>>` builds
   a Rayon pool with `threads` threads, calls `pool.broadcast(worker)`, and
   returns one result per thread. It is the only place in the workspace that
   builds a pool for Lua work. It does not flatten: a caller that needs a flat
   result flattens what its workers return.
   `worker_pool::thread_count(workers, items)` is the one sizing rule: the
   available parallelism when no count is given, never more than the work, and
   never zero. It does not correct a count; it only drops threads with no work.
2. **A worker count is checked where it enters.**
   `config::validate_jobs(jobs)` rejects zero and anything above
   `available_parallelism`, naming both numbers. It runs at four boundaries:
   `CompilerConfig::validate` at config load, the `compile` subcommand's
   `--jobs`, the local update pass, and the server's update request. A count
   this machine cannot run is an error, never a quiet reduction.
3. **Compile keeps its behaviour.** `compile_roots` and the `compile`
   subcommand call the helper instead of building their own pools. Their worker
   loops, lazy VM opens, shared cursors, and "drop the VM after a failed
   compile" rule stay as they are.
4. **Logic evaluation adopts the same shape.** One worker per thread, VM
   opened lazily through an opener the caller passes, so a test can count the
   opens without touching the filesystem. A thread that claims no item opens
   none. A failed VM open fails the whole
   pass, because a pass that evaluates part of the index on a missing config
   must not look like a success. A failed lock or a throwing hook fails only
   that entity, and the worker keeps its VM: each run loads a read chunk into a
   fresh value, and the logic path does not touch the hook environment the way
   the compile path does, so a failed hook leaves nothing to reset.
5. **Completion order is restored by index.** A shared cursor finishes out of
   order, so each worker returns `(index, Result<EvaluatedEntity>)` and the
   caller sorts by index before it hands results back in request order.
6. **The break-even is measured, not guessed.** `PoolCost` holds two
   durations and lives next to the pool.
   - `boot` starts as the elapsed time of the config load the caller already
     performed at startup or reload. That load also runs discovery, so the
     estimate is too high, which makes the gate prefer the warm actor: the
     safe direction. The newest measurement wins, so a worker VM open replaces
     it with what a worker actually pays.
   - `per_item` comes from timing one entity on the actor's warm VM at the
     start of the pass. That evaluation is kept as the first result, so the
     measurement costs nothing extra.
   - The gate compares `count × per_item × (threads − 1) / threads` with
     `boot` in integer nanoseconds. An unmeasured cost counts as zero, so a
     pass with no measurement keeps the warm VM.
7. **The actor keeps the small-pass path.** When the gate says the pool is
   not worth it, the rest of the pass runs as one batched command on the
   actor's warm VM. The actor is not used as one of the pool's workers: on a
   pass big enough for the pool, its share would be one thread's worth, which
   saves at most one VM boot and costs a second evaluation shape.
8. **One thread needs no special case.** With one thread the formula is
   `count × per_item × 0 > boot`, which is never true, so the actor takes the
   pass.

## Testing Decisions

- **The sizing rule is a pure function.** A unit test covers `thread_count`
  at its bounds: it never exceeds the item count and never drops to zero.
- **The worker-count rule is checked at each boundary.** Config tests assert
  that `compiler.jobs` above the machine limit and `compiler.jobs = 0` both
  fail the config load with a message naming the count and the limit, and a
  CLI test asserts that `compile -j <too many>` exits non-zero with the same
  message.
- **The pool shape is covered by the passes that use it.** No test asserts
  Rayon's `broadcast` contract, and no test fakes a worker: the compile suites
  already run real roots through the helper. The behaviour that matters, at
  most one VM per thread and none for a thread with no item, is asserted at
  the domain seam through the opener the caller passes.
- **Domain parallel seam (`lua_tests.rs`).** Parallel evaluation over 1 and
  over several workers produces the same `EvaluatedEntity` for every Entity,
  results come back in request order, and one broken chunk does not drop its
  valid siblings.
- **The gate is pure arithmetic.** A unit test covers the break-even at its
  boundary: one entity below it uses the actor, one above it uses the pool,
  and `threads == 1` always uses the actor.
- **The server seam (`TestServer`).** `/api/reload` and `/api/reset` still
  update views, shelves and actions, still broadcast `LOGIC_UPDATE`, still
  keep the old state when the config is invalid, and `init.lua` still runs
  once per VM per reload.
- **Prior art:** `lua_tests` (`evaluate_batch` tests, rewritten),
  `datamile-server/src/tests.rs` reload and reset tests, `bench server` and
  `bench ws`.

## Out of Scope

Everything listed under Non-goals, plus the `d.get` path cache, the bytecode
chunk size and load cost, and parallelising `build_cache`.

## Further Notes

- `open_engine` (compile) and `load_config_only` (logic) already open a VM the
  same way. The helper takes an opener closure, so both keep their own call.
  `load_config_only` also builds the config struct and the interface map, which
  a worker discards; a small `MediaVm` opener that skips those two is a
  reasonable tidy-up inside this work.
- The measurement uses `Instant::now`, so a pass on a loaded machine can pick
  the wrong path once. The next pass re-measures. The cost of a wrong choice
  is bounded by one VM boot, not by correctness.
