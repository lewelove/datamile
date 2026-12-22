# `POST /api/view`

One query returns the ordered rows, the row trees, and the sidebar groups in one
response.

## Request

```json
{
  "set": { "and": [ { "filter": "owned" }, { "media": "album" } ] },
  "sequence": { "order": "year", "reverse": false },
  "groupers": ["decade", "year"],
  "branches": { "album": [["tags", "album"], ["images", "main", 1, "address"]] }
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `set` | `true` | The set expression over the one universe `U`. |
| `sequence` | `{ "reverse": false }` | The Order to walk, or the builtin identity sequence. |
| `groupers` | none | The Grouper names to group the returned rows by, in chain order. |
| `branches` | none | The tree paths to keep for each row, as one list or a map per Media type. |

The body is closed: an unknown top-level field is a `400`.

### Set and sequence

`set` is `true`, `false`, or one object form from the set primitives: `media`,
`media` with `id`, `filter`, `grouper`, `grouper` with `group`, `order`, `and`,
`or`, or `not`. An omitted `set` means `true`.

`sequence` is an object with `order`, `reverse`, or both. `{}` is a `400`. An
omitted `sequence` and `{ "reverse": false }` mean the builtin identity sequence
over `(media type, id)`. `reverse` reverses the full sequence, including the
keyless tail. No Order name is special.

### Branches

A branch is an entity-rooted `Steps` path. The first step is a key inside the
Entity; the server prepends the Media type and reads the full Lock.

- A list applies to every row.
- A map applies to the rows of the named Media types. A row whose Media type is
  absent from the map gets no `tree`.
- Paths overlay by shared prefix. A path that is a prefix of another wins.
- A key the Lock does not hold stays absent. The tree never invents a key or a
  `null` for a missing object key.
- An array in the tree keeps its source length. An unselected position is
  `null`. A path that ends at an array returns the whole array unchanged.
- `branches: []` returns the full Lock envelope.
- `branches: [[]]` returns the whole entity object.

## Response

```json
{
  "targets": [
    { "media": "album", "id": "AFX - 2005", "tree": { "tags": { "album": "AFX - 2005" } } }
  ],
  "groups": [
    { "group": "2000s", "indices": [0] }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `targets` | The rows, in sequence order. Each row carries `media`, `id`, and, when `branches` was requested, `tree`. |
| `groups` | Present only when `groupers` was requested. |

A group carries `group` and `indices`. Positions are 0-based, ascending, and
index the `targets` array. The count is `indices.length`. Empty groups are
omitted. Group order is the Grouper's `groups` order from the logic wire, not
the View order. An Entity appears in every group its Grouper selected.

A chain nests in request order: each level carries `groups`, and every level's
`indices` point at the top-level `targets`. An Entity with no group at a level is
absent from that level.

## Errors

| Code | When |
| --- | --- |
| `400` | A malformed body, an unknown top-level key, an unknown Filter, Grouper, Order, Media type, or Grouper group, `sequence: {}`, a malformed branch path, or an unknown branches map key. |
| `500` | A stored Lock is unreadable for a tree projection. |

The error body is `{ "error": "<message>" }`. A validation error names the
field.

## Cost

The View evaluates one set expression over `U`, walks one sequence, and keeps
the uids in the set. The sidebar is one extra walk over the result. The tree
takes one walk per row with a non-empty branch list. A View runs no Lua.
