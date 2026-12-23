# `POST /api/view`

One query returns the ordered targets, optional projected trees, and optional
split buckets in one response.

## Request

```json
{
  "predicate": { "and": [ { "media": "album" }, { "filter": "owned" } ] },
  "sequence": { "order": "year" },
  "split": [ { "facet": "artist_tree" }, { "facet": "year" } ],
  "branches": [["tags"], ["images"], ["objects"]]
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `predicate` | `true` | The boolean condition choosing targets over `U`. |
| `sequence` | `{ "reverse": false }` | The Order to walk, or the builtin identity sequence. |
| `split` | absent | The ordered non-empty list of Facet leaves that nests buckets. |
| `branches` | absent | The Lock projection paths that produce each target's tree. |

The body is closed: any other top-level key is a `400`.

### `predicate`

`predicate` is `true`, `false`, or one object form: `media`, `media` with `id`,
`filter`, `facet`, `facet` with `value`, `order`, `and`, `or`, or `not`. An
omitted predicate means `true`.

- Unknown keys, an empty object, two forms in one object, wrong value types,
  and unknown Filter, Facet, Order, Media type, or facet value names fail with a
  `400` that names the field path.
- An empty `and` is `U`. An empty `or` is empty. `not` is the complement inside
  `U`.
- A known Media type with an absent Entity id is valid and selects nothing.

### `sequence`

`sequence` is an object with `order`, `reverse`, or both. `{}` is a `400`. An
omitted sequence and `{ "reverse": false }` mean the builtin identity sequence
over `(media type, id)` in natural order. `reverse: true` reverses the full
sequence, including the keyless tail. Every Order name is an ordinary Order.

### `split`

`split` is a non-empty list of facet leaves. Each leaf is an object with exactly
one key:

```json
{ "facet": "genre" }
```

The Facet name must be declared. An empty list, unknown key, missing or
non-string facet, unknown Facet, or duplicate Facet name is a `400` that names
the field path. The list order is the bucket nesting order.

### `branches`

A branch is an Entity-rooted `Steps` path. Its first step is a key inside the
Entity; the server prepends the Media type and reads the full Lock.

- A list applies to every target.
- A map applies to the targets of the named Media types. A target whose Media
  type is absent from the map has no tree entry.
- Paths overlay by shared prefix. A path that is a prefix of another wins.
- A key the Lock does not hold stays absent.
- An array in the tree keeps its source length. An unselected position is
  `null`. A path that ends at an array returns the whole array unchanged.
- `branches: []` returns the full Lock envelope as the tree root.
- `branches: [[]]` returns the whole Entity object as the tree root.

## Response

```json
{
  "targets": [
    { "media": "album", "id": "AFX - 2005" }
  ],
  "trees": {
    "album": {
      "AFX - 2005": { "tags": { "album": "AFX - 2005" } }
    }
  },
  "buckets": [
    {
      "facet": "artist_tree",
      "value": "Aphex Twin",
      "targets": [
        { "media": "album", "id": "AFX - 2005" }
      ],
      "buckets": []
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `targets` | Always present. The selected target references in sequence order. |
| `trees` | Present only when `branches` was requested. Keyed by Media type and Entity id. |
| `buckets` | Present only when `split` was requested. The top-level split buckets. |

A target reference is `{ "media": "type", "id": "entity-id" }`. A selected
Entity appears once in `targets`.

### `trees`

`trees` carries one entry per target with a branch projection. When `branches`
is requested and no target matches, `trees` is `{}`.

### `buckets`

Each bucket carries `facet`, `value`, `targets`, and, at a non-final split
level, `buckets`.

- Bucket order follows the Facet's ordered facet values.
- A bucket appears only when at least one member of its parent has that value.
- A non-final bucket always carries `buckets`; it is `[]` when no member has a
  value for the next Facet. A final-level bucket carries no `buckets` key.
- `targets` is membership as a set in canonical target identity order. The
  client renders member rows using the top-level `targets` order.
- A multi-valued Facet places a target in each of its value buckets at that
  level. Nesting can place the same target under several bucket paths.
- A target with an absent value for a Facet appears only in its parent bucket's
  `targets` at that level.

A focused Entity read is a View with `predicate: { media, id }`,
`branches: [[]]`, and omitted `sequence` and `split`. A full Lock read uses
`branches: []`.

## Errors

| Code | When |
| --- | --- |
| `400` | A malformed body, an unknown top-level or leaf key, a bad predicate or sequence, an unknown name, or a malformed branch path. |
| `500` | A stored Lock is unreadable during tree projection. |

The error body is `{ "error": "<message>" }`. A validation error names the
field path.

## Cost

The View evaluates one predicate bitmap over `U`, walks one cached sequence,
and filters by the predicate. Split buckets walk the selected targets once per
split level. Tree projection walks the requested branches for each target with
a projection. A View runs no Lua.
