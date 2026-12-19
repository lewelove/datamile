# One View: targets, branches, tree, predicate, order and groups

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
  optional **Entity** id, and an optional **Branches** list of entity-rooted
  paths to return.
- **Predicate**: one expression over **Filter** names and pinned **Grouper**
  buckets, combined with `and`, `or` and `not`.
- **An Order**: the order the result is walked in.
- **Groups**: zero or more **Groupers**, chained, returned as lists of positions
  in the result.

A View returns index results and a lock tree. It runs no Lua. Computed header
values are deferred to a later spec.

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
12. As a config author, I want an **Order** named `default` to replace what an
    omitted order means, so that a client that says nothing gets my order.
13. As a Daemon maintainer, I want a View to evaluate one bitmap expression and
    intersect it with candidates, then walk one precomputed sorted list, so that
    a request never runs Lua.
14. As a Daemon maintainer, I want the sidebar computed from the result I am
    already returning, so that the two cannot drift and the cost is one walk.
15. As a Daemon maintainer, I want **Library**, **Cabinet** and **Shelf** out of
    configuration, so that one composition model replaces three.
16. As a client developer, I want each target to carry optional branches, so that
    one request returns the row data I render.
17. As a client developer, I want a target without `id` to read every **Entity**
    of a **Media type**, so that a grid needs one target.
18. As a client developer, I want `branches: []` to return the full **Lock** and
    `branches: [[]]` to return the whole **Entity**, so that a detail view can
    choose the wrapped or unwrapped lock.
19. As a client developer, I want an array in the tree to keep its source length,
    so that position `j` in the result is source index `j + 1`.
20. As a client developer, I want a missing field to stay absent, so that data
    absence is not an error.
21. As a client developer, I want overlapping targets to merge their branches,
    so that one row carries the union of requested paths.
22. As a client developer, I want a missing `id` to be a `404` and an unknown
    media type or malformed branch path to be a `400`, so that a wrong request
    fails loudly.
23. As a Daemon maintainer, I want one bitmap per Media type over the one
    universe, so that candidate resolution is fast with or without ids.
24. As a client developer, I want the request `branches` and the response `tree`
    to have different names, so that a client type shows input and output
    without guessing.

## Implementation Decisions

### 1. The request

```json
POST /api/view
{
  "targets": [
    {
      "media": "album",
      "branches": [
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
  `branches`. Any other key is a `400`.
- `media` is required, non-empty, and a declared **Media type**.
- `id` is optional. Present, it is a non-empty string and selects one
  **Entity**. Absent, it selects every **Entity** of that **Media type**.
  `null` is rejected.
- `branches` is optional. Absent means identity only. Present is a list of
  entity-rooted `Steps` paths. `branches: []` returns the full lock envelope.
  `branches: [[]]` returns the unwrapped lock, the whole entity object. To read
  a branch, the server prepends the **Media type** and reads from the full
  lock.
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

| `id` | `branches` | Selects | Response `tree` |
| --- | --- | --- | --- |
| absent | absent | every entity of `media` | absent |
| present | absent | that one entity | absent |
| absent | `[paths]` | every entity of `media` | tree for each entity |
| present | `[paths]` | that one entity | tree for that entity |
| absent | `[]` | every entity of `media` | full lock for each |
| present | `[]` | that one entity | full lock |
| absent | `[[]]` | every entity of `media` | whole entity for each |
| present | `[[]]` | that one entity | whole entity |

- A target with `id` absent expands in identity order: **Media type**, then id,
  with natural string compare.
- A target with `id` present resolves to that one **Entity**. A missing id is a
  `404` for the whole request, naming the **Media type** and id.
- Targets are resolved against the in-memory index and deduplicated by
  `(media, id)` in first-reference order. One row per **Entity**.
- Overlapping targets merge their branches for that **Entity**. The merged
  branches are the union of their paths. If any target on that **Entity** has
  `branches: []`, the merged result is the full lock envelope. If no target has
  `branches: []` but one has `branches: [[]]`, the merged result is the whole
  entity object.
- Response entries are in the order the **Order** produced.

### 3. The tree

- A branch is one entity-rooted `Steps` path from `specs/locator`. The first
  step names a field inside the entity. The **Media type** is never written in a
  branch. To read a branch, the server prepends the **Media type** and reads
  from the full lock.
- `branches` is a list of branches. Paths are checked for step syntax only.
  They are not checked against a declared data schema.
- Branches overlay one another. Paths are combined by shared prefix into one
  tree. Two paths under one key merge.
- A path that is a prefix of another wins. The narrower path adds nothing.
- A leaf value is the value at that path in the entity.
- A key the lock does not hold stays absent. The tree never invents a key or a
  null for a missing object key.
- Every path is data navigation. A well-formed path that finds nothing stays
  absent.
- A path that ends at an array returns the whole array unchanged.
- `branches: []` has no branches. It returns the full lock envelope without a
  thinning walk.
- `branches: [[]]` is one branch with zero steps. The server prepends the
  **Media type**, so the branch becomes `[media]`. It returns the whole entity
  object without a thinning walk.
- The tree root is the full lock envelope when `branches` is `[]`. The tree root
  is the entity object for every non-empty `branches` list. The **Media type**
  key appears only in the full lock envelope, never as a branch step or in an
  entity-rooted tree.

### 4. Arrays

- An array in the tree has the same length as the source array.
- Position `j`, 0-based, corresponds to source index `j + 1`.
- If source index `j + 1` is selected, the position holds the selected element.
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

`predicate` omitted means true, the same as `{ "and": [] }`. Only an **Order**
named `default` has special meaning. A **Filter** named `default` is a normal
Filter.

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
A declared `default` is listed with the other Logic units like any other name.

The key construction, including the `Null` tail and the appended
`(media_type, id)`, belongs to `specs/logic-model`.

An unknown `order` is a `400`. A fallback would silently return hash-map order
and look like a valid result.

### 7. The response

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
    { "key": "2000s", "indices": [0] }
  ]
}
```

- The response carries `{ "targets": [...] }`.
- `targets` is always present and ordered. Every entry carries `media` and the
  resolved `id`. `tree` is present when at least one merged target for that row
  had `branches`.
- The request uses `branches`, a list of paths. The response uses `tree`, the
  returned lock value. The tree is the full lock envelope for `branches: []` and
  an entity-rooted tree otherwise.
- A row carries the identity and the tree. To read more or act, build a target
  from `media` and `id`. `/api/view` accepts `{ media, id?, branches? }`.
  `/api/x` accepts `{ media, id?, steps? }`.
- `groups` is present only when `groupers` was requested.
- A View returns index results and tree data. Computed values belong to a later
  spec.

A single-entity read is one concrete target with `branches: [[]]`, no predicate,
no order, and no groupers.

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
  configuration's job to prevent by returning an `Unknown` bucket.

Groups are computed by walking the ordered result once and reading each
**Entity**'s bucket names for each requested **Grouper**. The sidebar is derived
from the list and cannot disagree with it.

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

### 10. Surfaces

- `POST /api/view` is the query call.
- Configuration declares Filters, Groupers, and Orders. A client preset pairs a
  Filter and an Order.
- A group is a list of positions in the response.

### 11. Selection, validation and errors

- `media` must be declared, else `400`.
- Each branch must be a syntactically valid `Steps` list, else `400` before
  any entity is read. An empty branch is allowed and returns the entity object.
  `branches: []` is allowed and returns the full lock envelope. Steps are not
  checked against a declared data schema.
- A missing `id` is a `404` for the whole request.
- Data absence is not an error. A missing value stays absent. A missing array
  element is null.
- An unknown field on a target is a `400`.
- A malformed request body is a `400`.

### 12. Cost

The engine keeps one `RoaringBitmap` per **Media type** over the one universe
`U`, plus one full bitmap of every indexed **Entity**. The union of the Media
type bitmaps equals the full bitmap. They are built with the index, updated on
incremental ingest, and rebuilt on reload and reset.

Candidate resolution: a target without `id` ORs its Media type bitmap into `C`.
A target with `id` does one hash lookup and sets one bit. The predicate
expression evaluates over `U` with bitmap operations, then `R = C AND P`. The
order is one scan over one precomputed sorted list, keeping uids in `R`. The
sidebar is one extra walk over the result. The tree takes one walk per target
only when `branches` has a non-empty branch. `branches: []` and `branches: [[]]`
skip the walk. A View runs no Lua at all. The response always carries `targets`,
even when the caller only wanted the sidebar.

For a large result, the client sends a minimal branch list or uses the slice
pattern: an identity view first, then a view with the visible slice as concrete
targets and branches.

## Testing Decisions

- **What makes a good test:** a real request against a real index, asserting the
  returned `targets`, `tree` and `groups`, and the status and message of a
  rejected request. A test never inspects bitmaps or caches.
- **Seam 1, the query engine.** The existing `datamile-logic` tests: candidates
  from targets and from multiple Media type targets, each predicate leaf, `and`,
  `or`, `not`, empty `and`, empty `or`, `{}` rejected, mixed-Media-type Filters
  and Grouper buckets, an uncovered Media type under `not`, the default order
  across Media types, a named Order that leaves an uncovered Media type keyless
  and last, an unknown name rejected, and groups as positions with the right
  counts and order.
- **Seam 2, the Daemon.** The existing `TestServer` tests: one `POST /api/view`
  returning targets and groups, chained groupers, a `400` naming an unknown
  field, a malformed predicate expression, an unknown predicate name, a `400` for
  a target with an extra field, a `400` for missing or empty `targets`, a `404`
  for a missing id, a `400` for an unknown media type or malformed branch path,
  a `200` with the key absent for a well-formed branch path that finds nothing,
  a `200` with the full lock envelope for `branches: []`, a `200` with the whole
  entity object for `branches: [[]]`, a tree with shared prefixes and prefix
  wins, array same length with null gaps, an overlapping target pair merging
  branches, an overlapping pair with `branches: []` returning the full lock
  envelope, an overlapping pair with `branches: [[]]` returning the whole entity
  object, a single-entity read with `branches: [[]]`, and omitted `predicate`
  returning all candidates.
- **Seam 3, the web app.** The existing `bun test` suite: one request per screen
  with the grid branches, and groups resolved through the returned list.
- **No new seams.** All three exist.

## Out of Scope

- Derived values and Formatters. A View returns index results and tree data. A
  client computes a header from the raw tree.
- Pagination and limits. The client sends the slice it wants.
- A general query language. Predicate expressions combine named Logic units
  with `and`, `or` and `not` only.
- Sorting groups by count. The group order is the **Grouper**'s own.
- The action target and contract, which `specs/api-x` owns.
- The media-standards schema payload. The entity shape is a future
  media-standards spec shared by configuration and client. `INIT` carries the
  Media type list only.
- Image bytes and derivative caching. The image route owns those.
- The type and count summary, text search, and the update command.
- Schema validation of branch paths. Step syntax is checked. A well-formed path
  that finds nothing stays absent.

## Further Notes

- **A View target is `{ media, id?, branches? }`.** A view selects entities and
  may return their lock data as a tree.
- **One identity, both endpoints.** A response row carries `media`, `id`, and
  optional `tree`. To read more or act, build a target from `media` and `id`.
  To read data, add `branches`. To act on it, send `{ media, id, steps? }` to
  `POST /api/x`.
- **The request uses `branches`; the response uses `tree`.** A client type shows
  which is input and which is output.
- **Full lock and whole entity have distinct spellings.** `branches: []` returns
  the full lock envelope. `branches: [[]]` returns the unwrapped lock, the whole
  entity object.
- **Tree is per target.** Two targets on one entity merge their branches into
  one row. If any target has `branches: []`, the row carries the full lock
  envelope. If no target has `branches: []` and one has `branches: [[]]`, the row
  carries the whole entity object.
- **Branches are entity-rooted.** The first step is a field inside the entity.
  The **Media type** is never written in a branch. The server prepends the
  **Media type** to read a branch from the full lock. The entity-rooted tree has
  no **Media type** key.
- **The wire shape mirrors the lock.** Objects keep their keys and arrays keep
  their length. A client uses one path walker for the lock and the tree.
- **Two indexing rules, each in its own domain.** A step index is 1-based
  because it indexes a **Lock** array that Lua also reads. A group position is
  0-based because it indexes a JSON response array the client already holds.
  Neither layer converts the other's numbers.
- **One universe.** Every **Filter** and **Grouper** bucket is one bitmap over
  all indexed **Entities**. Every **Order** key map and sorted list uses the
  same uid space. **Media type** is a property of the **Entity**, not a separate
  bitmap space. Per-Media-type bitmaps are subsets over the same `U`. `not` is
  the complement in that one universe.
- **Order is a scan.** The result is produced by scanning the precomputed order
  list and keeping uids in `R`.

## Glossary updates

Apply these to `GLOSSARY.md` when this spec is implemented:

- **Branch**: one entity-rooted `Steps` path on a View request target. Its first
  step is a field inside the **Entity**. The server prepends the **Media type**
  to read it from the full **Lock**. It is not a bitmap.
- **View tree**: the **Lock** value returned by a View after applying
  **Branches**. The response key is `tree`. The root is the full **Lock**
  envelope when **Branches** is `[]`, and the **Entity** object otherwise.
- **View target**: `{ media, id?, branches? }` on a request, and `{ media, id,
  tree? }` in a response.
