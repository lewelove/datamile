# `POST /api/x`

Runs one Action, or resolves its targets for the CLI.

## Request

```json
{
  "name": "open_terminal",
  "targets": [["Artist - SAW 85-92", ["album", "nodes", "track", 1]]],
  "options": ["-f", "x"],
  "execute": true
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `name` | required | The Action name, spelled as declared. |
| `targets` | `[]` | Target keys. Each is `[id, path]`. |
| `options` | `[]` | The trailing options, as a string list or `null`. |
| `execute` | `true` | Run the Action here, or only resolve the targets. |

A target path uses 1-based indexes: `["album", "nodes", "track", 1]`. The first
step is always the Media type.

The body is closed. A field outside these four names fails with `422`.

`execute: false` is a CLI-only mode. A request that carries an `Origin` or
`sec-fetch-site` header is a browser request, and it cannot use `false`.

## Response when `execute` is `true`

```json
{ "status": "ok" }
```

A raising `run(ctx)` answers `500` with `{ "error": "..." }`.

## Response when `execute` is `false`

```json
{
  "locks": [{ "album": { "id": "Artist - SAW 85-92" } }],
  "targets": [
    {
      "media": "album",
      "id": "Artist - SAW 85-92",
      "path": ["album"],
      "lock_index": 1
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `locks` | Each referenced lock once, in first-reference order. |
| `targets` | Every requested target, in request order. |
| `media` | The Media type of the target. |
| `id` | The Entity id. |
| `path` | The path from the lock root. |
| `lock_index` | The 1-based index of this target's lock in `locks`. |

## Target resolution

1. The Media type must be declared by the config.
2. The Entity `(media, id)` must be in the index.
3. The path must exist in the stored lock.

Resolution reads the stored lock text in the index, never the file on disk.

## Status codes

| Code | When |
| --- | --- |
| `200` | The request ran or resolved. |
| `400` | A target names an unknown Media type or a missing path; or a browser asks for `execute: false`. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `404` | The Action is not declared, or the Entity is not indexed. |
| `415` | The body arrived without a JSON content type. |
| `422` | The body is not valid JSON, has an unknown field, or a value has the wrong type. |
| `500` | The stored lock is unreadable, or `run(ctx)` raised. |

## Examples

```sh
# Resolve one target and read its lock. This is the CLI's own call.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name": "open_album", "targets": [["Artist - SAW 85-92", ["album"]]], "execute": false}'

# Run one Action here.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name": "open_album", "targets": [["Artist - SAW 85-92", ["album"]]]}'
```
