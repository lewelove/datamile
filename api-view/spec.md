# One View: set, sequence, groupers, branches and tree

## Problem Statement

The current query path is split across WebSocket request frames and per-media
caches. `VIEW_REQUEST` names one Media type, one Library, an optional library
filter, an optional Grouper bucket, one sort name, and a reverse flag. It returns
ids only. `SHELF_REQUEST` reads one Shelf. `GROUP_REQUEST` returns a flat bucket
list with counts. Row data arrives separately from `INIT`, `MEDIA_UPDATED`, and
media fetches.

That shape has these problems:

- The list, the sidebar, and the row data come from separate calls. They can
  disagree, and the client stitches them together.
- A View selects one Media type. A mixed-media screen needs several requests and
  a client merge.
- Configuration declares Library, Shelf, and Cabinet. A client cannot express an
  arbitrary set over Filters and Grouper buckets.
- An unknown sort name falls back to hash-map order. An unknown filter or
  Grouper name can be ignored or return an empty set. A typo looks like a valid
  result.
- A group response is a flat bucket list with counts. It is not derived from
  the returned rows.
- The domain owns Library, Shelf, and Cabinet. A new higher-order composition
  needs domain code.
- Row data is not part of the query response. The client fetches and thins locks
  itself.

## Solution

One endpoint, `POST /api/view`, that answers the ordered rows, the sidebar, and
the row data in one request and one response:

- **Set**: one set expression over the set primitives in `specs/logic-model`.
- **Sequence**: one sequence primitive, an Order from `specs/logic-model`.
- **Groupers**: zero or more Grouper names, chained, returned as lists of
  positions in the result.
- **Branches**: optional entity-rooted `Steps` paths returned as each row's
  tree.

The set and sequence primitives belong to `specs/logic-model`. This spec owns
the View request, the projection, the response, and the group positions.

The engine evaluates the set to one bitmap over the one universe `U`, walks the
sequence, and keeps the uids in the set. Groups are computed from the returned
ordered list. The sidebar and the list cannot disagree. A View runs no Lua.

Every unknown name is a `400` that names the field. Presets in `specs/presets`
carry ready-made `set` and `sequence` values that a client sends directly.

## User Stories

1. As a client developer, I want one request that returns the ordered rows and
   the sidebar, so that one screen cannot show two answers that disagree.
2. As a client developer, I want to send a set expression over Filters, Grouper
   groups, media types, entities, and Orders, so that I do not need a Library
   for every combination.
3. As a client developer, I want to name one Order as the sequence, so that the
   result follows a total order over the one universe.
4. As a client developer, I want an unknown set name, sequence name, Grouper
   name, or media type to be a `400` that names the field, so that a typo never
   looks like a valid result.
5. As a client developer, I want omitted `set` to mean `true`, so that a plain
   ordered list needs no expression.
6. As a client developer, I want omitted `sequence` to mean the builtin identity
   sequence over `(media_type, id)`, so that a client that says nothing gets a
   stable order owned by Rust.
7. As a client developer, I want mixed-media rows in one response, so that a
   shelf can hold albums and films in one order.
8. As a client developer, I want each row to carry `media`, `id`, and optional
   `tree`, so that I can read data and build an action target from one row.
9. As a client developer, I want `branches` as one list for all rows, so that a
   single-media screen needs one projection.
10. As a client developer, I want `branches` as a map keyed by media type, so
    that album rows and film rows return different fields in one request.
11. As a client developer, I want `branches: []` to return the full Lock
    envelope, so that a detail view can read the wrapped lock.
12. As a client developer, I want `branches: [[]]` to return the whole entity
    object, so that a detail view can read the unwrapped lock.
13. As a client developer, I want a branch path that does not land to stay
    absent, so that data absence is not an error.
14. As a client developer, I want an array in the tree to keep its source
    length with null gaps, so that position `j` is source index `j + 1`.
15. As a client developer, I want a group to be a list of positions in the
    returned rows, so that one response carries both without repeating an
    entity.
16. As a client developer, I want the group order to be the Grouper's own order,
    so that a decade sidebar reads in decade order.
17. As a client developer, I want to chain Groupers, so that a decade sidebar
    can open into years without a second request.
18. As a client developer, I want every chained level's positions to point at
    the top-level rows, so that I never translate between levels.
19. As a client developer, I want an entity to appear in every group its Grouper
    selected, so that a "genre or style" sidebar shows it under both.
20. As a client developer, I want empty groups omitted, so that a sidebar does
    not render rows with nothing behind it.
21. As a config author, I want no Order name to be special, so that omitted
    sequence always uses the builtin identity sequence.
22. As a config author, I want Presets to carry ready-made `set` and `sequence`,
    so that the client sends a shelf without composing primitives.
23. As a Daemon maintainer, I want a View to evaluate one set bitmap and walk one
    precomputed sequence, so that a request runs no Lua.
24. As a Daemon maintainer, I want the sidebar computed from the result I am
    already returning, so that the two cannot drift and the cost is one walk.
25. As a Daemon maintainer, I want one universe across Media types, so that
    mixed-media sets and orders need no separate path per type.
26. As a Daemon maintainer, I want Library, Shelf, and Cabinet out of the domain,
    so that one generic Preset layer replaces three concepts.

## Implementation Decisions

### 1. The request

```json
POST /api/view
{
  "set": {
    "and": [
      { "filter": "owned" },
      { "order": "year" },
      { "not": { "grouper": "genre", "group": "Noise" } }
    ]
  },
  "sequence": { "order": "year" },
  "groupers": ["decade", "year"],
  "branches": {
    "album": [
      ["tags", "album"],
      ["images", "main", 1, "address"]
    ],
    "film": [
      ["tags", "title"]
    ]
  }
}
```

- `set` is optional. Omitted means the default `true`. Its grammar and
  primitives belong to `specs/logic-model`.
- `sequence` is optional. Omitted means the default `{ "reverse": false }`, the
  builtin identity sequence over `(media_type, id)` owned by Rust.
  `{ "reverse": false }` is the explicit spelling of the default. If present, it
  is an object with optional `order` and optional `reverse`, and at least one of
  them. `{}` is a `400`. `{ "reverse": true }` with no `order` reverses the
  builtin identity sequence. `reverse` reverses the full sequence, including the
  keyless tail. Its primitive belongs to `specs/logic-model`.
- `groupers` is optional. Omitted means no grouping.
- `branches` is optional. Omitted means identity only.
- The request has exactly these keys. Any other key is a `400`.

### 2. Set and sequence

The set expression grammar and the set primitives belong to
`specs/logic-model`. They cover media types, entities, Filters, Groupers,
Orders, and the boolean combinators.

The sequence primitive belongs to `specs/logic-model`. It is an Order reference
with optional `reverse` and walks the full universe, including the keyless
tail. An omitted sequence means the default `{ "reverse": false }`, the builtin
identity sequence over `(media_type, id)` owned by Rust. `reverse` reverses the
full sequence.

The View evaluates the set once over `U` and walks the sequence. It keeps each
uid that the set contains. The result order is the sequence order.

### 3. Projection and tree

`branches` is optional. It has two forms:

- A list of `Steps` paths. It applies to every row.
- A map from Media type to a list of `Steps` paths. Each key must be a declared
  Media type, else `400`. A row whose Media type is absent from the map gets
  identity only.

A branch is one entity-rooted `Steps` path from `specs/locator`. The first step
names a field inside the entity. The server prepends the Media type and reads
from the full Lock.

Tree rules:

- Branches overlay one another. Paths combine by shared prefix into one tree.
- A path that is a prefix of another wins. The narrower path adds nothing.
- A leaf value is the value at that path in the entity.
- A key the Lock does not hold stays absent. The tree never invents a key or a
  null for a missing object key.
- A path that ends at an array returns the whole array unchanged.
- `branches: []` has no branches. It returns the full Lock envelope without a
  thinning walk.
- `branches: [[]]` is one branch with zero steps. It returns the whole entity
  object without a thinning walk.
- The tree root is the full Lock envelope when `branches` is `[]`. The tree root
  is the entity object for every non-empty `branches` list.

Array rules:

- An array in the tree has the same length as the source array.
- Position `j`, 0-based, corresponds to source index `j + 1`.
- If source index `j + 1` is selected, the position holds the selected element.
- If it is not selected, the position is null.
- If the source array key is absent, the key stays absent. If the source array is
  empty, the result is an empty array.
- An index above the source length has no position. The client reads it as null
  by a bounds check.

### 4. The response

```json
{
  "targets": [
    {
      "media": "album",
      "id": "AFX - 2005 - Hangable Auto Bulb",
      "tree": {
        "tags": { "album": "Hangable Auto Bulb", "albumartist": "Aphex Twin" },
        "images": { "main": [{ "address": "abc123" }, null] }
      }
    }
  ],
  "groups": [
    { "group": "2000s", "indices": [0] }
  ]
}
```

- The response carries `targets`, always present and ordered by the sequence.
- Every row carries `media` and the resolved `id`.
- `tree` is present when the request carried `branches`. It is absent when
  `branches` was omitted.
- `groups` is present only when `groupers` was requested.
- A row carries the identity and the tree. To act, build a concrete target from
  `media` and `id` for `/api/x`.
- A single-entity read is a set with `{ "media": "...", "id": "..." }`, no
  groupers, and `branches: [[]]`.

### 5. Groups

Grouper groups are global across Media types. An album and a film that select
group `Noise` in one Grouper land in the same group.

A group has a `group` string and a list of positions in the `targets` array:

- positions are 0-based, because they index a JSON response array and a client
  writes `targets[i]`;
- positions are ascending, so a group is already in the View order;
- a group's count is `indices.length`, so no count field is needed;
- empty groups are omitted;
- the group order is the order of the Grouper `groups` array from `logic`,
  never the View order;
- an entity appears in every group its Grouper selected, so a union Grouper
  puts one position in several groups;
- an entity with no group at a level is absent from that level.

Groups are computed by walking the ordered result once and reading each entity's
group names for each requested Grouper.

### 6. Chained Groupers

`groupers` is a list from the start, even when it holds one name. The response
nests in the same order. Every level's positions point at the top-level
`targets` array.

```json
"groupers": ["decade", "year"]
```

```json
"groups": [
  { "group": "1980s", "indices": [4, 9],
    "groups": [
      { "group": "1982", "indices": [4] },
      { "group": "1989", "indices": [9] }
    ] }
]
```

A chain is a cross-tabulation. An entity appears in the leaf for every
combination of groups its Groupers selected. Nesting multiplies entries when a
Grouper returns several groups per entity.

### 7. Surfaces and Presets

- `POST /api/view` is the query call.
- Configuration declares Filters, Groupers, and Orders.
- Presets in `specs/presets` carry ready-made `set` and `sequence` values, option
  lists, and child references. The client reads a Preset and sends its `set` and
  `sequence` to this endpoint.
- A group is a list of positions in the response.

### 8. Validation and errors

- A malformed request body is a `400`.
- An unknown top-level key is a `400`.
- `set` must match the grammar in `specs/logic-model`, else a `400` that names
  the field path.
- An unknown Filter, Grouper, Order, or Media type name in `set` is a `400`.
- An unknown Grouper group name in `set` is a `400`.
- `sequence` must be omitted or an object with at least one of `order` and
  `reverse`. `{}` is a `400`. Omitted `sequence` and `{ "reverse": false }` mean
  the same. A present `order` must name a declared Order, else a `400`. Unknown
  sequence keys are a `400`.
- Each branch must be a syntactically valid `Steps` list, else a `400` before
  any entity is read.
- A branches map key must be a declared Media type, else a `400`.
- A known Media type and a known id that is absent from the index selects
  nothing.
- Data absence is not an error. A missing value stays absent. A missing array
  element is null.

### 9. Cost

The engine keeps one bitmap per Media type over the one universe `U`, plus the
Filter and Grouper group bitmaps and the Order sequence. A View evaluates one
set expression over `U`, walks one sequence, and keeps uids in the set. The
sidebar is one extra walk over the result. The tree takes one walk per row with
a non-empty branch list. `branches: []` and `branches: [[]]` skip the thinning
walk. A View runs no Lua at all.

## Testing Decisions

- **What makes a good test:** a real request against a real index, asserting the
  returned `targets`, `tree`, and `groups`, and the status and message of a
  rejected request. A test never inspects bitmaps or caches.

- **Seam 1, the query engine.** The existing `datamile-logic` tests cover: set
  expressions from `specs/logic-model`, sequence walk order, omitted set,
  omitted sequence using the builtin identity sequence, `{ "reverse": false }`
  matching an omitted sequence, `{ "reverse": true }` with no `order`, `reverse`
  reversing the full sequence, `sequence: {}` rejected, a user Order named
  `default` treated as ordinary, mixed Media types,
  unknown names rejected, an unknown Grouper group rejected, and groups as
  positions with the right counts and order from the Grouper `groups` list.

- **Seam 2, the Daemon.** The existing `TestServer` tests cover: one
  `POST /api/view` returning rows and groups, chained Groupers, a `400` naming
  an unknown field, a malformed set, an unknown set name, an unknown Grouper
  group, an unknown sequence name, `sequence: {}`, a `400` for an unknown media
  type or malformed branch path, a `400` for an unknown branches map key, a
  `200` with a key absent for a well-formed branch that finds nothing,
  `branches: []` returning the full Lock envelope, `branches: [[]]` returning
  the whole entity object, a branches list for all rows, a branches map per
  media type, shared prefixes and prefix wins, array same length with null gaps,
  omitted set returning all entities in the sequence, omitted sequence using the
  builtin identity sequence, and `{ "reverse": false }` matching an omitted
  sequence.

- **Seam 3, the web app.** The existing `bun test` suite covers: one request per
  screen with a Preset's set and sequence, branches for the row data, and groups
  resolved through the returned rows.

- **No new seams.** All three exist.

## Out of Scope

- Derived values and Formatters. A View returns index results and tree data.
- Pagination and limits. The client sends the slice it wants.
- A general query language. The set and sequence primitives belong to
  `specs/logic-model`.
- Sorting groups by count. The group order is the Grouper `groups` order from
  `logic`.
- The action target and contract, which `specs/api-x` owns.
- The media-standards schema payload. `INIT` carries the Media type list only.
- Image bytes and derivative caching. The image route owns those.
- The type and count summary and the update command.
- Schema validation of branch paths. Step syntax is checked. A well-formed path
  that finds nothing stays absent.
- Library, Shelf, and Cabinet as domain concepts. Presets in `specs/presets`
  carry composition data.

## Further Notes

- **One identity, both endpoints.** A response row carries `media`, `id`, and
  optional `tree`. To act on it, send `{ media, id, steps }` to `POST /api/x`.
- **The request uses `branches`; the response uses `tree`.**
- **Full lock and whole entity have distinct spellings.** `branches: []` returns
  the full Lock envelope. `branches: [[]]` returns the unwrapped Lock, the whole
  entity object.
- **Branches are entity-rooted.** The first step is a field inside the entity.
  The Media type is never written in a branch. The server prepends the Media
  type to read a branch from the full Lock.
- **The wire shape mirrors the Lock.** Objects keep their keys and arrays keep
  their length. A client uses one path walker for the Lock and the tree.
- **Two indexing rules, each in its own domain.** A step index is 1-based
  because it indexes a Lock array that Lua also reads. A group position is
  0-based because it indexes a JSON response array the client already holds.
- **Group order comes from `logic`.** Each Grouper `groups` array is the one
  source of group order for the wire and for View output. There is no Grouper
  reverse flag.
- **One universe.** Every Filter and Grouper group is one bitmap over all
  indexed Entities. Every Order sequence uses the same uid space. Media type is
  a property of the Entity, not a separate bitmap space.
- **Set and sequence belong to `specs/logic-model`.** This spec consumes them.

## Glossary updates

Apply these to `GLOSSARY.md` when this spec is implemented:

- **View tree**: the Lock value returned by a View after applying Branches. The
  response key is `tree`. The root is the full Lock envelope when Branches is
  `[]`, and the Entity object otherwise.
- **View row**: one entry in the response `targets` array. It carries `media`,
  resolved `id`, and optional `tree`.
- **Group**: a group name and the 0-based positions of the View rows in that
  group.
