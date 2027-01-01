# Logic runtime

Owns: Bytecode chunks, the worker pool, the measured gate, the d.get path memo, and configuration swap.
Code homes: crates/datamile-logic, crates/datamile-domain, crates/datamile-server

The runtime evaluates Logic primitives from precompiled bytecode chunks. It stores chunks in RAM, runs them on a shared worker pool or a warm actor VM, applies results atomically to the Entity index, and memoizes `d.get` path parsing per VM.

## Bytecode chunks

Each Entity in the Entity index owns its Lua bytecode. There are two kinds.

- A full-lock chunk is always present. It returns the whole Lock envelope, `{ [media] = entity }`. Actions use it because an action target may name any well-formed Steps path.
- Read chunks are one per distinct read locator whose first step matches the Entity's Media type. Each returns the value at that read's steps, or `nil` for an absent path. Read sets come from expanding each Logic unit's `reads` with `expand_locator`. Every unit contributes chunks for the Media types named by its reads.

A chunk is a pure function of the Lock text and, for a read chunk, its locator. It is built where the Lock is compiled or scanned while a VM is open. It is immutable bytes, safe to share across worker VMs. It lives in RAM only because LuaJIT bytecode is tied to the LuaJIT build, the GC64 mode, and the word size.

At run time a VM loads a chunk and calls it. The call returns a fresh Lua value, which becomes the hook argument or `ctx` value. The hook receives only that fresh value. A hook that writes into a table value cannot poison another run.

A changed Lock text replaces the full-lock chunk and every read chunk for that Entity. A Reload that changes only a hook body keeps the read set and reuses every chunk. A Reload that changes the read set adds chunks for new reads, drops chunks for removed reads, and keeps the rest. During incremental Update pass ingest, the compiled Lock and its chunks are built once and stored in the Entity record.

## Evaluation from chunks

The Media VM evaluates one Entity from its read bytecode chunks. For each read, the VM loads the chunk and calls it to get a fresh Lua value, then passes that value to the hook. A failed chunk load fails that Entity loudly.

`LogicEngine` exposes lightweight evaluation inputs: uid, Media type, and read chunk handles. It also exposes a direct method to apply evaluated results and rebuild bitmaps and sequence caches. It depends on plain data types and stays free of Lua, VM types, async, and thread-pool dependencies.

Applying results:

- A Filter result contributes to its bitmap.
- A Facet result contributes the Entity to zero or more facet value bitmaps.
  After all Entity results are collected, the actor VM runs each Facet `values`
  hook once over the observed facet values in natural string order. The hook
  returns a partial priority list. The resolved facet value list takes the
  observed entries in first-appearance priority order, then appends the
  remaining observed values in natural string order. A function result that is
  not a list, contains a non-string, or contains an empty string fails the
  whole pass and keeps the previous state. Applying results stores the
  resolved facet value list and rebuilds Facet value bitmaps. The `values`
  hook runs once per pass that applies results, including a pass that compiles
  nothing. A changed ordered list sends `CONFIG_UPDATE` so clients fetch the
  current snapshot.
- A Filter or Facet whose hook raises, or returns a wrong shape, fails only that Entity's evaluation. The rest of the pass continues.
- An Order result records the hook tuple for every covered Entity. The tuple keeps its exact return length, including trailing `nil` slots. A keyed tuple has at least one non-null slot. Zero values or an all-`nil` tuple is keyless. An empty string is a valid string slot. Applying results rebuilds the Order sequence and the Order keyed bitmap together from the tuples.
- The builtin identity sequence over `(media_type, id)` is owned by Rust.

## One worker pool

A shared helper in the domain layer runs one closure per thread over a shared work cursor. It builds the pool with a fixed thread count, runs work, and returns one result per worker. It is the only place in the workspace that builds a pool for Lua work. Each worker returns one result for its claimed item.

Thread count rule:

- An omitted count uses the machine's available parallelism.
- The helper caps the thread count at the number of work items, with a minimum of one thread.
- Each boundary validates its count: a value below 1 or above available parallelism is an error naming both numbers.
- The four boundaries that accept a count are configuration load (`compiler.jobs`), the `compile` subcommand `--jobs`, the local Update pass, and the server update request.

Compile uses the shared helper with lazy VM opening, a shared cursor, and a rule to drop the VM after a failed compile.

Logic evaluation uses the same shape. Each worker opens a VM lazily through an opener passed by the caller, so tests can count opens without touching the filesystem. A thread opens its VM when it claims an item. A failed VM open fails the whole pass because partial evaluation against a missing configuration must fail loudly. A failed Lock or a throwing hook fails only that Entity, and the worker keeps its VM.

A shared cursor finishes work out of order. Each worker returns its item index with its result, and the caller restores input order by index before applying results.

## Batch evaluation and the measured gate

Configuration reload, index reset, and startup index build share one batch evaluation path in the server layer. The Update pass evaluates only changed and new Entities as defined in `engine/update.md`.

The choice between the shared pool and the warm actor VM follows measured costs:

- `boot` starts as the elapsed time of the configuration load the caller already performed at startup or reload. That load also runs discovery, so it is an overestimate that makes the gate prefer the warm actor. The newest measurement wins: opening a worker VM replaces `boot` with what a worker actually pays.
- `per_item` comes from timing one Entity on the warm actor VM at the start of the pass. That evaluation is kept as the first result, so the measurement has no extra cost.
- The gate compares `count × per_item × (threads − 1) / threads` with `boot` in integer nanoseconds. An unmeasured cost is zero, so the warm actor takes a pass until measurement exists.
- With one thread, the pool term is zero and the warm actor takes the pass.
- When the gate chooses the pool, workers evaluate the Locks in parallel and the caller restores order. Pool workers are separate VMs, and the actor VM keeps its action and interface state.

Worker VMs run `init.lua` once per worker thread. The runtime opens one VM per worker and runs `init.lua` in each. The warm actor VM keeps its own action and interface state.

## Failure and atomicity

On configuration reload, the Lua actor validates and reloads the configuration and discovery first. If configuration loading fails, the previous configuration, VM, and Entity index stay active.

The `LogicEngine` lock guards reads and the swap of configuration path, Logic units, and evaluated results, so a View query or a concurrent Update pass sees either the previous state or the updated state. The swap covers Filter bitmaps, Facet value bitmaps, Order sequences, and Order keyed bitmaps together. A failed Reload keeps the previous sequences, bitmaps, and facet value lists active.

Worker VMs evaluate Logic only. The Lua actor owns action and interface state.

## `d.get` path memo

The memo lives in the `d.get` module, keyed by path text. It keeps one Lua table from path text to parsed Steps.

- A string path returns remembered steps when present; otherwise it parses, stores, and returns them.
- The memo is a module-level local created with the VM and dies with it. Each VM owns its memo. It holds every string path passed to `d.get` in that VM, from configuration, Actions, and the CLI alike.
- String paths are memoized. A list path validates and copies every step on each call and is not memoized.
- Validation happens on the first use of a text and only there. A malformed text fails on every call.
- The memo keeps its parsed list private. Each caller receives a value from its own walk.
- The memo size is the number of distinct string path texts used in the VM.

The `d.get` contract covers the argument count check, nil and empty path
behavior, literal key reads, numeric segment rules, and `nil` for a missing
step. `d.get` steps index values directly, so a metatable lookup applies.
The same function runs during Compile, Logic evaluation, and Actions, so the
memo benefits every caller. A separate per-Entity object-read memo lives in the
standard library and is described in `config/stdlib.md`.

## Boundaries

- Bytecode lives in RAM only. A reload runs `init.lua` in every VM.
- The pool decision uses measured costs. Each pass measures again.
- The memo caches path parsing.
- This runtime uses the same evaluation path for every Media type and works from chunk handles.
- The predicate grammar, sequence rules, and primitive semantics belong to `engine/logic.md`. The View query belongs to `engine/view.md`. Update pass scope belongs to `engine/update.md`. Chunk handle extraction is an internal contract between the domain VM and `LogicEngine`.
