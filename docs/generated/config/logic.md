# Logic units

```lua
d.filter(name, def)
d.grouper(name, def)
d.order(name, def)
d.library(name, def)
d.shelf(name, def)
d.cabinet(name, def)
d.preset({ role, name }, def)
```

The logic manifest: the filters, groupers, orders, libraries, shelves, and
cabinets a configuration declares. A logic unit is pure data plus hooks. The
engine evaluates it after a Lock is compiled, and the Entity index keeps the
result.

## Reads

Every Filter, Grouper, and Order declares `reads`. A read is a lock-rooted
locator whose first step names a Media type.

```lua
d.filter("owned", { reads = "album.objects.info", label = "Owned", match = ... })
d.grouper("genre", { reads = { "album.tags.genre", "film.tags.genre" }, select = ... })
```

- A string names one read. A list names several.
- An empty string, an empty list, a non-list, a sparse list, a non-string entry,
  and a missing field all fail the load.
- A locator that does not parse fails the load.
- A first step that no media root declares fails the load.
- A duplicate locator in one unit fails the load.
- An Order takes exactly one read per media type.
- Steps after the first are not checked against the schema. A step that does
  not land gives `nil` at runtime.

The unit runs once per Entity per covering read, and its coverage is the set of
Media types named by the first step of its reads. A leaf locator is the form to
prefer. A root read, such as `album`, lets the hook read any field under the
entity, and a typo in the hook becomes `nil` at runtime.

## Common fields

| Field | Default | Meaning |
| --- | --- | --- |
| `reads` | required | The lock-rooted locators the unit reads. |
| `label` | none | Optional text a client shows. |

If `label` is absent, the wire has no `label` key. A client falls back to the
declared name.

## `d.filter`

```lua
d.filter("owned", {
    reads = "album.objects.info",
    label = "Owned",
    match = function(info) return info.owned end,
})
```

`match` receives the value at the read. It must return `true`, `false`, or
`nil`. Any other value fails that Entity with an error that names the unit, the
locator, and the received type. `true` adds the Entity to the filter. A unit
with no `match` function never matches.

## `d.grouper`

```lua
d.grouper("genre", {
    reads = "album.tags.genre",
    label = "Genre",
    groups = function(groups) return groups end,
    select = function(genre) return genre end,
})
```

`select` receives the value at the read. It returns a non-empty string, a list
of non-empty strings, or `nil`.

| Return | Buckets |
| --- | --- |
| a non-empty string | one bucket |
| a list of non-empty strings | one bucket per entry |
| `{}` or `nil` | no bucket |

An empty string, a non-string entry, a non-list table, or another type fails
that Entity with an error that names the unit, the locator, and the received
type.

| Field | Default | Meaning |
| --- | --- | --- |
| `groups` | natural order | A table of strings or a function that orders all group names. |
| `index` | `false` | Show the bucket as an index entry. |
| `count` | `true` when `index` is `false` | Record the Entity count per bucket. |
| `reverse` | `false` | Reverse the bucket order. |

`groups` is a table of strings or a function. A function receives the observed
group names in natural order and returns the ordered list. An omitted field
keeps natural order. The result must contain each observed group exactly once.
A missing group, extra group, duplicate, non-string, or non-list result fails
the whole pass and keeps the previous state.

Buckets follow the ordered `groups` list. A value missing from the list falls
back to natural order. The daemon always sends a count per bucket, whatever
`count` says. Only `index` changes the payload a client receives today.

## `d.order`

```lua
d.order("alpha", {
    reads = "album.tags.album",
    label = "A-Z",
    sort = function(album) return album end,
})
```

`sort` receives the value at the read. It returns zero or more values. Each
value is a string, a finite number, or `nil`. The return count is the tuple
length, so trailing `nil` slots stay. Zero values or all-`nil` values mean
keyless. An empty string is a valid string value. A unit with no `sort`
function produces no key.

A table, boolean, function, thread, `NaN`, or infinity fails that Entity with an
error that names the unit, the locator, and the received type.

| Field | Default | Meaning |
| --- | --- | --- |
| `reverse` | `false` | Reverse the finished list. |

### Sort keys

A sort key is a tuple of hook return values, compared slot by slot:

1. Numbers compare by value. Integers and floats mix.
2. Strings compare in natural order.
3. A number sorts before a string, and a string or number sorts before `nil`.
4. A shorter tuple that is a prefix of a longer tuple sorts first.
5. Equal hook tuples break by the Entity identity, so the order does not depend
   on insertion order.

A keyless Entity forms a tail after every keyed Entity.

## `d.library`

```lua
d.library("library", {
    media = "album",
    label = "Library",
    filters = { "owned" },
    groupers = { "genre" },
    orders = { "alpha" },
    match = function(_entity) return true end,
})
```

| Field | Default | Meaning |
| --- | --- | --- |
| `match` | none | The eligibility predicate. |
| `filters` | empty | Filter names a view can apply. |
| `groupers` | empty | Grouper names a view can group by. |
| `orders` | empty | Order names a view can sort by. |

`match` receives one entity and returns any truthy value. A library with no
`match` function never contains an entity.

The three name lists are the targets a client can offer for this library. Each
name must exist, and its media scope must cover every media type of the library.
A broken target fails the load.

The filter, grouper, and order lists do not decide the view. They limit what a
client can ask for.

## `d.shelf`

```lua
d.shelf("recent", {
    media = "album",
    label = "Recent",
    match = function(_entity) return true end,
    sort = function(entity) return entity.tags.date end,
})
```

| Field | Default | Meaning |
| --- | --- | --- |
| `match` | none | Which entities the shelf holds. |
| `sort` | none | The shelf's own order. |
| `reverse` | `false` | Reverse the shelf order. |

`sort` uses the same sort values as an order. A shelf view can be re-sorted by a
declared order, which keeps only the entities the shelf holds.

## `d.cabinet`

```lua
d.cabinet("default", {
    media = "album",
    label = "Music",
    shelves = { "recent" },
    orders = { "alpha" },
})
```

A cabinet groups the shelves and orders a client offers together.

| Field | Default | Meaning |
| --- | --- | --- |
| `shelves` | empty | Shelf names the cabinet offers. |
| `orders` | empty | Order names the cabinet offers. |

Each name must exist, and its media scope must cover every media type of the
cabinet. A broken name fails the load.

## `d.preset`

```lua
d.preset({ "shelf", "ambient50" }, {
    label = "Ambient 50",
    set = { order = "ambient50_position" },
    sequence = { order = "ambient50_position" },
    filters = { "owned" },
    orders = { "ambient50_position" },
    groupers = { "decade" },
    presets = { { "shelf", "other" } },
})
```

A Preset is a named container over Logic units. Its identity is a two-element
list `[role, name]`. The role is free-form text the client uses to pick a
renderer, and the domain carries it as data.

| Field | Default | Meaning |
| --- | --- | --- |
| `label` | none | Optional non-empty text a client shows. |
| `set` | `true` | The ready-made View set expression. |
| `sequence` | `{ "reverse": false }` | The ready-made View sequence. |
| `filters` | empty | Ordered Filter names for a client menu. |
| `orders` | empty | Ordered Order names for a client menu. |
| `groupers` | empty | Ordered Grouper names for a client menu. |
| `presets` | empty | Child Preset references as `[role, name]` pairs. |

The definition carries no `media` field, and an unknown field fails the load.
Both identity strings match `[a-z0-9_]+` and contain at least one non-digit. A
duplicate `(role, name)` fails the load.

Every name in `filters`, `orders`, and `groupers` must exist in its kind, and
every child reference must name an existing Preset. A duplicate name in a list
fails the load. The Preset graph must be acyclic. `set` and `sequence` are
validated as data with the same rules as a View request. Every error names the
Preset and the field.

The logic layer validates a Preset at configuration load and never evaluates
it. `INIT` and `LOGIC_UPDATE` carry the full Preset map in a top-level
`presets` object beside `logic`, nested by role and then name. Each entry
always carries `set` and `sequence`; an omitted `label` has no key; references
stay two-element arrays; child Presets are not inlined; and list order is kept.

## The read value

A Filter, Grouper, or Order hook receives the value at its read, not the whole
Lock. Each run gets a fresh deep copy, so a hook cannot change the value that
the next run sees.

A root read, such as `album`, gives the whole compiled entity:

| Field | Value |
| --- | --- |
| `id` | the entity id |
| `location` | `{ kind = "dir", path = <entity dir> }` |
| `tags` | the tag map |
| `objects` | the object map |
| `images` | the image namespaces |
| `nodes` | the node lists, with their tags and objects |

```lua
d.filter("has_tracks", {
    reads = "album",
    match = function(entity)
        return #(entity.nodes.track or {}) > 0
    end,
})
```

## Evaluation

The engine runs each Filter, Grouper, and Order once per Entity per covering
read.

- `match` runs for filters, libraries, and shelves.
- `select` runs for groupers.
- `sort` runs for orders and for a shelf's own sort.
- A hook that raises an error fails the evaluation of that entity. The daemon
  logs the error and indexes the entity with no logic result, so one broken
  hook does not stop the pass.
- A wrong return shape fails that Entity the same way, with an error that names
  the unit, the locator, and the received type.
- A unit that returned `false` or `nil` is absent from the result. The caches
  only read names that matched.

The evaluation runs again when the configuration reloads. A reload re-runs every
hook against the stored Lock text, so no Lock is recompiled.

## Validation

Phase 0 checks every logic unit before discovery.

| Check | Error |
| --- | --- |
| the unit declares `reads` | the unit must declare at least one read |
| every locator parses | the locator is not valid |
| the first step names a declared media type | the unit reads an undeclared media type |
| no locator appears twice | the unit declares a duplicate read |
| an Order has one read per media type | the order takes one read per media type |
| a library or cabinet target exists | the unit references an unknown target |
| the target covers the unit's media types | the target does not declare a media type |

## A full example

```lua
d.library("library", {
    media = "album",
    label = "Library",
    filters = { "owned" },
    groupers = { "genre" },
    orders = { "alpha" },
    match = function(_album) return true end,
})

d.filter("owned", {
    reads = "album.objects.info",
    label = "Owned",
    match = function(info) return info.owned end,
})

d.grouper("genre", {
    reads = "album.tags.genre",
    label = "Genre",
    select = function(genre) return genre end,
})

d.order("alpha", {
    reads = "album.tags.album",
    label = "A-Z",
    sort = function(album) return album end,
})

d.shelf("recent", {
    media = "album",
    label = "Recent",
    match = function(_album) return true end,
    sort = function(album) return album.tags.date end,
})

d.cabinet("default", {
    media = "album",
    label = "Music",
    shelves = { "recent" },
    orders = { "alpha" },
})
```
