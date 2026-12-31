# Update pass

Owns: Update pass scope, changed-only Logic evaluation, facet value hook pass, atomic publish, Update event text, and Update logging.
Code homes: crates/datamile-domain, crates/datamile-server

An Update pass compiles dirty and new Entities, evaluates Logic for them, and
publishes one new Entity index. Only one Update pass runs at a time.

## Scope and evaluation

Discovery from the Lua Media declarations defines the complete root set. The
scope type is `UpdateScope`. A pass scope is one of three kinds:
`UpdateScope::All`, `UpdateScope::Entities` over Entity keys, or
`UpdateScope::Removal` over the removed paths and the affected Entity
directories. `ForceMode::Preserve` checks state entries and compiles only
dirty roots. `ForceMode::Force` compiles every root.

A pass runs Discovery and Compile for its requested scope. The pass evaluates
Logic for every Entity root it compiled, that is, every dirty or new root.
A dirty root whose Lock bytes did not change is still evaluated and upserted;
only its broadcast is suppressed. Entities that stay clean keep their stored
Logic results.

For a removed Entity, the pass drops its stored Logic results.

The scope narrows compilation only. A pass reports removals for every Media
type, whatever its scope.

After all Entity evaluations, the pass runs each Facet `values` hook over the
observed facet values. It rebuilds Filter bitmaps, Facet value bitmaps, Order
sequences, and Order keyed bitmaps. The pass reuses stored Filter, Facet, and
Order results for clean Entities because their Lock bytes and hook code stay the
same. A configuration Reload replaces hook code and uses the full batch
evaluation path in `engine/runtime.md`.

## Atomic publish

The pass builds the next Entity index on a copy of the current index. It
publishes the copy only when every step succeeds:

- Entity Logic evaluation, then the Entity upsert with the ownership check
  in `model/locations.md`.
- The Facet `values` hook result.
- The sequence and bitmap rebuild.

The pass commits state entries and removes vanished state entries only after
the Entity index accepts the pass. A path conflict or another whole-pass
failure aborts the pass and keeps the previous Entity index and previous state
entries active, so the next preserving pass retries the same new, changed, and
removed roots. An offline pass has no Entity index and commits state after
compile.

An upsert that fails for another reason refuses that Entity: the accepted
pass drops its state entry, emits one `Failed` event for it, and continues
with the rest.

A hook error or a wrong hook return shape for one Entity fails only that
Entity's evaluation. The pass emits one `Failed` event for it, and that Entity
contributes nothing to Filter, Facet, or Order results. The rest of the pass
continues.

A pass with no compiled or removed Entity still runs the Facet `values` hooks,
rebuilds the caches, and swaps in the new index. It publishes no update frame
when nothing changed; see "Result".

## Result

The pass returns the added and updated Entity ids grouped by Media type, the
removed ids, and the discovered and unchanged counts. A dirty recompile whose
Lock bytes are unchanged counts as unchanged and is not a changed id. The pass
also reports whether any Facet ordered value list changed. The server uses the
result to send `CONFIG_UPDATE` when a Facet ordered value list changed and
`MEDIA_UPDATE` for each Media type with a changed or removed id. A pass with no
changed or removed id and no Facet change publishes nothing and advances no
revision.

## Output

An **Update event** is one typed progress record of an Update pass, with the
fields in `wire/system.md`. The pass takes one callback for Update events.
The callback is the only delivery seam. The pass calls the callback once for
each event in emission order.

The `datamile-domain` module `update` owns `UpdateEvent`, the compile entry
`compile_update`, the state commit result `StateCommit`, the combined pass
entry `run_update`, the `log_event` function, and the `encode_line` function.
A caller that owns an Entity index calls `compile_update`, ingests and
validates the outcome, then commits state through `MediaEngine::commit_pass`.
An offline caller uses `run_update`, which compiles and commits state in one
call.

```rust
pub fn run_update(
    scope: UpdateScope,
    force: ForceMode,
    jobs: Option<usize>,
    on_event: &dyn Fn(&UpdateEvent),
) -> Result<PassOutcome>;

pub fn log_event(event: &UpdateEvent);

pub fn encode_line(event: &UpdateEvent) -> String;
```

`run_update` calls `on_event` once for each Update event. The CLI and the
daemon choose their callbacks in `clients/cli.md` and `wire/system.md`.

`log_event` writes through the `log` facade at the event level. `Failed`
uses error, `Unchanged` uses debug, and every other event uses info. The
logger filter decides which lines appear. The text is the event `Display`
text:

| Event | `Display` text |
| --- | --- |
| `Started` | `Verifying {discovered} roots ({dirty} dirty)...` |
| `Added` | `Added {media_type} '{id}' ({dir})` |
| `Updated` | `Updated {media_type} '{id}' ({dir})` |
| `Unchanged` | `Unchanged {media_type} '{id}' ({dir})` |
| `Removed` | `Removed {media_type} ({dir})` |
| `Failed` with `dir` | `Failed {media_type} ({dir}): {error}` |
| `Failed` without `dir` | `Failed {media_type}: {error}` |
| `Finished` | `Finished: {discovered} discovered, {added} added, {updated} updated, {unchanged} unchanged, {removed} removed, {failed} failed.` |

For example:

```text
Verifying 12 roots (2 dirty)...
Added album 'Aphex Twin - SAW 85-92' (/music/SAW 85-92)
Failed album (/music/Broken): bad hook
Finished: 12 discovered, 1 added, 0 updated, 10 unchanged, 0 removed, 1 failed.
```

A failure that stops a started pass before it produces a result has
`media_type` `-` and `dir` null, so its `Display` text is
`Failed -: <error>`. A failure before a pass starts is an ordinary command or
control error and emits no Update event.

`encode_line` returns the one JSON line text for the event object shape from
`wire/system.md`. Every Update event produces exactly one line, and the line
has no newline. For example:

```json
{"event":"added","media_type":"album","id":"Aphex Twin - SAW 85-92","dir":"/music/SAW 85-92"}
```

`log_event` never fails the pass. A logger write failure is a logging
failure. The server hands each encoded event to the connection writer without
waiting for the client. The pass continues and logs every event.

Update progress and per-Entity failures are carried as Update events. Every
per-Entity failure emits one `Failed` event for that Entity. This covers
compile, Logic hook, state record, and upsert failures.

## Boundaries

- This document owns pass ingest, Logic update rules, Update event text,
  Update logging, `log_event`, and `encode_line`.
- The pass publishes one Entity index snapshot. A reader sees either the previous
  Entity index or the new one.
- The pass returns changed ids and facet changes to the server layer. The server
  layer sends update frames and recomputes open Views.
- `wire/system.md` owns the Update event wire shape and stream rules.
- `playback/playback.md` owns when a state publish carries a session frame.
