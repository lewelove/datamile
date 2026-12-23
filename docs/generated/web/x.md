# `POST /api/x`

Runs one Action, or resolves its targets for the CLI.

## Request

```json
{
  "name": "open_terminal",
  "targets": [
    { "media": "album", "id": "Artist - SAW 85-92", "steps": ["nodes", "track", 1] }
  ],
  "options": ["-f", "x"],
  "execute": true
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `name` | required | The Action name, spelled as declared. |
| `targets` | `[]` | One Action target object per entry. |
| `options` | `[]` | The trailing options, as a string list or `null`. |
| `execute` | `true` | Run the Action here, or only resolve the targets. |

Each target is `{ media, id, steps? }`. `media` and `id` are required non-empty
strings. `steps` is optional: an omitted `steps` means `nil` in the Action
context, `steps: []` is an empty list, and `steps: null` is rejected. A step is
a non-empty key or a 1-based index at most `2^53 - 1`.

The body is closed. Unknown request or target fields, missing fields, and a
malformed target shape answer `400`.

`execute: false` answers every caller the same way, with or without browser
headers. It loads no bytecode and runs no Lua.

## Response when `execute` is `true`

```json
{ "status": "ok" }
```

The resolver loads and calls each Entity's full-lock bytecode chunk once per
distinct `(media, id)`. A raising `run(ctx)` answers `500` with
`{ "error": "..." }`.

## Response when `execute` is `false`

```json
{
  "locks": [{ "album": { "id": "Artist - SAW 85-92" } }],
  "targets": [
    {
      "media": "album",
      "id": "Artist - SAW 85-92",
      "steps": ["tags", "album"],
      "lock_index": 1
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `locks` | Each referenced lock once, in first-reference order, from the stored `raw_json`. |
| `targets` | Every requested target, in request order, duplicates included. |
| `media` | The Media type of the target. |
| `id` | The Entity id. |
| `steps` | Present only when the request sent it. |
| `lock_index` | The 1-based index of this target's lock in `locks`. |

## Target resolution

1. Every target shape is checked first, including `steps` syntax.
2. The Media type must be declared by the config.
3. The Entity `(media, id)` must be in the index.
4. `steps` is not checked against a schema. A well-formed path that does not
   land gives `value = nil` in the Action context.

Resolution reads the in-memory index, never the file on disk.

## Status codes

| Code | When |
| --- | --- |
| `200` | The request ran or resolved. |
| `400` | A request or target shape is invalid, or a target names an unknown Media type. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `404` | The Action is not declared, or the Entity is not indexed. |
| `415` | The body arrived without a JSON content type. |
| `422` | The body is malformed JSON. |
| `500` | A stored lock is unreadable, or the Action raised an error. |
