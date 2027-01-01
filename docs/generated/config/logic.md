# Logic units

```lua
d.filter(name, def)
d.facet(name, def)
d.order(name, def)
d.preset({ role, name }, def)
```

The logic manifest holds the Filters, Facets, Orders, and Presets a
configuration declares. A logic unit carries engine data and hooks. The engine
evaluates it after a Lock is compiled, and the Entity index keeps the result.
Interface text lives in Presets.

## One universe

Every indexed Entity has one uid inside `U`. Media type is a property of an
Entity in that one index. Filter bitmaps, Facet value bitmaps, and Order
sequences all use `U`.

A read covers the Media type named by its first segment. A unit runs once per
Entity per covering read. A unit with an `album` read and a `book` read runs
for each album and each book.

While a Logic hook runs, the execution working directory is the canonical
configuration directory. A relative `d.fs` path resolves from it.

## Reads

Every Filter, Facet, and Order declares `reads`. A read is a lock-rooted
locator whose first step names a Media type.

```lua
d.filter("owned", { reads = "album.info.owned", match = ... })
d.facet("genre", { reads = { "album.tags.genre", "book.tags.genre" }, select = ... })
d.order("alpha", { reads = { "album.tags.album", "book.tags.title" }, sort = ... })
```

- A string names one read. A non-empty list names several.
- An empty string, an empty list, a non-list, a sparse list, a non-string entry,
  and a missing field fail the load.
- A locator that does not parse fails the load.
- A first step that names no declared Media type fails the load.
- A duplicate locator in one unit fails the load.
- An Order takes exactly one read per Media type.
- Steps after the first are syntax-checked only. A step that lands nowhere
  gives `nil` at runtime.

Each unit accepts only the fields its declaration defines. Any other field
fails the load.

## `d.filter`

```lua
d.filter("owned", {
    reads = "album.info.owned",
    match = function(owned) return owned end,
})
```

`match` is required. It receives the value at the read and returns `true`,
`false`, or `nil`. A table, number, string, or other type fails that Entity's
evaluation with an error that names the unit, the locator, and the received
type. `true` adds the Entity to the Filter bitmap. `false` and `nil` add
nothing.

## `d.facet`

```lua
d.facet("genre", {
    reads = "album.tags.genre",
    select = function(genre) return genre end,
    values = function(values) return values end,
})
```

`select` is required. It receives the value at the read and returns a non-empty
string, a list of non-empty strings, or `nil`.

| Return | Facet values |
| --- | --- |
| a non-empty string | one value |
| a list of non-empty strings | one entry per value |
| `{}` or `nil` | no value |

An empty string, a non-string entry, a non-list table, or another type fails
that Entity's evaluation with an error that names the unit, the locator, and
the received type. One Entity adds each value once, even across several reads.

`values` is optional. It defines a partial priority order over the observed
facet values for View buckets and the snapshot.

| Field | Default | Meaning |
| --- | --- | --- |
| `values` | natural order | A table of non-empty strings or a function over the observed values. |

A function receives the observed facet values in natural string order and
returns a priority list. The resolved order deduplicates the priority list by
first appearance, keeps observed entries in that order, and appends the
remaining observed values in natural string order. Unobserved entries are
ignored. Missing observed values and repeated or unobserved priority entries
are valid.

A function result that is not a list, contains a non-string, or contains an
empty string fails the whole evaluation pass and keeps the previous index
active. A function that raises fails the same way. A `values` field that is not
a table or a function, or a table entry that is not a non-empty string, fails
the configuration load.

For example, observed values `Bleak`, `Experimental`, `Standard`, and
`Unsorted` with priority list `Monochrome`, `Bleak`, `Standard`, `Standard`,
`Vivid`, `Saturated` resolve to `Bleak`, `Standard`, `Experimental`,
`Unsorted`.

## `d.order`

```lua
d.order("alpha", {
    reads = "album.tags.album",
    sort = function(album) return album end,
})
```

`sort` is required. It receives the value at the read and returns zero or more
values. Each value is a non-empty or empty string, a finite number, or `nil`.
The return count is the tuple length, so trailing `nil` slots stay. Zero values
or an all-`nil` tuple mean keyless. A table, boolean, function, thread, `NaN`,
or infinity fails that Entity's evaluation with an error that names the unit,
the locator, and the received type.

A key sorts by these rules:

1. Compare tuple slots left to right.
2. Numbers compare numerically. Strings compare in natural string order. A
   number sorts before a string, and a number or string sorts before `nil`.
3. A shorter tuple that is a prefix of a longer tuple sorts first.
4. Equal tuples break by the Entity identity `(media type, id)` in natural
   order.
5. A keyless Entity sorts after every keyed Entity.

## `d.preset`

```lua
d.preset({ "shelf", "ambient" }, {
    label = "Ambient",
    description = "Quiet albums",
    predicate = { filter = "owned" },
    sequence = { order = "alpha" },
    split = { { facet = "genre" } },
    presets = { { "action", "play" } },
})
```

A Preset is a named interface record. Its identity is `[role, name]`. Both
parts match `[a-z0-9_]+` and contain at least one non-digit. A duplicate
`(role, name)` fails the load.

| Field | Default | Meaning |
| --- | --- | --- |
| `label` | none | Optional non-empty display text. |
| `description` | none | Optional non-empty second line of display text. |
| `action` | none | Optional declared Action name offered by this Preset. |
| `predicate` | none | A ready-made View predicate. |
| `sequence` | none | A ready-made View sequence. |
| `split` | none | A ready-made non-empty View split list. |
| `presets` | none | Ordered child Preset references as `[role, name]` pairs. |

The definition is closed. Any other field fails the load. `predicate` is
validated with the View predicate grammar. `sequence` is validated with the
View sequence grammar. `split` names declared Facets and rejects an empty list
and duplicate Facet names. `action` names a declared Action. Every child
reference must name an existing Preset, must not repeat in one list, and the
reference graph must be acyclic.

Presets are emitted verbatim. A field appears on the wire exactly when the
declaration contains it. Role and name keys use natural name order. Reference
lists keep declaration order.

## Snapshot sections

`GET /api/init` and the socket `INIT` frame carry these top-level sections:

```json
{
  "revision": 42,
  "media": ["album", "film"],
  "filters": ["main_library", "vapor_memory"],
  "orders": ["az", "default"],
  "facets": {
    "artist_tree": [],
    "chroma": ["Unsorted", "Monochrome"]
  },
  "presets": {},
  "actions": ["play", "queue"]
}
```

- `media` lists declared Media type names in natural name order.
- `filters` and `orders` list declared names in natural name order.
- `facets` maps each Facet name in natural name order to its ordered facet value
  list after an evaluation pass, or `[]` before a pass.
- `presets` holds every Preset nested by role and name in natural name order.
- `actions` lists declared Action names in natural name order.
- `revision` increases on each state publish that changes state. Browser-local
  UI state does not change it.

`INIT` and `GET /api/init` carry this snapshot. `CONFIG_UPDATE` announces that
the snapshot changed after a configuration reload or a facet value order
change.

## Evaluation

The engine runs each Filter, Facet, and Order once per Entity per covering
read.

- `match` runs for Filters.
- `select` runs for Facets.
- `sort` runs for Orders.
- A hook that raises an error or returns a wrong shape fails that Entity's
  evaluation. The daemon logs the error and the Entity contributes nothing to
  Filter, Facet, or Order results. The rest of the pass continues.
- After all Entity evaluations, each Facet `values` hook runs once over the
  observed facet values. A function result that is not a list, contains a
  non-string, or contains an empty string fails the pass and keeps the previous
  index active.
- An Update pass re-evaluates changed and new Entities. Clean Entities keep
  their stored results. A configuration reload re-runs every hook against the
  stored Lock text.

## Validation

| Check | Error |
| --- | --- |
| the unit declares only allowed fields | the unit and unknown field are named |
| the unit declares `reads` | the unit must declare at least one read |
| every locator parses | the locator is not valid |
| the first step names a declared Media type | the read names an undeclared Media type |
| no locator appears twice | the unit declares a duplicate read |
| an Order has one read per Media type | the order takes one read per Media type |
| required hook is a function | the unit is missing its hook function |
| Facet `values` is a table of non-empty strings, a function, or omitted | the Facet and field are named |
| Preset identity, fields, references, cycles, and queries | the Preset and field are named |
