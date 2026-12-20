# Implementation: logic-model

## Ticket #1: reads and the per-run contract

### Declaration

`crates/datamile-domain/src/logic.lua`:

- `unit_reads(kind, name, def)` accepts `def.reads` as one non-empty string or
  a non-empty list of non-empty strings. It stores the list on the entry and
  derives `def.media` from the first dot segment of each read, deduplicated, so
  the old manifest and views keep working until the contract ticket.
- A unit with no `reads` fails the load.
- `__DATAMILE_GET_LOGIC_MANIFEST` keeps the old fields and adds `reads` to
  filters, groupers and orders.

`crates/datamile-logic/src/manifest.rs`:

- `FilterDef`, `GrouperDef` and `OrderDef` gain `reads: Vec<String>` with
  `one_or_many`.
- `label` becomes `Option<String>` so an absent label has no wire key. The old
  manifest still defaults it in the old path.
- `LogicManifest::validate_reads(&[String]) -> Result<()>` checks every read
  with `datamile_lock::expand_locator`: the locator parses, the first step is a
  declared media type, a unit has at least one read, duplicate reads fail, and
  an Order has exactly one read per media type.

`crates/datamile-domain/src/lua_vm.rs` `evaluate_config` reads the media
manifest to get the declared media names and calls `manifest.validate_reads`.

### Evaluation

`crates/datamile-domain/src/logic.lua` `__DATAMILE_EVALUATE_LOGIC`:

- For each unit, loop over its reads whose first segment equals `media_type`.
- The hook argument is `d.get(entity, steps_text)`, where `steps_text` is the
  read string without its first segment, or nil for a root read.
- One run per covering read. Each run contributes on its own.
- Filter `match` accepts only `true`, `false` or `nil`. Anything else raises
  `filter '<name>' locator '<read>': match returned a <type>, expected true,
  false or nil`.
- Grouper `select` accepts a non-empty string, a list of non-empty strings or
  `nil`. An empty string or a bad element is an error with the same shape.
- Order `sort` accepts zero or more values, each a string, a finite number or
  `nil`. Tables, booleans, NaN and infinities are errors. The Lua code packs
  the multiple return values as `{ n = count, ... }` so trailing nils survive.
- A Lua error inside a hook fails that Entity, as today.

`crates/datamile-domain/src/lua_sort.rs` reads the packed order table: `n`
gives the tuple length, `1..n` are the slots. The old plain-list path stays
for shelf sorts.

`crates/datamile-logic/src/sort.rs` keeps the kind order number < string <
null and the shorter-prefix rule. `SortKey::Tuple` carries the hook tuple.

### Tests

`crates/datamile-domain/src/lua_tests.rs` covers the load rules and the return
contracts. `crates/datamile-logic/src/tests.rs` covers the sort key and the
caches.

## Ticket #2: one universe

`crates/datamile-logic/src/engine.rs`:

- `LogicEngine` owns one uid space `U` across all media types. `next_uid` is
  global.
- `entities: HashMap<u32, EntityRecord>` lives on `LogicEngine`.
- `media_bitmaps: HashMap<String, RoaringBitmap>` maps a media type to its
  entities.
- Filter bitmaps, Grouper group bitmaps, Order sequences and Order set bitmaps
  live on `LogicEngine`, keyed by unit name, over `U`.
- `TypeIndex` disappears. `id_to_uid` and `path_to_uid` are keyed by
  `(media_type, id)` and `(media_type, path)`.
- The old per-media queries keep their behaviour by intersecting with the
  media-type bitmap.
- `LogicEngine::remove_entity_by_id` clears the uid from every bitmap.

No wire change. The existing tests must pass with the same output.

## Ticket #3: order sort and Order caches

- The Order key is the hook tuple. Keyless means zero values, an all-nil tuple
  or an uncovered media type.
- Compare hook tuples slot by slot, then the identity `(media_type, id)` in
  natural order. Keyless entities form a tail in identity order.
- Precompute `identity_rank: Vec<u32>` when the entity set changes.
- Store each Order's sequence over the full universe and its set bitmap over
  keyed entities.
- The sort supports any tuple length. The compact adaptive path from
  `exp/research/2026-12-20-order-sort` is the target representation; a spill
  list covers tuples longer than the inline slots. Tests cover lengths 0, 1, 2,
  5, 6, 8 and 16.

## Ticket #4: Grouper `groups` order

- The loader accepts `groups` as a table of strings or a function; any other
  type fails the load.
- The actor VM runs each `groups` hook once per pass over the observed group
  names in natural order.
- The result must be exactly the observed groups, each once. A missing, extra,
  duplicate, non-string or non-table result fails the pass and keeps the old
  state.
- The ordered list is stored on the engine and used by the wire and View
  output. An Update pass that changes a group list reruns the hook.

## Ticket #5: set and sequence primitives

- `SetExpr` and `Sequence` deserialize from the wire shape in section 8 and 9.
- One validator checks the form, the value types, the declared names and the
  known Grouper groups.
- `LogicEngine::evaluate_set(&SetExpr) -> Result<RoaringBitmap>` evaluates
  every leaf over `U`; `and`, `or` and `not` combine bitmaps.
- `LogicEngine::sequence(&Sequence) -> Vec<u32>` walks the Order sequence or
  the builtin identity sequence, with `reverse`.

## Ticket #6: the `logic` wire beside the old manifest

- `INIT` and `LOGIC_UPDATE` carry a top-level `logic` object with `filters`,
  `groupers` and `orders` maps in natural name order, optional labels and
  Grouper `groups` lists.
- The old `manifest` key stays until the client reads `logic`.

## Ticket #7: remove the old manifest and Library, Shelf, Cabinet

Blocked by ticket #6 and the client migration in `specs/api-view` and
`specs/presets`. Remove the `manifest` key, the three old unit kinds and their
config declarations.
