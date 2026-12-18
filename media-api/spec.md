# The media read: targets, projection and the wire shape

## Problem Statement

A client that renders a screen needs lock data for one or many entities. Today
the read path is `GET /api/media/{type}/{id}`, which returns one full lock. A
grid must either loop over ids or over-fetch every branch of every lock. The
View API returns only identities, so the client still needs a read path for the
targets it got.

Two things are missing.

**One request for many targets.** A screen slice has many entities. The client
needs their data in one round trip, in the same order.

**A projection per target.** A grid row needs a few tags and one image address.
A detail view needs the full entity or a large branch. The client must name the
branches it wants and get a thinner tree with the same shape as the lock. A
fixed "surface" is not enough, because different screens need different
branches.

## Solution

One endpoint, `POST /api/media`, that reads lock data for a list of targets in
one request and one response.

- **Request targets**: `{ media, id?, projection }`. `media` names the **Media
  type**. `id` is optional; absent selects every **Entity** of that **Media
  type**, present selects one. `projection` is a non-empty list of paths from the
  entity root.
- **Response targets**: `{ media, id, projection }` in request order, where
  `projection` is the tree built from the requested paths.
- **Projection tree**: shared prefixes combine. A path that is a prefix of
  another wins. A missing key stays absent.
- **Arrays**: a projected array keeps the source array length. Position `j`,
  0-based, is source index `j + 1`. Unselected positions are null.
- **Whole entity**: `projection: [[]]`. `projection: []` is a `400`.
- **Paths**: the `Steps` type from `specs/target-definition`, validated against
  the schema of the target's **Media type**. A path below an **Object** is data,
  so a missing key stays absent.

The response has the same shape as the lock, only thinner. A client reads the
tree with the same paths it sent.

## User Stories

1. As a client developer, I want to read many targets in one request, so that a
   screen does not loop over one request per row.
2. As a client developer, I want a target without `id` to read every entity of a
   media type, so that a bulk read needs one target.
3. As a client developer, I want a projection per target, so that each row reads
   only the branches it renders.
4. As a client developer, I want the response in request order with the target
   identity on each row, so that I can render row by row without a join.
5. As a client developer, I want the projected tree to have the same shape as
   the lock, so that one parser covers both.
6. As a client developer, I want an array in the projection to keep its source
   length, so that position `j` in the result is source index `j + 1`.
7. As a client developer, I want a missing field to stay absent, so that data
   absence is not an error.
8. As a client developer, I want a missing `id` to be a `404`, so that a stale
   target fails loudly.
9. As a client developer, I want an unknown media type or an invalid path to be
   a `400`, so that a wrong request fails before any entity is read.
10. As a client developer, I want `projection: [[]]` to return the whole entity,
    so that a detail view has one spelling for the full lock.
11. As a Daemon maintainer, I want one endpoint for the target read, so that the
    read does not drift from the target shape.
12. As a Daemon maintainer, I want projection paths validated against the
    schema, so that a typo fails at the boundary.
13. As a Daemon maintainer, I want the response built from the stored lock JSON,
    so that the read cannot disagree with the index.

## Implementation Decisions

### 1. The request

```json
POST /api/media
{
  "targets": [
    {
      "media": "album",
      "id": "AFX - 2005 - Hangable Auto Bulb",
      "projection": [["tags", "album"], ["images", "main", 1, "address"]]
    },
    {
      "media": "film",
      "projection": [["tags", "title"]]
    }
  ]
}
```

- `targets` is required. `targets: []` returns `{ "targets": [] }`. Absent
  `targets` is a `400`.
- A target has exactly the keys `media`, optional `id`, and `projection`. Any
  other key is a `400`, including `steps` and `value`.
- `media` is required, non-empty, and a declared **Media type**.
- `id` is optional. Present, it is a non-empty string and selects one
  **Entity**. Absent, it selects every **Entity** of the **Media type**. `null`
  is rejected.
- `projection` is required and is a non-empty list of paths. `projection: []` is
  a `400`.

### 2. The media target matrix

| `id` | `projection` | Selects | Response `projection` |
| --- | --- | --- | --- |
| absent | `[paths]` | every entity of `media` | tree for each entity |
| present | `[paths]` | that one entity | tree for that entity |
| absent | `[[]]` | every entity of `media` | whole entity for each |
| present | `[[]]` | that one entity | whole entity |
| absent or present | `[]` | `400` | none |
| absent or present | absent | `400` | none |

- A target with `id` absent expands in identity order: **Media type**, then id,
  with natural string compare.
- A target with `id` present resolves to that one **Entity**. A missing id is a
  `404` for the whole request, naming the **Media type** and id.
- Targets are deduplicated by `(media, id, projection)` in first-reference order.
- Response entries are in the order the targets resolved.

### 3. The projection tree

- A projection is a list of paths. Each path is a `Steps` list from
  `specs/target-definition`.
- Paths are combined by shared prefix into one tree. Two paths under one key
  merge.
- A path that is a prefix of another wins. The narrower path adds nothing.
- A leaf value is the value at that path in the entity.
- A key the lock does not hold stays absent. The projection never invents a key
  or a null for a missing object key.
- A path below a declared **Object** is data and is not in the schema. A typo
  there finds nothing and stays absent.

### 4. Arrays

- A projected array has the same length as the source array.
- Position `j`, 0-based, corresponds to source index `j + 1`.
- If source index `j + 1` is selected, the position holds the projected element.
- If it is not selected, the position is null.
- If the source array key is absent, the key stays absent. If the source array is
  empty, the result is an empty array.
- An index above the source length has no position. The client reads it as null
  by a bounds check.
- A path that ends at the array returns the whole array unchanged.

### 5. Selection, validation and errors

- `media` must be declared, else `400`.
- Each path must parse and resolve against the schema of the **Media type**
  before any entity is read, else `400`. The schema sections are `id`,
  `location`, `tags`, `objects`, `images`, and `nodes`.
- A missing `id` is a `404` for the whole request.
- Data absence is not an error. A missing value stays absent. A missing array
  element is null.
- An unknown field on a target is a `400`.
- A malformed request body is a `400`.

### 6. The response

```json
{
  "targets": [
    {
      "media": "album",
      "id": "AFX - 2005 - Hangable Auto Bulb",
      "projection": {
        "tags": { "album": "Hangable Auto Bulb" },
        "images": { "main": [{ "address": "abc123" }, null] }
      }
    }
  ]
}
```

- The response carries `{ "targets": [...] }`.
- Each entry carries `media`, the resolved `id`, and `projection`.
- `projection` in the request is a list of paths. `projection` in the response
  is the tree. The key name is the same and the direction says which it is.
- A response target is not a request target. To read more, take `media` and `id`
  and send a new projection.

### 7. What it replaces

`POST /api/media` replaces the single-entity read `GET /api/media/{type}/{id}`.
The type and count summary, the search list route, and the update command are
not target reads and stay outside this spec.

### 8. Cost

A read costs one lock lookup per resolved `(media, id)`, one projection walk per
target, and one response body. A wildcard target over a whole media type reads
every entity of that type. The client sends the visible slice when it does not
need the whole set.

## Testing Decisions

- **What makes a good test:** a real request against a real index, asserting the
  response tree, the status code, and the error text. A test never inspects the
  projection implementation.
- **Seam 1, the target types.** Missing media, empty media, `id: null`, empty
  id, `projection: []`, an unknown field such as `steps` or `value`, and
  `projection: [[]]`.
- **Seam 2, projection.** Shared prefixes, prefix wins, missing key absent,
  array same length with null gaps, selected index 2, selected index above the
  source length, empty source array, and a path below an Object.
- **Seam 3, the Daemon.** One `POST /api/media` with one target and one with
  several targets in order, a wildcard target over one media type, a missing id
  returning `404`, an unknown media type returning `400`, an invalid path
  returning `400`, and duplicate targets deduplicated.
- **Seam 4, the web app.** A screen slice read in one request and a detail read
  with `projection: [[]]`.
- **No new seams.** Prior art: `TestServer`, the lock tests, and the web app API
  tests.

## Out of Scope

- Selection by predicate, order, and groups. `specs/view-api` owns those.
- Actions. `specs/actions` owns `POST /api/x`.
- Image bytes and derivative caching. The image route owns those.
- The type and count summary, text search, and the update command.
- Pagination and limits on a read. The client sends the slice it wants.
- A `value` field on a media target. One value is a projection with one path.

## Further Notes

- **Projection is per target.** Each target names the branches it needs. Two
  targets on one entity may name different projections and both survive dedup.
- **The wire shape mirrors the lock.** Objects keep their keys and arrays keep
  their length. A client uses one path walker for the lock and the projection.
- **Whole entity has one media spelling.** `projection: [[]]`. `projection: []`
  is a `400`.
- **Request and response share the `projection` key.** In the request it is a
  list of paths. In the response it is the tree.
- **No `value` field.** A single value is a projection with one path. The action
  endpoint owns the `steps` value selector.
