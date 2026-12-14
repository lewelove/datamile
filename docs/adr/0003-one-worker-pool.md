# One worker pool for every pass that runs Lua VMs on several threads

Compiling entities and evaluating logic both run Lua on several threads, and both are moving onto one shape. The shape lives in one place: `crates/datamile-domain/src/worker_pool`. Compiling uses it today. Logic evaluation keeps its own chunked evaluator until the change that adds its cost gate lands, and that change deletes it.

A pass builds a Rayon pool with a fixed thread count, runs one closure on every thread of it with `broadcast`, and collects what each thread produced. The closure owns its VM. It opens one on its own stack when it takes its first item, and keeps it for the rest of the pass.

## Context

Three passes run Lua on several threads: the domain compile pass, the `compile` subcommand that renders roots, and logic evaluation. Each built its own pool, and each counted its threads its own way. Each also reduced a worker count it could not honour: a configured count above the core count became the core count, and zero became one, with nothing reported.

A worker count is a request the machine either meets or does not. Quietly running fewer workers makes the run disagree with the config, and the user finds out only by timing it. So a count is checked where it enters: the config at load, and every command-line or request override at its own boundary. A count this machine cannot run is an error that names the count and the limit.

What is left for a pass is sizing, not fixing: a thread with no item has nothing to do, and an opener that runs for it costs a full configuration load for nothing. So the count never exceeds the work, and never drops below one.

## Why this shape

`broadcast` gives exactly one closure call per thread, so one VM per thread is a property of the shape, not a rule the caller must remember. A shared cursor over the work lets a fast thread take more items while a slow one is still busy, which a fixed chunk split cannot do.

The VM never leaves the thread that opened it. `mlua::Lua` is neither `Send` nor `Sync`, so a VM cannot be moved to another thread or shared between them. Opening it inside the worker keeps ownership on one stack and needs no `thread_local`, no generation counter, and no rebuild protocol.

The helper takes a worker closure, which the no-go rule against closure inversion would otherwise flag. A thread pool has no other shape: the work has to arrive as a closure. The rule exists to stop a linear load, mutate, save sequence from being hidden inside a callback, and this is not that.

## Considered Options

- **Keep the fixed chunk split:** `par_chunks(len / threads)` produces one task per thread, so there is no work stealing, and one VM is opened per chunk. The VM count then follows the thread count rather than the work, so a large configured `compiler.jobs` opens one VM per chunk.
- **Persistent VMs across passes:** This removes the VM open on a pass whose config did not change. It needs a `thread_local` keyed by pool identity, or a second VM-ownership pattern next to `LuaActor`, and a reload still re-runs `init.lua` in every VM because the hooks are closures in that VM. The gain does not pay for the machinery yet.
- **One actor per worker:** N threads that each own a VM for the process lifetime. This is the most explicit ownership and needs no Rayon, but it repeats the actor loop, and a pass still opens a VM for every thread it uses.
- **No shared helper:** each pass builds its own pool. The shape then stays a convention, and nothing stops a fourth pass from inventing another one.

## Consequences

- `compiler.jobs` above the available parallelism, or zero, fails the config load. A compile pass can no longer use more workers than the machine has threads; if a future pass needs more, it needs its own named setting and its own reason, not a silent cap.

- A caller that needs the work order carries it in what its worker returns, because `broadcast` returns results in thread order, not work order.
- A pass whose pool cannot start reports the pool's error for every item. A pass that cannot open one worker's VM fails the whole pass, because a pass that evaluated part of the index on a missing configuration must not look like a success.
- The thread count rules sit next to the shape, so the difference between a compile pass and a logic pass is stated once, with its reason.
- A pool lives for one pass. Threads and VMs are created and dropped together, so a pass pays one VM open per thread it uses and nothing between passes.
