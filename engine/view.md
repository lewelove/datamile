# View API

Owns: View request and response contracts, tree projection, buckets, validation, and cost.
Code homes: crates/datamile-logic, crates/datamile-server

The View query is one request object that selects targets, orders them, splits them into buckets, and projects row trees. `POST /api/view` returns the complete response document. The live `/ws` socket in `wire/ws.md` uses the same request fields and the same response sections. This document owns their definitions.

## Request

```json
POST /api/view
{
  "predicate": { "and": [ { "media": "album" }, { "filter": "main_library" } ] },
  "sequence": { "order": "az" },
  "split": [ { "facet": "artist_tree" }, { "facet": "year" } ],
  "branches": {
    "album": [["tags"], ["info"], ["images"], ["objects"]]
  }
}
```

The request has exactly these top-level keys: `predicate`, `sequence`, `split`, `branches`. Any other key is an error.

| Field | Required | Default | Meaning |
| --- | --- | --- | --- |
| `predicate` | no | `true` | The boolean condition choosing the target Entities over `U` |
| `sequence` | no | `{ "reverse": false }` | The order of the target list |
| `split` | no | absent | An ordered list of facet leaves that group the targets into nested buckets |
| `branches` | no | absent | Media type map to the Lock projection paths that produce each target's tree |

### `predicate`

The predicate grammar and evaluation are defined in `engine/logic.md`. It is `true`, `false`, or one object from: media, media with id, filter, facet with optional value, order, `and`, `or`, `not`.

- An omitted predicate means `true`, the full universe `U`.
- Unknown names, unknown fields, and wrong value types are errors that name the field path.
- A known Media type with an absent Entity id is valid and selects nothing.

### `sequence`

The sequence shape and order rules are defined in `engine/logic.md`. It is `{ "order"?: "name", "reverse"?: bool }` with at least one key.

- An omitted sequence is `{ "reverse": false }`, the builtin identity sequence over `(media_type, id)` in natural order.
- The sequence walks the Order's sequence form, which is the full universe `U` including the keyless tail.
- `reverse` reverses the full sequence, including the keyless tail.
- `{}` and unknown keys are errors; an unknown Order name is an error.

The targets are the Entities in the sequence order that satisfy the predicate. Each Entity appears at most once.

### `split`

`split` is a non-empty list of facet leaves. Each element is an object with exactly one key:

```json
{ "facet": "genre" }
```

- The facet name must be a declared Facet.
- Any other key, a missing or non-string facet, an unknown facet, a duplicate facet name in one split, or an empty `split` list is an error.
- The list order is the bucket nesting order: the first facet makes the top-level buckets, the second makes their children, and so on.
- The same `{ "facet": "name" }` shape is a valid predicate leaf. In a predicate it selects Entities with any value of that Facet; in `split` it names a level of buckets.

### `branches`

`branches` is optional. When present, it is an object keyed by Media type. Every key must be a declared Media type. The value for a Media type is a branch list: a list of `Steps` paths that produce the tree for targets of that Media type. A target whose Media type is absent from the map gets no tree entry. An empty branch list is the special case that requests the full Lock envelope for that Media type.

- `branches: {}` requests no trees. The response carries `trees: {}`.
- `{ "album": [] }` returns the full Lock envelope `{ [media] = entity }` as the tree root for album targets.
- `{ "album": [[]] }` is one branch with zero steps and returns the whole entity object as the tree root for album targets.

A branch entry is an entity-rooted `Steps` list as defined in `model/locator.md`. A locator string is not accepted. The first step is inside the Entity. The server prepends the Media type to read the path from the full Lock. An empty `Steps` list inside a branch list is a legal zero-step path.

Tree rules:

- Branches overlay one another by shared prefix. A path that is a prefix of another wins; the narrower path adds nothing. An empty `Steps` path is a prefix of every path and wins over all of them.
- A leaf value is the value at that path in the Entity object.
- A key absent from the Lock stays absent. The tree copies keys the Lock holds.
- A path that ends at an array returns the whole array unchanged.
- A value that is not a list, a malformed branch `Steps` list, or a branches key that is not a declared Media type is an error before any Entity is read.

Array rules:

- An array in the tree keeps its source length. Position `j` is 0-based and corresponds to source index `j + 1` in the `Steps` path.
- When source index `j + 1` is selected, position `j` holds the selected value. Unselected positions hold `null`.
- An absent source array key stays absent. An empty source array produces an empty array.
- An index above the source length is outside the array bounds. A client reads an out-of-range index as absent or `null`.

## Response document

The response has up to three sections:

```json
{
  "targets": [
    { "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" },
    { "media": "album", "id": "Aphex Twin - 1996 - Richard D. James Album" }
  ],
  "trees": {
    "album": {
      "AFX - 2005 - Hangable Auto Bulb": { "tags": { "album": "Hangable Auto Bulb" }, "info": { "total_discs": 1 } },
      "Aphex Twin - 1996 - Richard D. James Album": { "tags": { "album": "Richard D. James Album" }, "info": { "total_discs": 1 } }
    }
  },
  "buckets": [
    {
      "facet": "artist_tree",
      "value": "Aphex Twin",
      "targets": [
        { "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" },
        { "media": "album", "id": "Aphex Twin - 1996 - Richard D. James Album" }
      ],
      "buckets": [
        {
          "facet": "year",
          "value": "1996",
          "targets": [ { "media": "album", "id": "Aphex Twin - 1996 - Richard D. James Album" } ]
        },
        {
          "facet": "year",
          "value": "2005",
          "targets": [ { "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" } ]
        }
      ]
    }
  ]
}
```

A target reference is always `{ "media": "type", "id": "entity-id" }`.

### `targets`

- Always present, as an array.
- Each target identifies one selected Entity.
- Order is the requested `sequence` order. This array is the only place View order is written.
- A selected Entity appears once.

### `trees`

- Present when `branches` was requested; absent otherwise.
- An object keyed by Media type, then Entity id. Each value is that target's tree from the branch projection.
- The map carries one entry per target with a branch projection.
- When `branches` was requested and the target list is empty, `trees` is `{}`.
- A client looks up a tree by the target's Media type and id.
- A complete View replaces the tree of a target as one value. A delta may replace or remove one target's tree while other entries stay unchanged.

### `buckets`

- Present when `split` was requested; absent otherwise.
- It is an array of bucket nodes at the first split level. A requested split with zero matches gives `buckets: []`.

Each bucket node has:

| Field | Meaning |
| --- | --- |
| `facet` | The Facet name of this split level |
| `value` | The facet value naming this bucket |
| `targets` | The member target references |
| `buckets` | Nested buckets for the next split level, at non-final levels |

Bucket rules:

- Bucket order is the Facet's declared `values` order, or natural string order when `values` is absent. Bucket order stays independent of View order.
- A bucket appears only when at least one target in its parent has that facet value. Empty buckets are omitted.
- A non-final bucket always carries `buckets`. It is `[]` when member targets lack a value for the next Facet.
- A final-level bucket has `facet`, `value`, and `targets`.
- `targets` is membership as a set of target references, serialized in canonical target identity order. A client renders member rows using the top-level `targets` order.
- A target appears at most once in one bucket.
- A multi-valued Facet places the target in each of its value buckets at that level. Nesting can place the same target under several bucket paths.
- A target with an absent value for a Facet appears only in its parent bucket's `targets` at that level.
- `facet` and `value` form the bucket identity and equal the predicate leaf `{ "facet": "...", "value": "..." }`. A bucket can be sent back as a predicate leaf. At the top split level the leaf selects the bucket's members; at a deeper level the leaf selects every Entity that carries the value.

### Single-entity read

A focused Entity read is a View with `predicate: { "media": "...", "id": "..." }`, `branches: { "<media>": [[]] }`, and omitted `sequence` and `split`. The response is one target and its whole entity tree.

## Validation and errors

HTTP errors use the JSON body `{ "error": "<message>" }`.

Request validation checks in this order: JSON body shape, top-level keys,
`predicate`, `sequence`, `split`, `branches`. Inside `branches`, keys are
visited in byte string order, and each key is checked as a declared Media
type before its value is validated.

| Condition | Result |
| --- | --- |
| Malformed JSON body or not an object | `400` naming the body |
| Unknown top-level key | `400` naming the key |
| Malformed predicate, wrong value type, unknown Filter, Facet, Order, Media type, or facet value | `400` naming the field path |
| `sequence: {}`, unknown key in sequence, unknown Order | `400` naming the field |
| `split` not a non-empty list, bad facet leaf, unknown Facet, duplicate Facet | `400` naming the field path |
| `branches` not an object, a value that is not a list, a malformed branch `Steps` list, or an unknown Media type key | `400` naming the field path before any Entity is read |
| Known Media type with an absent Entity id | `200` with an empty target list |
| Stored Lock unreadable during tree projection | `500` naming the target and error |

Data absence is valid. A missing branch value stays absent. A missing array position in the tree is `null`. A missing target id selects nothing.

## Cost

- The predicate evaluates one bitmap over `U` from precomputed Filter, Facet, and Order bitmaps, with bitmap `and`, `or`, and `not`.
- The sequence walks one cached Order sequence or the builtin identity sequence, then filters it by the predicate bitmap.
- The split walks the selected targets once at each split level. Each level evaluates one predicate leaf per Facet value and intersects it with the targets that reach that level.
- The tree projection walks the selected branches for each target with a projection, parsing that target's stored Lock text.
- A View request reads precomputed bitmaps and cached Order sequences.

## Boundaries

- The forms listed above are the complete predicate grammar. New predicates come from named primitives.
- The response carries every matching target. The client slices the target list.
- The response document is shared with `wire/ws.md`; HTTP always returns the complete document. The live socket adds the `type`, `view`, and frame rules defined there.
- View composition from Preset values is client behavior. The web app rules are in `clients/web-app/view.md`. Presets carry
  ready-made `predicate`, `sequence`, and `split` values that fit this request
  unchanged.
- Action invocation over selected targets is defined in `config/actions.md`. View targets are already the target shape actions accept, except optional `steps`.
