# System routes

| Method | Path | Effect |
| --- | --- | --- |
| `POST` | `/api/state` | merge one object into the saved UI state |
| `POST` | `/api/update` | run an Update pass and stream its events |
| `GET` | `/api/identity` | what the Daemon serves |
| `POST` | `/api/reset` | rebuild the Entity index from the Lock files |

## `POST /api/state`

```json
{ "sidebarWidth": 300 }
```

The body must be a JSON object. The Daemon merges its top-level keys into the
saved UI state and writes `<state_root>/state.json`.

- A key already in the state is replaced.
- A key the body leaves out keeps its value.
- The response is `{ "status": "saved" }`.

| Code | When |
| --- | --- |
| `200` | The state was saved. |
| `400` | The body is not valid JSON, or it is not a JSON object. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `415` | The body arrived without a JSON content type. |
| `500` | The saved state is not an object, or the write failed. |

A fresh Daemon starts with `{}`, and booting writes no file. The web app owns
the defaults, so the Daemon never invents a layout.

## `POST /api/update`

Runs one Update pass and streams every event as NDJSON.

```json
{ "path": "/music/SAW 85-92", "media_type": "album", "force": true, "jobs": 4 }
```

| Field | Meaning |
| --- | --- |
| `path` | Optional. Narrow the pass to the root Entities that overlap this path. |
| `media_type` | Optional. Narrow the pass to one Media type. |
| `entities` | Optional. Exact Entity keys. A non-empty list wins over `path` and `media_type`. |
| `force` | Optional. Recompile every Entity in scope. |
| `jobs` | Optional. Compile worker count. |

The response is `200` with `Content-Type: application/x-ndjson; charset=utf-8`.
Each line is one event. The stream always ends with `finished`.

```text
{"event":"started","discovered":12,"dirty":2}
{"event":"added","media_type":"album","id":"SAW 85-92","dir":"/music/SAW 85-92"}
{"event":"finished","discovered":12,"added":1,"updated":0,"unchanged":11,"removed":0,"failed":0}
```

### Events

| `event` | Fields |
| --- | --- |
| `started` | `discovered`, `dirty` |
| `added` | `media_type`, `id`, `dir` |
| `updated` | `media_type`, `id`, `dir` |
| `unchanged` | `media_type`, `id`, `dir` |
| `removed` | `media_type`, `dir` |
| `failed` | `media_type`, `dir` or `null`, `error` |
| `finished` | `discovered`, `added`, `updated`, `unchanged`, `removed`, `failed` |

A pass that cannot start still ends the stream: a `failed` event, then
`finished` with `failed: 1`. The CLI reads the status from `finished.failed`,
so a truncated stream is an error on the client side.

A `path` that matches no Entity fails the pass the same way.

| Code | When |
| --- | --- |
| `200` | The stream started. |
| `400` | The body is not valid JSON. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `415` | The body arrived without a JSON content type. |
| `422` | A field of the body has the wrong type. |

## `GET /api/identity`

```json
{
  "config_path": "/home/me/.config/datamile/init.lua",
  "version": "0.1.0",
  "reload_error": null
}
```

| Field | Meaning |
| --- | --- |
| `config_path` | The canonical `init.lua` this Daemon serves. |
| `version` | The Daemon version. |
| `reload_error` | `null`, or why the last configuration reload failed. |

A CLI compares all three before it delegates work. A mismatch means the Daemon
serves another configuration, another version, or a configuration the disk no
longer matches.

A failed reload keeps the previous configuration and VM, and stores the error
here. The Daemon keeps serving, and every CLI refuses to delegate.

## `POST /api/reset`

Rebuilds the Entity index from every Lock file on disk.

- The response is `{ "status": "ok" }`.
- The Daemon broadcasts `LOGIC_UPDATE` with the manifest and the action map.
- A rebuild that fails answers `500` with `{ "error": "<message>" }`.

The route does not compile anything. It reads the Locks the last pass wrote.

| Code | When |
| --- | --- |
| `200` | The Entity index was rebuilt. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `500` | The rebuild failed. |

## Examples

```sh
# Save one UI setting.
curl -s -X POST http://127.0.0.1:8000/api/state \
  -H 'content-type: application/json' -d '{"sidebarWidth": 300}'

# Run a forced pass and read every line.
curl -s -N -X POST http://127.0.0.1:8000/api/update \
  -H 'content-type: application/json' -d '{"force": true}'

# Compare a Daemon before delegating work.
curl -s http://127.0.0.1:8000/api/identity

# Rebuild the Entity index after a manual Lock edit.
curl -s -X POST http://127.0.0.1:8000/api/reset
```
