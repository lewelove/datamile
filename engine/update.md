# Update pass

Owns: Update pass scope, changed-only Logic evaluation, facet value hook pass, and atomic publish.
Code homes: crates/datamile-domain, crates/datamile-server

An Update pass compiles dirty and new Entities, evaluates Logic for them, and
publishes one new Entity index. Only one Update pass runs at a time.

## Scope and evaluation

Discovery from the Lua Media declarations defines the complete root set. A
pass scope is one of three kinds: all roots, a set of Entity keys, or a
removal scope over vanished and affected directories.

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

A path conflict aborts the whole pass and keeps the previous Entity index
active. An upsert that fails for another reason refuses that Entity: the pass
drops its state entry and continues with the rest.

A hook error or a wrong hook return shape for one Entity fails only that
Entity's evaluation. The engine logs it, and that Entity contributes nothing to
Filter, Facet, or Order results. The rest of the pass continues.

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

## Boundaries

- This document owns pass ingest and Logic update rules.
- The pass publishes one Entity index snapshot. A reader sees either the previous
  Entity index or the new one.
- The pass returns changed ids and facet changes to the server layer. The server
  layer sends update frames and recomputes open Views.
- Update progress and per-Entity compile logs stay on the update request
  stream.
- `playback/playback.md` owns when a state publish carries a session frame.
