# Logic runtime

The runtime evaluates Logic primitives from precompiled bytecode chunks. It stores chunks in RAM, runs them on a shared worker pool or a warm actor VM, applies results atomically to the Entity index, and memoizes `d.get` path parsing per VM.

## Bytecode chunks

Each Entity in the Entity index owns its Lua bytecode. There are two kinds.

- A full-lock chunk is always present. It returns the whole Lock envelope, `{ [media] = entity }`. Actions use it because an action target may name any well-formed Steps path.
- Read chunks are one per distinct read locator whose first step matches the Entity's Media type. Each returns the value at that read's steps, or `nil` when the Lock does not hold it. Read sets come from expanding each Logic unit's `reads` with `expand_locator`, so a unit with no `media` field still contributes chunks to every Media type its reads cover.

A chunk is a pure function of the Lock text and, for a read chunk, its locator. It is built where the Lock is compiled or scanned while a VM is open. It is immutable bytes, safe to share across worker VMs. It lives in RAM only because LuaJIT bytecode is tied to the LuaJIT build, the GC64 mode, and the word size. Bytecode is never written to disk.

At run time a VM loads a chunk and calls it. The call returns a fresh Lua value, which becomes the hook argument or `ctx` value. The hook never receives the Lock tree or the chunk. A hook that writes into a table value cannot poison another run.

A changed Lock text replaces the full-lock chunk and every read chunk for that Entity. A Reload that changes only a hook body keeps the read set and reuses every chunk. A Reload that changes the read set adds chunks for new reads, drops chunks for removed reads, and keeps the rest. During incremental Update pass ingest, the compiled Lock and its chunks are built once and stored in the Entity record.

## Evaluation from chunks

The Media VM evaluates one Entity from its read bytecode chunks, not from `raw_json` or a typed Lock tree. For each read, the VM loads the chunk and calls it to get a fresh Lua value, then passes that value to the hook. A failed chunk load fails that Entity loudly.

No intermediate typed Lock, normalized object tree, or JSON value tree is allocated for Logic evaluation. `LogicEngine` exposes lightweight evaluation inputs: uid, Media type, and read chunk handles. It also exposes a direct method to apply evaluated results and rebuild bitmaps and sequence caches, and it stays free of Lua, VM types, async, and thread-pool dependencies.

Applying results:

- A Filter result contributes to its bitmap.
- A Facet result contributes the Entity to zero or more facet value bitmaps. After all Entity results are collected, the actor VM runs each Facet `values` hook once over the observed facet values in natural string order. The hook returns the ordered facet value list, which must contain each observed facet value exactly once. A bad result fails the whole pass and keeps the old state. Applying results stores the ordered facet value list and rebuilds Facet value bitmaps. When a Facet's ordered facet value list changes, the hook runs again and the server broadcasts the updated `logic` object.
- A Filter or Facet whose hook raises, or returns a wrong shape, fails only that Entity's evaluation. The rest of the pass continues.
- An Order result records the hook tuple for every covered Entity. The tuple keeps its exact return length, including trailing `nil` slots. A keyed tuple has at least one non-null slot. Zero values or an all-`nil` tuple is keyless. An empty string is a valid string slot. Applying results rebuilds the Order sequence and the Order keyed bitmap together from the tuples.
- The builtin identity sequence over `(media_type, id)` is owned by Rust and needs no Order cache or keyed bitmap.

## One worker pool

A shared helper in the domain layer runs one closure per thread over a shared work cursor. It builds the pool with a fixed thread count, runs work, and returns one result per worker. It is the only place in the workspace that builds a pool for Lua work. It does not flatten or reorder results on its own.

Thread count rule:

- With no count, use the machine's available parallelism.
- Never use more threads than there is work.
- Never use zero threads.
- The helper does not silently reduce a requested count that is too large. A count is checked where it enters: zero, or above available parallelism, is an error naming both numbers.
- The four boundaries that accept a count are configuration load (`compiler.jobs`), the `compile` subcommand `--jobs`, the local Update pass, and the server update request.

Compile keeps its behavior and calls the shared helper instead of building its own pool. Its worker loops, lazy VM opening, shared cursors, and rule to drop the VM after a failed compile stay the same.

Logic evaluation uses the same shape. Each worker opens a VM lazily through an opener passed by the caller, so tests can count opens without touching the filesystem. A thread that claims no item opens no VM. A failed VM open fails the whole pass because evaluating part of the index against a missing configuration must not look like success. A failed Lock or a throwing hook fails only that Entity, and the worker keeps its VM.

A shared cursor finishes work out of order. Each worker returns its item index with its result, and the caller restores input order by index before applying results.

## Batch evaluation and the measured gate

Configuration reload, index reset, and startup index build share one batch evaluation path in the server layer.

The choice between the shared pool and the warm actor VM follows measured costs:

- `boot` starts as the elapsed time of the configuration load the caller already performed at startup or reload. That load also runs discovery, so it is an overestimate that makes the gate prefer the warm actor. The newest measurement wins: opening a worker VM replaces `boot` with what a worker actually pays.
- `per_item` comes from timing one Entity on the warm actor VM at the start of the pass. That evaluation is kept as the first result, so the measurement costs no extra work.
- The gate compares `count × per_item × (threads − 1) / threads` with `boot` in integer nanoseconds. An unmeasured cost counts as zero, so a pass with no measurement keeps the warm actor.
- With one thread, the formula is `count × per_item × 0 > boot`, never true, so the warm actor takes the pass.
- When the gate chooses the pool, workers evaluate the Locks in parallel and the caller restores order. The actor VM is not used as one of the pool's workers.

Worker VMs run `init.lua` once per worker thread. Configuration `init.lua` has no once-only side effects; the runtime opens one VM per worker and runs `init.lua` in each. The warm actor VM keeps its own action and interface state.

## Failure and atomicity

On configuration reload, the Lua actor validates and reloads the configuration and discovery first. If configuration loading fails, evaluation never runs, and the previous configuration, VM, and Entity index remain intact.

The `LogicEngine` write lock guards the swap of configuration path, Logic units, and evaluated results, so a View query or a concurrent Update pass never observes half-reloaded state. The swap covers Filter bitmaps, Facet value bitmaps, Order sequences, and Order keyed bitmaps together. A failed Reload leaves the previous sequences, bitmaps, and facet value lists active.

Evaluation on worker VMs never mutates the Lua actor's action or interface state beyond the one configuration reload.

## `d.get` path memo

The memo lives in the `d.get` module, keyed by path text. It keeps one Lua table from path text to parsed Steps.

- A string path returns remembered steps when present; otherwise it parses, stores, and returns them.
- The memo is a module-level local created with the VM and dies with it. There is no cross-VM sharing and no lock.
- Only string paths are memoized. A list path arrives already parsed and walks as it is.
- Validation happens on the first use of a text and only there. A malformed text is never stored, so it fails on every call.
- The remembered list is never handed out, so no caller can mutate it.
- There is no cap. The memo size is the number of distinct path texts in the configuration, not the number of Entities.

The `d.get` contract is unchanged: argument count check, nil and empty path behavior, literal key reads, numeric segment rules, and `nil` for a missing step. The same function runs during Compile, Logic evaluation, and Actions, so the memo benefit is not limited to Logic evaluation.

## Boundaries

- Bytecode lives in RAM only and is never persisted. Persistent VMs across passes are out of scope; a reload runs `init.lua` in every VM.
- There is no tuned constant in the pool decision. A wrong measured choice is corrected by the next pass.
- The memo caches parsing only. It does not cache read results or list paths.
- No Media-specific shortcuts exist. Nothing in this runtime depends on the Lock schema or which fields a hook reads.
- The content-addressed result cache is not part of this model.
- The predicate grammar, sequence rules, and primitive semantics belong to `logic-model.md`. The View query belongs to `api-view.md`. Chunk handle extraction is an internal contract between the domain VM and `LogicEngine`.
