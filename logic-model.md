# Logic model

Logic units are the engine primitives over compiled Entities. There are three kinds: Filter, Order, and Facet. Each declares what parts of a Lock it reads and one pure hook. The engine runs each unit once per Entity per covering read during configuration load, Reload, Reset, and Update pass, then keeps the evaluated result in the Entity index. A View query runs no Lua.

Logic units carry only engine data: name, reads, hooks, and the Facet value order. They carry no label, description, menu, role, or other interface data. Interface data lives in Presets (`presets.md`).

## One universe

Every Entity in the index has one internal uid. The universe `U` is all indexed Entities across every Media type, in one uid space.

- Filter bitmaps, Facet value bitmaps, Order sequences, and Order keyed bitmaps are all over `U`.
- Media type is a property of an Entity, not a separate index space.
- A unit that covers only some Media types has no bits set for other Media types. Its predicate leaf is still one bitmap over `U`; `not` of that leaf includes the Entities of the other Media types because they are in `U`.
- A sequence walks the full `U`, including keyless Entities, and a predicate then filters it.

## Declarations

```lua
datamile.filter(name, { reads = ..., match = function(value) ... end })

datamile.order(name, { reads = ..., sort = function(value) ... end })

datamile.facet(name, {
  reads = ...,
  select = function(value) ... end,
  values = ..., -- optional
})
```

- `name` is unique within its kind and is the name used by predicates, sequences, splits, and the logic wire.
- `reads` is one lock-rooted locator string or a non-empty list of locator strings. See `locator.md`.
- `match`, `sort`, and `select` are required Lua functions.
- A unit with no reads fails configuration load.

The loader derives coverage from the first segment of each read. A read covers an Entity when its first segment equals the Entity's Media type. A unit with one album read and one film read runs once for each album and once for each film, not twice for one Entity.

## Reads and runs

A read is a lock-rooted locator. Its value for an Entity is the value at the locator's steps inside that Entity's Lock, or `nil` when the Lock holds nothing there. Steps after Media type are not checked against declared Tags, Objects, Images, or Nodes at load time.

Each run receives a fresh value. A hook that writes into a table value cannot change the value that another run receives.

A unit makes one run per Entity per covering read. Each run contributes on its own. There is no merge step, no priority, and no combining.

- For a Filter, `true` adds the Entity to the Filter bitmap. `false` and `nil` contribute nothing. Inserting twice is the same as once.
- For a Facet, one value or each value of a list adds the Entity to that facet value's bitmap. `nil` or an empty list contributes no facet value. A repeated facet value from two reads inserts the Entity once.
- For an Order, each covering read contributes the sort-key tuple for that Entity. The order has one key per Entity, so this requires one read per Media type the Order covers.

Rules:

- A Filter `match` must return `true`, `false`, or `nil`. Any other type fails the Entity evaluation with an error naming the unit, the locator, the received type, and the accepted types.
- A Facet `select` must return a non-empty string, a list of non-empty strings, or `nil`. An empty string, a list containing a non-string or empty string, or another type is an error.
- An Order `sort` returns zero or more Lua values. Each value is a string, a finite number, or `nil`. A table, boolean, `NaN`, or infinity is an error. Lua preserves the number of return values, including trailing `nil` slots, so the hook tuple keeps every slot. Zero values or an all-`nil` tuple means keyless.
- A Lua error raised inside a hook fails that Entity's evaluation and is logged. A wrong return shape fails that Entity the same way.
- An Order takes exactly one read per Media type it covers. Two reads for the same Media type fail configuration load. A fallback chain is written inside one hook over a parent read.

## Facet values order

A Facet has an optional `values` field. It is a table of strings or a function.

- Omitted `values` uses natural string order of the observed facet values.
- A function receives the observed facet values in natural order and returns the ordered list.
- A table is the ordered list.
- The resolved list must contain every observed facet value exactly once, with no extra or missing names, no duplicates, and no non-strings.
- A bad `values` type fails configuration load. A bad result at evaluation time fails the whole evaluation pass and keeps the previous index state.
- The order is the facet value order used by the logic wire and by View bucket order.
- A Facet's `select` deduplicates repeated facet values for one Entity in one run.

## Order sort keys

A sort hook returns a tuple of zero or more values. A keyed tuple has at least one non-null slot. Value order across tuples is:

1. Compare tuple slots left to right.
2. Numbers compare numerically. Strings compare in natural string order. A number sorts before a string, and a number or string sorts before `nil`.
3. A shorter tuple that is a prefix of a longer tuple sorts first.
4. If hook tuples are equal, compare the Entity identity `(media_type, id)` in natural order.
5. A keyless Entity, one with no sort key, an all-`nil` tuple, zero returned values, or an uncovered Media type, sorts after every keyed Entity. Keyless Entities are ordered by identity `(media_type, id)` natural order.

The identity comparison is separate from hook slots and never compares a hook value with an identity value. The order is total and depends only on data, not insertion order or uid. A tuple `("A")` is a prefix of `("A", "B")` and sorts first. `("A", nil)` keeps its second slot, so it sorts after `("A", "B")` and before keyless Entities.

No Order name is special. Any name, including `default`, is an ordinary Order.

## Predicate expression

The `predicate` field of a View request, and a Preset's `predicate` field, carry one `PredicateExpr`. It describes the Entities to select over `U`.

A predicate is `true`, `false`, or an object with exactly one form:

1. `{ "media": "album" }`: all Entities of that Media type.
2. `{ "media": "album", "id": "SAW 85-92" }`: one Entity by identity.
3. `{ "filter": "owned" }`: the named Filter bitmap.
4. `{ "facet": "genre" }`: all Entities with at least one value of the named Facet, the union of its value bitmaps.
5. `{ "facet": "genre", "value": "Ambient" }`: the bitmap of that one facet value.
6. `{ "order": "year" }`: the keyed form of the named Order, all keyed Entities.
7. `{ "and": [ ... ] }`, `{ "or": [ ... ] }`, `{ "not": <predicate> }`.

Evaluation rules:

- `true` is `U`. `false` is empty. Omitted `predicate` means `true`.
- An expression object with more than one form, an unknown key, `{}`, or a non-string value is an error naming the field path.
- An empty `and` is `U`. An empty `or` is empty.
- `and` intersects bitmaps. `or` unions bitmaps. `not` is the complement inside `U`.
- Every unknown Filter, Facet, Order, facet value, or Media type name is an error.
- A known Media type with an unknown id selects nothing, not an error.
- The same object `{ "facet": "genre" }` is also the facet leaf used as an element of a View request `split` and a Preset `split`. In `split` it names a facet to group by; in a predicate it is the bitwise union of that Facet's values.

## Sequence primitive

A View request's `sequence` field and a Preset's `sequence` field carry a `Sequence`: an optional Order name and an optional `reverse` boolean.

- Omitted `sequence` is `{ "reverse": false }`, the builtin identity sequence over `(media_type, id)` in natural order.
- `{ "reverse": false }` has the same meaning as an omitted sequence.
- An explicit object must carry `order`, `reverse`, or both. `{}` is an error.
- `order`, when present, names a declared Order.
- The sequence walks the Order's sequence form: the full universe `U`, including the keyless tail. No Order name is special.
- `reverse: true` reverses the full sequence, including the keyless tail.
- `{ "reverse": true }` with no `order` reverses the builtin identity sequence.
- A View keeps each uid in the predicate's bitmap, in sequence order.

## Logic wire

`INIT` and `LOGIC_UPDATE` carry a `logic` object with the declared primitives:

```json
{
  "logic": {
    "filters": ["main_library", "vapor_memory"],
    "orders": ["az", "default"],
    "facets": {
      "artist_tree": [],
      "chroma": ["Unsorted", "Monochrome", "Bleak", "Standard", "Vivid", "Saturated"]
    }
  }
}
```

- `filters` and `orders` are arrays of names in natural name order.
- `facets` is an object keyed by Facet name in natural name order. Each value is that Facet's ordered facet value array from the `values` order after evaluation, or an empty array before an evaluation pass.
- There are no labels, descriptions, hooks, reads, menus, roles, or preset data in `logic`.
- `LOGIC_UPDATE` replaces `logic`. A pass that changes a Facet's ordered facet values emits `LOGIC_UPDATE` so the wire order is current.

Presets carry the interface layer and are defined in `presets.md`. Interfaces that ignore presets may still read `logic` to discover primitive names and facet value order.

## Load-time rules

- Every unit has a unique non-empty name within its kind.
- Every unit has at least one read, and at least one hook function.
- Every read parses as a lock-rooted locator, and its first step is a declared Media type.
- Duplicate reads inside one unit fail the load.
- An Order has exactly one read per Media type it covers.
- A Facet's `values` is a table of strings, a function, or omitted.
- No read step is checked against declared Tags, Objects, Images, or Nodes. A well-formed read that does not land gives `nil` at runtime.

## Examples

An album tag can be a scalar or a one-element list. A Filter must handle both shapes its read can receive:

```lua
datamile.filter("noise", {
  reads = "album.tags.genre",
  match = function(g)
    if type(g) == "table" then
      for _, name in ipairs(g) do
        if name == "Noise" then return true end
      end
      return false
    end
    return g == "Noise"
  end,
})
```

A Facet with two reads contributes from both and deduplicates:

```lua
datamile.facet("genre_or_style", {
  reads = { "album.tags.genre", "album.tags.styles" },
  select = function(v) return v end,
})
```

A multi-key Order:

```lua
datamile.order("year_then_album", {
  reads = "album.tags",
  sort = function(t)
    return t.date and t.date:sub(1, 4), t.album
  end,
})
```

That returns `("1996", "Richard D. James Album")` for the relevant album and a tuple with a `nil` slot when `date` is missing. A nil value is kept as a slot; a zero-value or all-`nil` return is keyless.

An Order covering two Media types takes one read per type:

```lua
datamile.order("title", {
  reads = { "album.tags.album", "film.tags.title" },
  sort = function(value) return value end,
})
```

## Boundaries

- The predicate grammar is closed. There are no joins, arbitrary comparisons, aggregates, or Lua calls at query time. New predicates come from named primitives, not from new syntax.
- The Media type scopes reads and read chunks only. It is not a separate bitmap space.
- Facet `values` orders facet values. It is engine data used in buckets and `logic`; it is not an interface label.
- Logic units carry no interface data. Interface labels, menus, and roles belong to Presets.
- The bytecode runtime, chunk storage, worker pool, and `d.get` path memo belong to `logic-runtime.md`.
- The View request and response, including `split` and `buckets`, belong to `api-view.md`. The live socket belongs to `ws-view.md`.
