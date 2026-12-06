# `POST /api/x`

Runs one Action, or resolves its targets for the CLI.

## Request

```json
{
  "name": "open_album",
  "dirs": ["/music/SAW 85-92"],
  "media": "album",
  "options": ["-f", "x"],
  "execute": true
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `name` | required | The Action name. `-` and `_` are the same name. |
| `dirs` | `[]` | Target directories. Each must be absolute. |
| `media` | none | One Media type for every target. |
| `options` | `[]` | The trailing options for the Action. |
| `execute` | `true` | Run the Action here, or only resolve the targets. |

`execute: false` is a CLI-only mode. A request that carries an `Origin` or
`sec-fetch-site` header is a browser request, and it cannot use `false`.

## Response

```json
{
  "runs": [
    { "media": "album", "dir": "/music/SAW 85-92", "lock": { "album": {} } },
    { "media": null, "dir": null }
  ]
}
```

One run per requested directory, in request order.

| Field | Meaning |
| --- | --- |
| `media` | The resolved Media type, or `null` for a targetless run. |
| `dir` | The canonical directory, or `null` for a targetless run. |
| `lock` | The parsed Lock file. Present only when `execute` is `false`. |
| `error` | Why this target failed. The other fields stay as resolved. |

With `execute: true`, the Daemon runs the Action and leaves `lock` out of the
response.

## Target resolution

1. An explicit `media` wins. A scoped Action rejects a Media type outside its
   scope before any target resolves.
2. Without `media`, a directory with exactly one indexed Media type gives that
   type and its Lock.
3. Several indexed types at one directory are ambiguous, and the run error asks
   for `media`.
4. A directory with no indexed Entity runs a generic Action targetless. A
   scoped Action reports the directory as unindexed or outside its scope.

A request with no `dirs` runs a generic Action once, targetless. A scoped
Action with no `dirs` is an error.

## Status codes

| Code | When |
| --- | --- |
| `200` | The request ran. A per-run error is in the body, not the status. |
| `400` | A request value is wrong. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `404` | The Action is not declared. |
| `415` | The body arrived without a JSON content type. |
| `422` | The body is not valid JSON, or a field has the wrong type. |

A `400` covers:

- a `dirs` entry that is not an absolute path,
- `media` with no `dirs`,
- a scoped Action with no `dirs`,
- a `media` type that is not registered,
- a `media` type outside a scoped Action's scope,
- `execute: false` from a browser.

A `422` covers a missing `name` and a field of the wrong type.

## Per-run errors

A bad target does not stop the rest. The run carries an `error`, and the status
stays `200`.

| Case | Message |
| --- | --- |
| the directory does not exist | `target directory '<dir>' does not exist; run 'datamile update'` |
| several indexed types, no `media` | `ambiguous target at '<dir>' (<types>); pass --media` |
| `media` names a type the directory does not hold | `entity ('<media>', '<dir>') is not in the entity index; run 'datamile update'` |
| no indexed Entity and no `media` | `no indexed entity in '<dir>'; run 'datamile update'` |
| no indexed type inside the Action scope | `no matching entity at '<dir>' (indexed: ...; action allows: ...)` |
| the Lock is missing or unreadable | `lock file '<path>' is missing or invalid; run 'datamile update'` |

With `execute: true`, a `run(ctx)` that raises also becomes a run error.

## Examples

```sh
# Resolve one target and read its Lock. This is the CLI's own call.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name": "open_album", "dirs": ["/music/SAW 85-92"], "execute": false}'

# Run one Action here.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name": "open_album", "dirs": ["/music/SAW 85-92"]}'
```
