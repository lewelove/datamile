# Tickets: logic-runtime

Flow for `specs/logic-runtime` and `specs/api-x` together:

1. `specs/logic-runtime` #1: Bytecode chunks in the Entity index. No blockers.
2. `specs/logic-runtime` #2: Evaluation from chunks. Blocked by logic-runtime #1.
3. `specs/api-x` #1: The action target contract through domain, server, API, and CLI. Blocked by logic-runtime #1 and #2.
4. `specs/api-x` #2: The web app sends one action target object. Blocked by api-x #1.

Verification is batched. Run the scoped test command once per ticket. Run
`devenv shell -- lint` and `devenv shell -- tests` once after ticket 4, not per
ticket. Do not run `devenv shell -- build` during this flow.

Every ticket follows `CODING_STANDARDS.md` and the values in `AGENTS.md`: one
canonical owner, typed boundary parsing, no `get_*` names, no silent fallbacks,
and delete with the replacement.

## #1: [ ] Bytecode chunks in the Entity index

Scope: Each Entity in the Entity index owns Lua bytecode for its full Lock and
for every distinct read locator that covers its Media type. The full-lock chunk
returns the whole Lock envelope, `{ [media] = entity }`. Each read chunk returns
the value at its read steps, or `nil` when the Lock does not hold that path. The
read set comes from expanding every Logic unit's `reads` with `expand_locator`,
so a unit with no `media` field still adds chunks to every Media type its reads
cover. A chunk is a pure function of the Lock text and, for a read chunk, its
locator. Chunks are built from the Lock text while a VM is open, at compile,
scan, or reload, and they live in RAM only. A changed Lock replaces its
full-lock chunk and every read chunk. A reload with the same read set keeps
every chunk. A reload that changes the read set adds new chunks, drops removed
chunks, and keeps the rest. Incremental update ingest stores the compiled
chunks once in the Entity record. `LogicEngine` evaluation inputs carry the uid,
the Media type, and read chunk handles, with no JSON work.

Blocked by: None (can start immediately)

Spec: `specs/logic-runtime/spec.md` sections 1 and 2, Testing Decisions seams 1
and 3, and `docs/adr/0004-bytecode-cache.md`.

TDD tests (in `datamile-domain` and `datamile-logic`):
- building chunks from Lock text returns the whole envelope for the full-lock
  chunk and the exact value for each read chunk across scalars, lists, nested
  objects, nulls, and node lists
- a read path that does not land returns `nil`
- malformed JSON and a bad Lock envelope fail chunk building loudly
- read locators come from every unit's `reads` across all Media types, ignore
  the unit's `media` field, and duplicate reads produce one chunk
- reload gaps list only missing reads, and sync keeps existing chunks, adds new
  chunks, drops removed chunks, and fails when a required chunk is missing
- a changed entity replaces its chunks, and a removed entity drops them
- evaluation inputs carry uid, Media type, and read chunk handles without
  exposing raw JSON

Acceptance criteria:
- [x] `EntityRecord` owns the full-lock chunk and one read chunk per distinct
  covering read locator
- [x] chunk building produces fresh-callable bytecode with the same JSON shapes
  as the Lock decoder, and it fails loudly on bad input
- [x] compile, scan, and incremental ingest attach chunks to each Entity record
- [x] reload keeps unchanged chunks, adds new read chunks, and drops removed
  read chunks
- [x] evaluation inputs carry read chunk handles and no JSON work
- [x] the scoped `datamile-domain` and `datamile-logic` tests pass

Checks: `devenv shell -- cargo test -p datamile-domain -p datamile-logic` once.

## #2: [ ] Evaluation from chunks

Scope: The media VM evaluates one Entity from its read bytecode chunks instead
of decoding `raw_json`. For each covering read, the VM loads the chunk and calls
it to get a fresh Lua value, then passes that value to the hook. A failed chunk
load fails that Entity loudly. The full-lock chunk is loaded only for Actions.
Logic evaluation allocates no typed Lock, entity tree, normalized object tree,
or JSON value tree. The Lua actor and worker VMs accept read chunk handles in
their evaluation requests. Parallel batch evaluation returns one result per
request in request order, gives the same result as a single VM, and isolates a
broken chunk to its own Entity.

Blocked by: #1

Spec: `specs/logic-runtime/spec.md` section 2, Testing Decisions seams 1 and 2,
and `docs/adr/0004-bytecode-cache.md`.

TDD tests (in `datamile-domain` and `datamile-server`):
- read-chunk evaluation matches the expected hook result across scalars, lists,
  nested objects, nulls, and node lists
- each run gets a fresh value, so a hook that writes to a table cannot change
  the next run
- malformed bytecode fails that Entity loudly
- a batch on one worker and a batch on several workers give the same results in
  request order
- one broken chunk fails its Entity while valid siblings still evaluate
- the actor and worker paths both evaluate from read chunk handles

Acceptance criteria:
- [x] the media VM evaluates Logic from read chunks and never decodes
  `raw_json`
- [x] each read call builds a fresh Lua value, and malformed bytecode fails the
  Entity
- [x] the full-lock chunk is not loaded for Logic evaluation
- [x] actor and worker requests carry read chunk handles and return ordered
  results
- [x] the scoped `datamile-domain` and `datamile-server` tests pass

Checks: `devenv shell -- cargo test -p datamile-domain -p datamile-server` once.
