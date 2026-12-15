# One View: candidates, predicates, an order and groups

## Problem Statement

A client builds one screen from separate WebSocket requests: `VIEW_REQUEST` for
the list, `GROUP_REQUEST` for the sidebar and `SHELF_REQUEST` for a saved
selection. The client stitches them, and they can disagree, because each one is
a separate query with its own inputs.

Two more things are missing.

**Composition is pre-declared.** What a client may ask for is fixed by the
**Libraries** in configuration. A client cannot say "these two filters and this
pinned bucket" unless someone already wrote a Library for them.

**A typo looks like a result.** An unknown `order` name falls back to hash-map
order, so the list is silently unordered. An unknown pinned **Grouper** name is
silently ignored, so the whole library comes back. Nothing says the name was
wrong.

## Solution

One endpoint, `POST /api/view`, that answers all of it in one request and one
response:

- **Candidates**: the whole index, or the targets the request names.
- **Predicates**: any list of **Filter** names and pinned **Grouper** buckets,
  combined with `AND`.
- **An Order**: the order the result is walked in.
- **Groups**: zero or more **Groupers**, chained, returned as lists of positions
  in the result.

A View returns no derived values and runs no Lua. It is a query over the index:
candidates, predicate intersections, one precomputed order and one walk for the
groups. Computed header values are deferred to a later spec.

Groups are computed from the returned list itself, so the sidebar and the list
cannot disagree. Every unknown name is a `400` that names the field.

## User Stories

1. As a client developer, I want one request that returns the ordered list and
   the sidebar, so that one screen cannot show two answers that disagree.
2. As a client developer, I want to send an arbitrary list of **Filters** and
   pinned **Grouper** buckets, so that I do not need a **Library** for every
   combination.
3. As a client developer, I want an unknown name to be a `400` that names the
   field, so that a typo never looks like a valid result.
4. As a client developer, I want the result as a list of **Targets**, so that it
   chains straight into `/api/x` and back into `/api/view`.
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
13. As a config author, I want a **Filter** named `default` and an **Order**
    named `default` to replace what an omitted field means, so that a client
    that says nothing gets my choice.
14. As a config author, I want `d.set` to turn a scalar or a list into a bucket
    set, so that a **Grouper** hook stays one line.
15. As a Daemon maintainer, I want a View to be bitmap intersections and one
    walk over a precomputed sorted list, so that a request never runs Lua.
16. As a Daemon maintainer, I want the sidebar computed from the result I am
    already returning, so that the two cannot drift and the cost is one walk.
17. As a Daemon maintainer, I want **Library**, **Cabinet** and **Shelf** out of
    configuration, so that one composition model replaces three.

## Implementation Decisions

### 1. The request

```json
{
  "targets": [ { "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" } ],
  "predicates": [
    { "filter": "owned" },
    { "grouper": "genre", "key": "Noise" }
  ],
  "order": "year",
  "groupers": ["decade", "year"]
}
```

Every field is optional. `targets` omitted means every **Entity**. `predicates`
omitted means the `default` **Filter**. `order` omitted means the `default`
**Order**. `groupers` omitted means none.

`predicates` is one uniform shape: an object with `filter`, or an object with
`grouper` and `key`. No string shorthand, because two shapes in one array is a
rule that grows.

### 2. Candidates: the targets matrix

Candidates are every indexed **Entity**, or the targets the request names. A
View selects entities, so it accepts only **entity targets**: a target with no
`steps`. The two optional fields and what they cause in a View:

| `id` | `steps` | A View request | Why |
| --- | --- | --- | --- |
| absent | absent | accepted: every **Entity** of `media` | a bulk candidate set |
| present | absent | accepted: that one **Entity**, or `404` | a concrete candidate |
| absent | present | `400` | a View returns entities, not values; `steps` never filters candidates |
| present | present | `400` | same rule; naming one entity does not make a value selectable |

- `media` is required and must be a declared **Media type**, else `400`.
- `steps` present is always `400`, with "a view target has no steps; it selects
  entities". It is not ignored and it does not narrow candidates.
- An `id` present must be indexed, else `404`. An absent `id` is a wildcard over
  every **Entity** of that **Media type**.
- Targets are resolved against the in-memory index and deduplicated by
  `(media, id)` in first-reference order, so a wildcard that already covers a
  specific id adds nothing. An empty `targets` list means no candidates.
- The response always contains **concrete entity targets**: `media` plus `id`,
  never `steps`.

One rule, no path length and no first-element special case: a View target is a
target with no `steps`.

### 3. Predicates

Every predicate is a precomputed `RoaringBitmap` per **Media type**, and the
candidates are narrowed by intersecting them. A pinned **Grouper** bucket is the
bitmap of that bucket.

A predicate narrows every **Media type** in scope. A **Media type** the predicate
does not cover contributes no entities, because the intersection is mechanical.
There is no scope check and no `400`.

Unknown names are `400`: an unknown **Filter**, an unknown **Grouper**, a
**Grouper** given without a `key`, or a `key` given with a `filter`.

### 4. The order

The result is walked in the order the named **Order** produced. The built-in
`default` order is the identity order, media type then id, which is what a Lua
`sort` returning `{}` produces once the engine appends the identity to every key.

A configuration may declare a **Filter** named `default` and an **Order** named
`default`, and those replace what an omitted field means. A declared `default`
must cover every declared **Media type**, or the load fails, because a `default`
scoped to albums would break every cross-media View. An Order covers a Media
type when it has one read for that type, so a cross-media `default` Order is one
read per Media type. A declared `default` is listed in the manifest like any
other name.

An unknown `order` is a `400`. There is no fallback, because the old fallback
returned hash-map order and looked like a valid result.

### 5. The response

```json
{
  "targets": [ { "media": "album", "id": "Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11" } ],
  "groups": [
    { "key": "2000s", "indices": [0, 3] },
    { "key": "1990s", "indices": [1, 2] }
  ]
}
```

`targets` is always present and ordered, and every entry is a concrete entity
target: `media` and `id`, no `steps`. `groups` is present only when `groupers`
was requested. A View returns no derived values, so there is no `formatters`
field and no `options` field.

### 6. Groups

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

### 7. Chained Groupers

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

### 8. The manifest

`INIT` and `LOGIC_UPDATE` carry `filters`, `groupers` and `orders`, each a flat
map of name to an entry. Every entry carries `label` and `media`, the list of
Media types the unit covers. A Grouper and an Order also carry `reverse`. A
Grouper also carries `index` and `count`. **Library**, **Cabinet** and **Shelf**
are gone, so the manifest no longer carries `libraries`, `cabinets`, or
precomputed shelf lists.

### 9. What is removed

- `VIEW_REQUEST`, `VIEW_DATA`, `GROUP_REQUEST`, `GROUP_RESULT`, `SHELF_REQUEST`
  and `SHELF_DATA` leave the WebSocket API. `POST /api/view` replaces them.
- `datamile.library`, `datamile.cabinet` and `datamile.shelf` leave the
  configuration. A **Shelf** was a **Filter** and an **Order**, and a client
  preset pairs them.
- The grouped response of the old View, which returned entities inside groups,
  is replaced by groups of positions.

### 10. `d.set`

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

### 11. Cost

Candidates are resolved from the index, predicates are bitmap intersections, and
the order is a walk over a precomputed sorted list. The sidebar is one extra walk
over the result. A View runs no Lua at all. The response always carries
`targets`, even when the caller only wanted the sidebar.

## Testing Decisions

- **What makes a good test:** a real request against a real index, asserting the
  returned `targets` and `groups`, and the status and message of a rejected
  request. A test never inspects bitmaps or caches.
- **Seam 1, the query engine.** The existing `datamile-logic` tests: candidates
  from targets and from the whole index, predicate intersections, the `default`
  order, an unknown name rejected, and groups as positions with the right counts
  and order.
- **Seam 2, the Lua boundary.** The existing `datamile-domain` tests: `d.set`.
- **Seam 3, the Daemon.** The existing `TestServer` tests: one `POST /api/view`
  returning targets and groups, chained groupers, a `400` naming an unknown
  field, a `400` for a target with `steps`, and the manifest without libraries,
  cabinets or shelves.
- **Seam 4, the web app.** The existing `bun test` suite: one request per screen,
  and groups resolved through the returned list.
- **No new seams.** All four exist.

## Out of Scope

- Pagination and limits on a View.
- `OR` and negation in predicates. `AND` only.
- Sorting groups by count. The group order is the **Grouper**'s own.
- Computed values and Formatters. A View returns no derived scalars; a client
  computes a header from data it already holds, or a later spec defines a
  separate read.
- A visual redesign of the web app. The web app must move to `POST /api/view`
  and client presets in the same change.
- The Logic evaluation model, which `specs/logic-model` owns.
- The target shape, which `specs/target-definition` owns.
- The action contract, which `specs/actions` owns.

## Further Notes

- **A View target is a target with no `steps`.** That is the whole rule. The
  optional `steps` key is what turns a target into a value selector, and a View
  never deals in values.
- **Two indexing rules, each in its own domain.** A step index is 1-based
  because it indexes a **Lock** array that Lua also reads. A group position is
  0-based because it indexes a JSON response array the client already holds.
  Neither layer converts the other's numbers.
- **The old `logic` spec is absorbed.** Its `d.set` is here, its query API is
  here, its manifest is here, and its bare-**Lock** hook contract is replaced by
  the read model in `specs/logic-model`.
- **One shape, both directions.** A View returns the same entity target shape a
  request accepts, so a result chains into `/api/x` and back into `/api/view`
  without a translation.
