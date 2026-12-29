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

## Output

An **Update event** is one typed progress record of an Update pass, with the
fields in `wire/system.md`. The `datamile-domain` module `update::output` is
the one **Update output** owner. It owns the `UpdateEvent` text and log
level, the `UpdateSink` trait, the `LogSink` and `FanOutSink` types, and the
`encode_line` function. The CLI and the daemon use these items directly. They
provide only the destination adapters that move text or JSON lines out of
the process.

```rust
pub trait UpdateSink: Send + Sync {
    fn event(&self, event: &UpdateEvent);
}

pub fn encode_line(event: &UpdateEvent) -> Option<String>;
```

`UpdateSink` has one method. An **Update sink** is one receiver of Update
events, such as the daemon log, one control stream, one HTTP stream, or the
CLI log. A sink handles a failed destination alone. It never fails the Update
pass and never stops another sink.

`LogSink` writes event text through the logger at the event level. `Failed`
uses error, `Unchanged` uses debug, and every other event uses info. The text
is the event `Display` text. For example:

```text
Verifying 12 roots (2 dirty)...
Added album 'Aphex Twin - SAW 85-92' (/music/SAW 85-92)
Finished: 12 discovered, 1 added, 0 updated, 11 unchanged, 0 removed, 0 failed.
```

`encode_line` returns the JSON line text for the event object shape from
`wire/system.md`. For example:

```json
{"event":"added","media_type":"album","id":"Aphex Twin - SAW 85-92","dir":"/music/SAW 85-92"}
```

When `encode_line` returns none, that JSON-line sink drops only that event.
Every other sink still receives it, and the pass continues.

`FanOutSink` sends each event to every sink in its list in order. Each daemon
pass uses one **Update output** with the daemon log sink and one stream sink
for each attached HTTP or control request. The CLI offline pass and the CLI
online pass use the same `LogSink`. A stream sink whose receiver is full or
closed detaches itself and ends its stream. The pass continues.

One event has one value on every sink. For example, one `Added` event writes
one `LogSink` line to the daemon log, one JSON line to each attached HTTP or
control stream, and one `LogSink` line to the CLI log. Every path that emits
Update events uses this owner, including failure events sent before a pass
starts. No path formats or serializes an Update event on its own.

## Boundaries

- This document owns pass ingest, Logic update rules, and the Update output.
- The pass publishes one Entity index snapshot. A reader sees either the previous
  Entity index or the new one.
- The pass returns changed ids and facet changes to the server layer. The server
  layer sends update frames and recomputes open Views.
- `wire/system.md` owns the Update event wire shape and stream rules.
- `playback/playback.md` owns when a state publish carries a session frame.
