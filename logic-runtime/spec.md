# The Logic runtime: bytecode chunks, worker pool and path memo

## Problem Statement

Logic evaluation needs a fresh value for each read of each Entity on every full
pass: configuration load, reload, reset, and startup. Actions need the whole
Lock. Decoding each Lock into a typed tree and then into Lua tables repeats work
and allocates memory per Entity. Sending typed trees across threads adds clones.

Compile and logic evaluation both run Lua on several threads. Separate pool
shapes and silent worker-count reduction make a run disagree with the
configuration. A fixed chunk split has no work stealing, and a tuned threshold
decides between the pool and the warm actor for every machine and every config.

`d.get` re-parses path text on every call, so repeated reads of the same path
repeat the same parse work.

An Order result feeds both a sequence and a set bitmap, so a cache rebuild
covers both outputs.

## Solution

- Each Entity in the Entity index owns Lua bytecode: one full-lock chunk for
  Actions and one read chunk per distinct read locator whose first step matches
  its Media type. A VM loads a chunk and calls it to get a fresh value. Bytecode
  is build-tied and lives in RAM only.
- One shared worker pool runs one Lua VM per thread over a shared work cursor.
  Worker counts are validated where they enter, and a count this machine cannot
  run is an error. The choice between the pool and the warm actor follows a
  measured break-even.
- `d.get` memoizes parsed path text for the life of a VM.
- The runtime builds each Order's set bitmap next to its sorted sequence during
  cache rebuild.

## User Stories

1. As a collector, I want Reload to reuse precompiled read chunks, so that
   editing a Filter stays fast as the library grows.
2. As a collector, I want Reset and Daemon start to evaluate the full collection
   in parallel when the measured gate says the pool wins, so that startup and
   reset scale with CPU cores.
3. As a collector with large per-track metadata, I want logic evaluation to reuse
   read bytecode instead of cloning typed lock trees across threads, so that
   memory stays flat and reload stays fast.
4. As a user with a small collection or running integration tests, I want a small
   pass to use the warm actor VM in one batch, so that it pays no pool or extra
   VM cost.
5. As a user, I want a broken lock or a failing hook to fail only that Entity
   without aborting the pass.
6. As a Daemon maintainer, I want each Entity to own bytecode for its full Lock
   and its reads, so that an unchanged Entity costs no decode on the next pass.
7. As a Daemon maintainer, I want a full-lock chunk for Actions and read chunks
   for Logic, so that a run loads only what it needs.
8. As a user, I want a worker count this machine cannot run to fail at the
   boundary with the count and the limit, so that a run never silently uses fewer
   workers.
9. As a user, I want work stealing inside a pass, so that one slow Entity does
   not hold up a thread.
10. As a Daemon maintainer, I want the pool-versus-actor gate to follow measured
    costs, so that no tuned constant decides.
11. As a config author, I want `d.get` to remember parsed path text for the life
    of the VM, so that repeated reads stop re-parsing.
12. As a config author, I want `d.get` behaviour unchanged, so that the memo is
    invisible.
13. As a Daemon maintainer, I want the memo inside one VM with no lock, so that
    workers never share Lua state.
14. As a user, I want compile and logic evaluation to use one worker pool shape,
    so that they cannot drift.
15. As a user, I want results restored to input order, so that work stealing does
    not change order.
16. As a Daemon maintainer, I want an invalid config load to leave the previous
    config, VM and Entity index intact, so that a bad reload never serves half a
    state.
17. As a Daemon maintainer, I want worker VM evaluation to leave the actor VM's
    action and interface state alone, so that the Daemon stays consistent.
18. As a developer, I want malformed bytecode to fail that Entity loudly, so that
    a corrupt chunk does not look like empty data.
19. As a Daemon maintainer, I want each Entity's read chunks derived from the
    expanded read locators that cover its Media type, so that Logic units carry
    no media field.
20. As a Daemon maintainer, I want an Order set bitmap built from keyed hook
    tuples, so that the Order set form comes from the same evaluation as its
    sequence.
21. As a Daemon maintainer, I want trailing and middle `nil` slots preserved by
    multiple return values and included in the set when another slot is
    non-null, so that missing components keep their place.
22. As a Daemon maintainer, I want a zero-value or all-`nil` hook tuple and an
    uncovered Media type excluded from the Order set, so that the keyless tail
    stays out of the set form.
23. As a Daemon maintainer, I want the builtin identity sequence to follow
    `(media_type, id)` order, so that an omitted View sequence needs no
    configured Order.
24. As a Daemon maintainer, I want a reload to rebuild both the Order sequence
    and the Order set bitmap, so that a config change cannot leave a stale set.

## Implementation Decisions

### 1. Bytecode chunks

Each Entity in the Entity index owns its Lua bytecode. There are two kinds.

- The full-lock chunk is always present. It returns the whole Lock envelope,
  `{ [media] = entity }`. It serves Actions, which can name any well-formed
  `Steps`.
- Read chunks are one per distinct read locator whose first step matches the
  Entity's Media type. Each returns the value at that read's steps, or `nil`
  when the Lock does not hold it. Read sets are derived by expanding each Logic
  unit's `reads` with `expand_locator`, so a unit with no `media` field still
  contributes chunks to every Media type its reads cover.

A chunk is a pure function of the Lock text and, for a read chunk, its locator.
It is built where the Lock is compiled or scanned, while a VM is already open.
It is immutable bytes, so it is safe to share across worker VMs. It lives in RAM
only: LuaJIT bytecode is tied to the LuaJIT build, the GC64 mode and the word
size, so it is never written to disk.

At run time the VM loads the chunk and calls it. The call builds a fresh Lua
value, which becomes the hook argument. The hook never receives the Lock tree
and never receives the chunk itself. A hook that writes to a table value cannot
poison another run.

A changed Lock text replaces the full-lock chunk and every read chunk for that
Entity. A reload that changes only a hook body keeps the read set and reuses
every chunk. A reload that changes the read set adds chunks for new reads, drops
chunks for removed reads and keeps the rest.

During incremental Update pass ingest, the compiled Lock and its chunks are
built once and stored in the Entity record.

### 2. Evaluation from chunks

The media VM evaluates one Entity from its read bytecode chunks, not from
`raw_json` or a typed lock tree. For each read, the VM loads the chunk and calls
it to get a fresh Lua value, then passes that value to the hook. A failed load
fails that Entity loudly. The full-lock chunk is loaded only for Actions. No
intermediate typed Lock, entity tree, normalized object tree or JSON value tree
is allocated for logic evaluation.

The Lua actor and worker VMs accept read chunk handles instead of owning or
cloning a parsed Lock. `LogicEngine` exposes lightweight evaluation inputs: uid,
Media type and read chunk handles, with no JSON work. It also exposes a direct
method to apply evaluated results and rebuild bitmaps and sort caches.
`LogicEngine` stays free of Lua, domain VM types, async and thread-pool
dependencies.

An Order evaluation result records the hook tuple for every covered Entity. The
tuple keeps its exact return length, including trailing `nil` slots. Zero values
or all-`nil` values store a keyless result. A keyed tuple has at least one
non-null slot. An empty string is a valid string slot. Applying results rebuilds
the Order sequence and the Order set bitmap together, using the keyed tuples for
the set. The builtin identity sequence over `(media_type, id)` is owned by Rust
and needs no Order cache or set bitmap.

After all Entity results are collected, the actor VM runs each Grouper `groups`
hook once over the observed group names in natural string order. The hook returns
the ordered group list. The ordered lists are passed into `LogicEngine` as data
with the evaluation results. An error in a `groups` hook fails the whole pass and
keeps the old state. Applying results stores the ordered Grouper group lists and
rebuilds Grouper group bitmaps. When an Entity update changes a Grouper group
list, the hook runs again and the server broadcasts the updated `logic` object.

### 3. One worker pool

A shared helper in the domain layer runs one closure per thread over a shared
cursor. It builds a Rayon pool with a fixed thread count, calls `broadcast`, and
returns one result per thread. It is the only place in the workspace that builds
a pool for Lua work. It does not flatten results.

The thread count rule: the available parallelism when no count is given, never
more than the work, and never zero. It does not correct a count. It only drops
threads with no work.

A worker count is checked where it enters. Zero, or a count above the available
parallelism, is an error that names both numbers. It runs at four boundaries:
configuration load (`compiler.jobs`), the `compile` subcommand's `--jobs`, the
local update pass, and the server update request.

Compile keeps its behaviour and calls the helper instead of building its own
pool. Its worker loops, lazy VM opens, shared cursors, and its rule to drop the
VM after a failed compile stay as they are.

Logic evaluation uses the same shape. Each worker opens a VM lazily through an
opener the caller passes, so a test can count opens without touching the
filesystem. A thread that claims no item opens none. A failed VM open fails the
whole pass, because a pass that evaluated part of the index on a missing config
must not look like a success. A failed lock or a throwing hook fails only that
Entity, and the worker keeps its VM.

Completion order is restored by index. A shared cursor finishes out of order, so
each worker returns its item index with the result, and the caller sorts by
index before handing results back.

### 4. Batch evaluation and the measured gate

Configuration reload, index reset, and startup index build share one batch
evaluation path in the server layer.

The pool cost holds two durations next to the pool.

- `boot` starts as the elapsed time of the configuration load the caller already
  performed at startup or reload. That load also runs discovery, so the estimate
  is too high, which makes the gate prefer the warm actor. The newest
  measurement wins, so a worker VM open replaces it with what a worker actually
  pays.
- `per_item` comes from timing one Entity on the actor's warm VM at the start of
  the pass. That evaluation is kept as the first result, so the measurement
  costs nothing extra.

The gate compares `count × per_item × (threads − 1) / threads` with `boot` in
integer nanoseconds. An unmeasured cost counts as zero, so a pass with no
measurement keeps the warm VM.

When the gate says the pool is not worth it, the rest of the pass runs as one
batched command on the actor's warm VM. The actor is not used as one of the
pool's workers. With one thread the formula is `count × per_item × 0 > boot`,
which is never true, so the actor takes the pass.

Worker VMs evaluate `init.lua` once per worker thread, relying on the
configuration contract in `specs/logic-model`.

### 5. Failure and atomicity

On configuration reload, the Lua actor validates and reloads the configuration
and discovery first. If configuration loading fails, evaluation never runs, and
the previous configuration, VM and Entity index remain intact.

The `LogicEngine` write lock guards the swap of configuration path, Logic units
and evaluated results, so an index query or a concurrent Update pass never
observes half-reloaded state. The swap covers the Filter bitmaps, Grouper group
bitmaps, Order sequences and Order set bitmaps together. A failed reload leaves
the previous sequence and set caches intact.

Evaluation on worker VMs never mutates the Lua actor's own action or interface
VM state beyond the single configuration reload.

### 6. The `d.get` path memo

The memo lives in the `d.get` module, keyed by path text. The module keeps one
Lua table from path text to parsed steps. A string path returns the remembered
steps when present, and otherwise parses, stores and returns them. The memo is a
module-level local, created with the VM and dies with it. No cross-VM sharing
and no lock.

Only string paths are memoized. A list path arrives already parsed and walks as
it is. Validation happens on the first use of a text and only there. A malformed
text is never stored, so it fails on every call. The remembered list is never
handed out, so no caller can mutate it. There is no cap: the memo size is the
number of distinct path texts in the configuration, not the number of Entities.

The `d.get` contract is unchanged: argument count check, nil and empty path
behaviour, literal key reads, numeric segment rules, and `nil` for a missing
step. Nothing outside the `d.get` module changes. No new Rust API is added. The
same function runs during Compile, Logic evaluation and Actions, so the gain is
not limited to Logic evaluation.

## Testing Decisions

- **What makes a good test:** external behaviour at a real seam. A test never
  mocks a VM, a channel or a JSON deserializer. No test asserts the Rayon
  broadcast contract, and no test fakes a worker. The compile suites already run
  real roots through the helper.
- **Seam 1, the domain VM.** Read-chunk evaluation produces the exact evaluated
  result across scalars, lists, nested objects, nulls and node lists. Each run
  gets a fresh value. Malformed bytecode is rejected.
- **Seam 2, the domain parallel batch.** Parallel batch evaluation produces the
  same result as single-VM evaluation for one worker and for several workers.
  Results come back in request order. One broken chunk does not drop its valid
  siblings.
- **Seam 3, the Logic index.** Extracting evaluation inputs and applying
  evaluated outputs updates filters, groupers and orders, and drops stale
  evaluations on reload. It rebuilds both the Order sequence and the Order set
  bitmap. Coverage includes an Order with trailing and middle `nil` slots, an
  empty string slot, zero-value and all-`nil` keyless results, an uncovered Media
  type, a Grouper `groups` hook error keeping the old state, and a group list
  change broadcasting updated `logic`.
- **Seam 4, the worker pool.** The sizing rule is a pure function: it never
  exceeds the item count and never drops to zero. The worker-count rule is
  checked at its four boundaries: configuration load, compile CLI, local update
  pass, and server update request. The gate is pure arithmetic at its boundary:
  one Entity below it uses the actor, one above it uses the pool, and one thread
  always uses the actor. At most one VM per thread and none for a thread with no
  item is asserted through the opener the caller passes.
- **Seam 5, the `d.get` memo.** The existing `d.get` tests pass without edits.
  New tests cover the same path read twice, a malformed path failing on the
  first and second call, a path with numeric segments read twice, and a list
  path still working after a string path is memoized. No test reaches into the
  memo, because a memo has no behavioural fingerprint.
- **End-to-end Daemon tests** live in `specs/logic-model`. This spec owns unit
  runtime tests only.
- **Prior art:** `crates/datamile-domain/src/lua_tests.rs`,
  `crates/datamile-logic/src/tests.rs`, the reload tests in
  `crates/datamile-tests`, and `exp/research/2026-12-14-locks-as-bytecode/`.

## Out of Scope

- Persistent VMs across passes. A reload must re-run `init.lua` in every VM.
- Moving evaluation out of the `LogicEngine` write lock.
- Batching the incremental Update pass ingest.
- Changing `logic.lua` internals: precompiled dispatch lists, batch Lua loops, or
  reducing `pcall` count.
- Changing the `d.get` contract. The memo is internal.
- Memoizing a list path, or caching the result of a read per Entity. The memo
  caches parsing only; the walk still happens per call.
- The bytecode format, its size and its load cost.
- Parallelising `build_cache`.
- Changing the on-disk lock schema.
- Removing subprocess calls or double canonicalization in discovery and helpers.
- Lazy user data JSON proxies, SIMD JSON parsers, or per-hook bytecode and
  upvalue hashing.
- A second thread-pool shape that only Logic uses.
- A tuned constant anywhere in the pool decision.
- Media-specific shortcuts. Nothing may depend on the Media type, the lock
  schema, or which fields a hook reads.
- The content-addressed result cache, which `specs/logic-model` owns.
- The set expression grammar, Order set form semantics and builtin identity
  sequence rules, which `specs/logic-model` owns.
- The View query and groups, which `specs/api-view` owns.
- The action contract and the locator shape, which their specs own.

## Further Notes

- **Bytecode is build-tied.** It lives in RAM only and is never written to disk.
  A changed Lock text replaces the chunks for that Entity.
- **The measurement uses a monotonic clock.** A pass on a loaded machine can pick
  the wrong path once. The next pass re-measures. The cost of a wrong choice is
  bounded by one VM boot, not by correctness.
- **The VM opener is shared.** Compile and Logic already open a VM the same way.
  The helper takes an opener closure, so each keeps its own call. The Logic
  opener also builds a configuration struct and an interface map that a worker
  discards. A small opener that skips those is a reasonable tidy-up inside this
  work.
- **The memo has no behavioural fingerprint.** Contract tests protect
  correctness. The benchmark record under `exp/research/` carries the evidence
  that the speed gain is real.
- **Two Order outputs.** The runtime stores the sequence over the full universe
  and the set bitmap over keyed hook tuples. An omitted set in a View is the
  full universe bitmap. No configured default Order exists.

## Glossary updates

Apply these to `GLOSSARY.md` when this spec is implemented.

- **Read chunk**: Lua bytecode for one Entity and one read. It returns the value
  at the read's steps, or nil.
- **Full-lock chunk**: Lua bytecode for one Entity that returns the whole Lock
  envelope, `{ [media] = entity }`. Actions use it.
- **Bytecode cache**: the in-memory full-lock and read chunks stored in the
  Entity index. Build-tied and never written to disk.
- **Worker pool**: the shared pool shape that runs one Lua VM per thread over a
  shared work cursor.
- **Path memo**: the per-VM map from locator text to parsed steps used by
  `d.get`.
- **Order set bitmap**: the bitmap rebuilt with an Order sequence from keyed
  Entities whose hook tuple has at least one non-null slot.
