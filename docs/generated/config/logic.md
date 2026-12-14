# Logic units

```lua
d.filter(name, def)
d.grouper(name, def)
d.order(name, def)
d.library(name, def)
d.shelf(name, def)
d.cabinet(name, def)
```

The logic manifest: the filters, groupers, orders, libraries, shelves, and
cabinets a configuration declares. A logic unit is pure data plus hooks. The
engine evaluates it after a Lock is compiled, and the Entity index keeps the
result.

## The media scope

Every logic unit must declare `media`.

```lua
d.filter("owned", { media = "album", label = "Owned", match = ... })
d.filter("long", { media = { "album", "book" }, label = "Long", match = ... })
```

- A string names one media type.
- A list names several. A repeated name counts once.
- An empty string, an empty list, a non-string entry, and a missing field all
  fail the load.
- A name that no media root declares fails the load.

A unit runs only for the media types it names, so two media types can reuse an
id without leaking matches into each other.

## Common fields

| Field | Default | Meaning |
| --- | --- | --- |
| `media` | required | The media types the unit applies to. |
| `label` | the unit name | The text a client shows. |

The label falls back to the declared name when it is left out.

## `d.filter`

```lua
d.filter("owned", {
    media = "album",
    label = "Owned",
    match = function(entity) return entity.objects.info.owned end,
})
```

`match` receives one entity and returns any truthy value. A `false` or `nil`
result leaves the entity out of the filter. A unit with no `match` function
never matches.

## `d.grouper`

```lua
d.grouper("genre", {
    media = "album",
    label = "Genre",
    select = function(entity) return entity.tags.genre end,
})
```

`select` returns one bucket value or a list of them.

| Return | Buckets |
| --- | --- |
| a string | one bucket |
| a number or a boolean | one bucket, converted to text |
| a list | one bucket per non-empty entry |
| `""` or `nil` | no bucket |

| Field | Default | Meaning |
| --- | --- | --- |
| `index` | `false` | Show the bucket as an index entry. |
| `count` | `true` when `index` is `false` | Record the Entity count per bucket. |
| `reverse` | `false` | Reverse the bucket order. |

Buckets sort by value in natural order, so `2` comes before `10`.

The daemon always sends a count per bucket, whatever `count` says. Only `index`
changes the payload a client receives today.

## `d.order`

```lua
d.order("alpha", {
    media = "album",
    label = "A-Z",
    sort = function(entity) return entity.tags.album end,
})
```

`sort` returns one sort value for the entity. A unit with no `sort` function
produces no key.

| Field | Default | Meaning |
| --- | --- | --- |
| `reverse` | `false` | Reverse the finished list. |

### Sort values

A sort value is a string, a number, a boolean, `nil`, or a list of those. A list
is a tuple, compared item by item.

The order is total:

1. Two numbers compare by value. Integers and floats mix.
2. Two booleans compare `false` before `true`.
3. Two strings compare in natural order.
4. Two tuples compare element by element. A shorter prefix sorts first.
5. Values of different kinds compare by rank: bool, number, string, tuple,
   null.

A `nil` key sorts last. An empty list also means `nil`.

A key that JSON cannot hold fails the evaluation and names the unit. That
covers a nested table, a map, an index below 1, a non-finite number, a function,
and a thread.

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

## The entity argument

A logic hook receives the compiled entity, not the surface a client sees.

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
    media = "album",
    match = function(entity)
        return #(entity.nodes.track or {}) > 0
    end,
})
```

## Evaluation

The engine evaluates every unit declared for the entity's media type.

- `match` runs for filters, libraries, and shelves.
- `select` runs for groupers.
- `sort` runs for orders and for a shelf's own sort.
- A hook that raises an error fails the evaluation of that entity. The daemon
  logs the error and indexes the entity with no logic result, so one broken
  hook does not stop the pass.
- A unit that returned `false` or `nil` is absent from the result. The caches
  only read names that matched.

The evaluation runs again when the configuration reloads. A reload re-runs every
hook against the stored Lock text, so no Lock is recompiled.

## Validation

Phase 0 checks every logic unit before discovery.

| Check | Error |
| --- | --- |
| the unit declares `media` | the unit must declare at least one media type |
| every declared media type exists | the unit declares an unknown media type |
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
    media = "album",
    label = "Owned",
    match = function(album) return album.objects.info.owned end,
})

d.grouper("genre", {
    media = "album",
    label = "Genre",
    select = function(album) return album.tags.genre end,
})

d.order("alpha", {
    media = "album",
    label = "A-Z",
    sort = function(album) return album.tags.album end,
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
