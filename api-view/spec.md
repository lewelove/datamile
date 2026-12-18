# One View: targets, projection, predicate, order and groups

## Problem Statement

A client builds one screen from a list, a sidebar, and the data for each row.
Separate requests can disagree, and the client has to stitch them together.

Composition is pre-declared. What a client may ask for is fixed by the
**Libraries** in configuration. A client cannot say "owned AND (genre Noise OR
style Noise) AND NOT hidden" unless someone already wrote a Library for it.

A typo looks like a result. An unknown `order` name falls back to hash-map
order, so the list is silently unordered. An unknown pinned **Grouper** name is
silently ignored, so the whole library comes back. Nothing says the name was
wrong.

## Solution

One endpoint, `POST /api/view`, that answers the list, the sidebar, and the row
data in one request and one response:

- **Targets**: required and non-empty. Each target names a **Media type**, an
  optional **Entity** id, and an optional **Projection** of the lock branches to
  return.
- **Predicate**: one expression over **Filter** names and pinned **Grouper**
  buckets, combined with `and`, `or` and `not`.
- **An Order**: the order the result is walked in.
- **Groups**: zero or more **Groupers**, chained, returned as lists of positions
  in the result.

A View returns no derived values and runs no Lua. It is a query over the index
plus an optional projection of each matched **Lock**. Computed header values are
deferred to a later spec.

Groups are computed from the returned list itself, so the sidebar and the list
cannot disagree. Every unknown name is a `400` that names the field.

## User Stories

1. As a client developer, I want one request that returns the ordered list and
   the sidebar, so that one screen cannot show two answers that disagree.
2. As a client developer, I want to send an arbitrary predicate expression over
   **Filters** and pinned **Grouper** buckets, so that I do not need a
   **Library** for every combination.
3. As a client developer, I want an unknown name to be a `400` that names the
   field, so that a typo never looks like a valid result.
4. As a client developer, I want the result as a list of view targets, so that I
   can pass one to `/api/x` or read its data through the same view endpoint.
5. As a client developer, I want to restrict a View to targets I already have,
   so that a selection can be narrowed without a round trip through ids.
6. As a client developer, I want a group to be a list of positions in the
   returned list, so that one response carries both without repeating an entity.
7. As a client developer, I want the group order to be the **Grouper**'s own
   order, so that a decade sidebar reads in decade order.
8. As a client developer, I want to chain **Groupers**, so that a decade
   sidebar can open into years without a second request.
9. As a client developer, I want every chained level's positions to point at the
   top-level list, so that I never translate between levels.
10. As a client developer, I want an entity to appear in every group its
    **Grouper** selected, so that a "genre or style" sidebar shows it under both.
11. As a client developer, I want empty groups omitted, so that a sidebar does
    not render rows with nothing behind it.
12. As a client developer, I want `INIT` and `LOGIC_UPDATE` to list the
    **Filters**, **Groupers** and **Orders** with their labels, so that a UI can
    offer them without a config file.
13. As a config author, I want an **Order** named `default` to replace what an
    omitted order means, so that a client that says nothing gets my order.
14. As a config author, I want `d.set` to turn a scalar or a list into a bucket
    set, so that a **Grouper** hook stays one line.
15. As a Daemon maintainer, I want a View to evaluate one bitmap expression and
    intersect it with candidates, then walk one precomputed sorted list, so that
    a request never runs Lua.
16. As a Daemon maintainer, I want the sidebar computed from the result I am
    already returning, so that the two cannot drift and the cost is one walk.
17. As a Daemon maintainer, I want **Library**, **Cabinet** and **Shelf** out of
    configuration, so that one composition model replaces three.
18. As a client developer, I want each target to carry an optional projection,
    so that one request returns the row data I render.
19. As a client developer, I want a target without `id` to read every **Entity**
    of a **Media type**, so that a grid needs one target.
20. As a client developer, I want `projection: [[]]` to return the whole
    **Entity**, so that a detail view needs one concrete target.
21. As a client developer, I want a projected array to keep its source length,
    so that position `j` in the result is source index `j + 1`.
22. As a client developer, I want a missing field to stay absent, so that data
    absence is not an error.
23. As a client developer, I want overlapping targets to merge their
    projections, so that one row carries the union of requested fields.
24. As a client developer, I want a missing `id` to be a `404` and an unknown
    media type or invalid path to be a `400`, so that a wrong request fails
    loudly.
25. As a Daemon maintainer, I want one bitmap per Media type over the one
    universe, so that candidate resolution is fast with or without ids.

## Implementation Decisions

### 1. The request

```json
POST /api/view
{
  "targets": [
    {
      "media": "album",
      "projection": [
        ["tags", "album"],
        ["tags", "albumartist"],
        ["images", "main", 1, "address"]
      ]
    }
  ],
  "predicate": {
    "and": [
      { "filter": "owned" },
      {
        "or": [
          { "grouper": "genre", "bucket": "Noise" },
          { "grouper": "style", "bucket": "Noise" }
        ]
      },
      { "not": { "filter": "hidden" } }
    ]
  },
  "order": "year",
  "groupers": ["decade", "year"]
}
```

- `targets` is required and non-empty. `targets: []` is a `400`.
- A target has exactly the keys `media`, optional `id`, and optional
  `projection`. Any other key is a `400`, including `steps` and `value`.
- `media` is required, non-empty, and a declared **Media type**.
- `id` is optional. Present, it is a non-empty string and selects one
  **Entity**. Absent, it selects every **Entity** of that **Media type**.
  `null` is rejected.
- `projection` is optional. Absent means identity only. Present is a non-empty
  list of paths. `projection: []` is a `400`. `projection: [[]]` returns the
  whole entity.
- `predicate` is optional. Omitted means true, all ones. Its grammar and rules
  are in section 5.
- `order` is optional. Omitted means the `default` **Order**.
- `groupers` is optional. Omitted means none.

The whole universe is one call with one target per **Media type**:

```json
{ "targets": [{ "media": "album" }, { "media": "film" }] }
```

The client knows the **Media types** from `INIT`. It does not loop over endpoint
calls.

### 2. The view target matrix

| `id` | `projection` | Selects | Response `projection` |
| --- | --- | --- | --- |
| absent | absent | every entity of `media` | absent |
| present | absent | that one entity | absent |
| absent | `[paths]` | every entity of `media` | tree for each entity |
| present | `[paths]` | that one entity | tree for that entity |
| absent | `[[]]` | every entity of `media` | whole entity for each |
| present | `[[]]` | that one entity | whole entity |
| absent or present | `[]` | `400` | none |

- A target with `id` absent expands in identity order: **Media type**, then id,
  with natural string compare.
- A target with `id` present resolves to that one **Entity**. A missing id is a
  `404` for the whole request, naming the **Media type** and id.
- Targets are resolved against the in-memory index and deduplicated by
  `(media, id)` in first-reference order. One row per **Entity**.
- Overlapping targets merge their projections for that **Entity**. The merged
  projection is the union of their paths.
- Response entries are in the order the **Order** produced.

### 3. The projection tree

- A projection is a list of paths. Each path is a `Steps` list from
  `specs/target-definition`.
- Paths are entity-rooted. They are validated against the schema of the
  target's **Media type**.
- Paths are combined by shared prefix into one tree. Two paths under one key
  merge.
- A path that is a prefix of another wins. The narrower path adds nothing.
- A leaf value is the value at that path in the entity.
- A key the lock does not hold stays absent. The projection never invents a key
  or a null for a missing object key.
- A path below a declared **Object** is data and is not in the schema. A typo
  there finds nothing and stays absent.
- A path that ends at an array returns the whole array unchanged.

### 4. Arrays

- A projected array has the same length as the source array.
- Position `j`, 0-based, corresponds to source index `j + 1`.
- If source index `j + 1` is selected, the position holds the projected element.
- If it is not selected, the position is null.
- If the source array key is absent, the key stays absent. If the source array is
  empty, the result is an empty array.
- An index above the source length has no position. The client reads it as null
  by a bounds check.

### 5. The predicate expression

There is one universe `U` of all indexed **Entities** across all **Media
types**. Each **Entity** has one uid. **Media type** is a property of the
**Entity**, not a second bitmap space.

**Media type** still scopes reads and read chunks, because a read locator starts
with the **Media type**. It does not scope predicates, Filter bitmaps, Grouper
bucket bitmaps, or Order lists. All of those live in the one universe `U`.

Every named **Filter** is one `RoaringBitmap` over `U`. Every **Grouper** bucket
is one `RoaringBitmap` over `U`, keyed by `(grouper, bucket)`. A unit that
covers only some Media types simply has no bits set for the others.

`predicate` is one expression object with one of five forms:

```text
{ "filter": Name }
{ "grouper": Name, "bucket": Name }
{ "and": [ Expr, ... ] }
{ "or":  [ Expr, ... ] }
{ "not": Expr }
```

- Every expression object has exactly one of those keys. An unknown key, `{}`, a
  `filter` with a `bucket`, a `grouper` without a `bucket`, a `bucket` without a
  `grouper`, or a non-list `and`/`or` is a `400` that names the field and its
  path.
- Unknown **Filter** and **Grouper** names are `400`.
- `and` intersects its child bitmaps. An empty `and` is `U`.
- `or` unions its child bitmaps. An empty `or` is the empty bitmap.
- `not` is the complement inside `U`.
- A unit that covers only some **Media types** has bits set only for the
  **Entities** it ran on. `not` of that leaf includes the other **Entities**,
  because they are in `U`.
- The expression is evaluated once over `U`, then intersected with the
  candidates: `R = C AND P`.
- A mixed-media expression is valid. No scope check runs.

`predicate` omitted means true, the same as `{ "and": [] }`. There is no
declared `default` **Filter**.

### 6. The order

The result is walked in the order the named **Order** produced. There is one
order list over the one universe. The built-in `default` order is the identity
order: sort by `(media_type, id)` with natural string compare for both parts.

A configuration may declare an **Order** named `default`, and it replaces the
built-in default order. A declared `default` must cover every declared **Media
type**, or the load fails. The default is the order a client gets without
asking, so a partial default would silently put every **Entity** of another
**Media type** at the end. An Order covers a **Media type** when it has one read
for that type, so a cross-media `default` Order is one read per **Media type**.
A declared `default` is listed in the manifest like any other name.

For a named Order that does not cover an **Entity**'s **Media type**, that
**Entity** has no hook key. Its key is `Null`, so it sorts last by
`(media_type, id)`. There is no `default` **Filter**. A **Filter** named
`default` is a normal Filter with no special meaning.

An unknown `order` is a `400`. There is no fallback. A fallback would silently
return hash-map order and look like a valid result.

### 7. The response

```json
{
  "targets": [
    {
      "media": "album",
      "id": "AFX - 2005 - Hangable Auto Bulb",
      "projection": {
        "tags": { "album": "Hangable Auto Bulb", "albumartist": "Aphex Twin" },
        "images": { "main": [{ "address": "abc123" }, null] }
      }
    }
  ],
  "groups": [
    { "key": "2000s", "indices": [0] }
  ]
}
```

- The response carries `{ "targets": [...] }`.
- `targets` is always present and ordered. Every entry carries `media` and the
  resolved `id`. `projection` is present only when the request target had
  `projection`.
- `projection` in the request is a list of paths. `projection` in the response
  is the tree. The key name is the same and the direction says which it is.
- A response target is not a request target through `projection`. To read more,
  take `media` and `id` and send a new projection.
- `groups` is present only when `groupers` was requested.
- A View returns no derived values, so there is no `formatters` field and no
  `options` field.

A single-entity read is one concrete target with `projection: [[]]`, no
predicate, no order, and no groupers.

### 8. Groups

Group buckets are global across **Media types**. If an album and a film both
select bucket `Noise` in one **Grouper**, they land in the same group. A client
that wants a per-Media-type sidebar can target one Media type or use separate
**Grouper** names.

A group is a key and a list of **positions in the `targets` array**:

- positions are **0-based**, because they index a JSON response array and a
  client writes `targets[i]`. This is not the 1-based step index convention,
  which indexes a **Lock** array;
- positions are ascending, so a group is already in the View's order;
- a group's count is `indices.length`, so no count field is needed;
- empty groups are omitted;
- the group order is the **Grouper**'s own order, the natural bucket order with
  its `reverse` flag, never the View's order;
- an **Entity** appears in every group its **Grouper** selected, so a union
  **Grouper** puts one position in several groups;
- an **Entity** with no bucket at a level is absent from that level, which is the
  config's job to prevent by returning an `Unknown` bucket.

Groups are computed by walking the ordered result once and reading each
**Entity**'s bucket names for each requested **Grouper**. There is no second
query and no bitmap intersection for this step, so the sidebar is derived from
the list and cannot disagree with it.

### 9. Chained Groupers

`groupers` is a list from the start, even when it holds one name. The response
nests in the same order, and **every level's positions point at the top-level
`targets` array**, so a client never translates between levels.

```json
"groupers": ["decade", "year"]
```

```json
"groups": [
  { "key": "1980s", "indices": [4, 9],
    "groups": [
      { "key": "1982", "indices": [4] },
      { "key": "1989", "indices": [9] }
    ] }
]
```

A chain is a cross-tabulation: an **Entity** appears in the leaf for every
combination of buckets its **Groupers** selected. Nesting multiplies entries when
a **Grouper** returns several buckets per **Entity**, and that is correct.

### 10. The manifest

`INIT` and `LOGIC_UPDATE` carry `filters`, `groupers` and `orders`, each a flat
map of name to an entry. Every entry carries `label` and `media`. Here `media`
is the list of **Media types** the unit can match. It is coverage for matching,
not a separate bitmap space. A Grouper and an Order also carry `reverse`. A
Grouper also carries `index` and `count`. A **Filter** named `default` has no
special meaning. Only an **Order** named `default` has special meaning.

The manifest carries no `libraries`, `cabinets`, or precomputed shelf lists.
Configuration declares no Library, Cabinet, or Shelf.

### 11. Surfaces not in this API

- The WebSocket API carries no `VIEW_REQUEST`, `VIEW_DATA`, `GROUP_REQUEST`,
  `GROUP_RESULT`, `SHELF_REQUEST` or `SHELF_DATA`. `POST /api/view` is the query
  call.
- Configuration declares no `datamile.library`, `datamile.cabinet` or
  `datamile.shelf`. A client preset pairs a Filter and an Order.
- A group is a list of positions, not a list of entities.

### 12. `d.set`

`d.set(value)` turns a scalar or a list into a bucket set. A string becomes
`{ [value] = true }`. A number or boolean becomes a string bucket name. A list
becomes one entry per item. `nil`, an empty string, or an empty list becomes
`{}`. It is the idiom a **Grouper** hook uses, because the new contract requires
a set:

```lua
datamile.grouper("genre", {
  reads = { "album.tags.genre", "album.tags.styles" },
  select = function(v) return d.set(v) end,
})
```

### 13. Selection, validation and errors

- `media` must be declared, else `400`.
- Each projection path must parse and resolve against the schema of the
  **Media type** before any entity is read, else `400`. The schema sections are
  `id`, `location`, `tags`, `objects`, `images`, and `nodes`.
- A missing `id` is a `404` for the whole request.
- Data absence is not an error. A missing value stays absent. A missing array
  element is null.
- An unknown field on a target is a `400`.
- A malformed request body is a `400`.

### 14. Cost

The engine keeps one `RoaringBitmap` per **Media type** over the one universe
`U`, plus one full bitmap of every indexed **Entity**. The union of the Media
type bitmaps equals the full bitmap. They are built with the index, updated on
incremental ingest, and rebuilt on reload and reset.

Candidate resolution: a target without `id` ORs its Media type bitmap into `C`.
A target with `id` does one hash lookup and sets one bit. The predicate
expression evaluates over `U` with bitmap operations, then `R = C AND P`. The
order is one scan over one precomputed sorted list, keeping uids in `R`. The
sidebar is one extra walk over the result. Projection runs one walk per target
only when `projection` is present. A View runs no Lua at all. The response always
carries `targets`, even when the caller only wanted the sidebar.

For a large result, the client sends a minimal projection or uses the slice
pattern: an identity view first, then a view with the visible slice as concrete
targets and a projection.

## Testing Decisions

- **What makes a good test:** a real request against a real index, asserting the
  returned `targets`, `projection` and `groups`, and the status and message of a
  rejected request. A test never inspects bitmaps or caches.
- **Seam 1, the query engine.** The existing `datamile-logic` tests: candidates
  from targets and from multiple Media type targets, each predicate leaf, `and`,
  `or`, `not`, empty `and`, empty `or`, `{}` rejected, mixed-Media-type Filters
  and Grouper buckets, an uncovered Media type under `not`, the default order
  across Media types, a named Order that leaves an uncovered Media type keyless
  and last, an unknown name rejected, and groups as positions with the right
  counts and order.
- **Seam 2, the Lua boundary.** The existing `datamile-domain` tests: `d.set`.
- **Seam 3, the Daemon.** The existing `TestServer` tests: one `POST /api/view`
  returning targets and groups, chained groupers, a `400` naming an unknown
  field, a malformed predicate expression, an unknown predicate name, a `400` for
  a target with an extra field such as `steps` or `value`, a `400` for missing or
  empty `targets`, a `400` for `projection: []`, a `404` for a missing id, a
  `400` for an unknown media type or invalid projection path, a projection tree
  with shared prefixes and prefix wins, array same length with null gaps, an
  overlapping target pair merging projections, a single-entity read with
  `projection: [[]]`, omitted `predicate` returning all candidates, and the
  manifest without libraries, cabinets or shelves.
- **Seam 4, the web app.** The existing `bun test` suite: one request per screen
  with the grid projection, and groups resolved through the returned list.
- **No new seams.** All four exist.

## Out of Scope

- Derived values and Formatters. A View returns no derived scalars. A client
  computes a header from the raw lock projection.
- Pagination and limits. The client sends the slice it wants.
- A general query language. Predicate expressions combine named Logic units
  with `and`, `or` and `not` only.
- Sorting groups by count. The group order is the **Grouper**'s own.
- The action target and contract, which `specs/api-x` owns.
- The media-standards schema payload. The entity shape is a future
  media-standards spec shared by config and client. `INIT` carries the Media
  type list only.
- Image bytes and derivative caching. The image route owns those.
- The type and count summary, text search, and the update command.

## Further Notes

- **A View target is `{ media, id?, projection? }`.** A view selects entities and
  may project their lock data. `steps` and `value` are not view target fields.
- **One view shape, both directions.** A View returns the same `{ media, id }`
  target a view request accepts, so a result chains back into `/api/view`. To
  read data, add a `projection`. To act on it, send it to `POST /api/x`.
- **Request and response share the `projection` key.** In the request it is a
  list of paths. In the response it is the tree.
- **Whole entity has one view spelling.** `projection: [[]]`. `projection: []`
  is a `400`.
- **Projection is per target.** Two targets on one entity merge their paths into
  one row.
- **The wire shape mirrors the lock.** Objects keep their keys and arrays keep
  their length. A client uses one path walker for the lock and the projection.
- **Two indexing rules, each in its own domain.** A step index is 1-based
  because it indexes a **Lock** array that Lua also reads. A group position is
  0-based because it indexes a JSON response array the client already holds.
  Neither layer converts the other's numbers.
- **One universe.** Every **Filter** and **Grouper** bucket is one bitmap over
  all indexed **Entities**. Every **Order** key map and sorted list uses the
  same uid space. **Media type** is a property of the **Entity**, not a separate
  bitmap space. Per-Media-type bitmaps are subsets over the same `U`. `not` is
  the complement in that one universe.
- **No default Filter.** `predicate` omitted is true, all ones. A **Filter**
  named `default` has no special meaning. Only an **Order** named `default`
  replaces an omitted field.
- **Order is a scan.** The result is produced by scanning the precomputed order
  list and keeping uids in `R`. There is no rank map.
