# System routes

| Method | Path | Effect |
| --- | --- | --- |
| `POST` | `/api/update` | run an Update pass and stream its events |
| `GET` | `/api/identity` | what the Daemon serves |
| `POST` | `/api/reload` | reload the configuration and Logic manifest |
| `POST` | `/api/reset` | rebuild the Entity index from the Lock files |

## `POST /api/update`

Runs one Update pass over every discovered root and streams every event as
NDJSON.

```json
{ "force": true, "jobs": 4 }
```

The body accepts exactly these two fields:

| Field | Meaning |
| --- | --- |
| `force` | Optional. Recompile every root Entity, even a clean one. |
| `jobs` | Optional. Compile worker count. Default: `compiler.jobs`, or the available parallelism when that is unset. |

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

| Code | When |
| --- | --- |
| `200` | The stream started. |
| `400` | The body is malformed JSON, with a JSON error body naming the problem. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `415` | The body arrived without a JSON content type. |
| `422` | The body has an unknown field, a wrong field type, or another wrong shape. The JSON error names the field when it has one. |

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

A failed reload keeps the previous configuration, VM, index, MPD run, sample,
and session active, and stores the error here. The Daemon keeps serving, and
every CLI refuses to delegate.

## `POST /api/reload`

Reloads the configuration and the Logic manifest on demand. The route runs the
same steps as the Hot reload watcher, without the filesystem event and the
debounce delay.

1. Re-reads `init.lua` and runs Discovery.
2. Re-evaluates every Logic manifest hook over the stored Locks.
3. Swaps the config, Lua VM, Logic state, Entity index, and MPD service state,
   then applies the MPD reconcile rule.
4. Broadcasts `CONFIG_UPDATE` over `/ws` with the new revision. The same publish
   sends one `SESSIONS` frame after the View frames when the rebuilt session
   differs outside elapsed.

The body is empty. The response is `{ "status": "ok" }`.

One server commit gate orders Actions and reload commits. An Action holds the
read side for its whole run. A reload holds the write side while it swaps the
config, VM, Logic state, index, and MPD service, and while it builds the
publish payload.

- A reload that changes `server.host` or `server.port` answers `200` and then
  stops the Daemon. The next start binds the new address.
- A reload that fails answers `500` with `{ "error": "<message>" }`. The
  previous configuration, VM, index, MPD run, sample, and session stay active,
  and `GET /api/identity` reports the error in `reload_error`.

| Code | When |
| --- | --- |
| `200` | The reload finished. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `500` | The reload failed. The previous configuration still serves. |

## `POST /api/reset`

Rebuilds the Entity index from every Lock file on disk.

- The response is `{ "status": "ok" }`.
- The Daemon broadcasts `CONFIG_UPDATE` with the new revision. The same publish
  sends one `SESSIONS` frame after the View frames when the rebuilt session
  differs outside elapsed.
- A rebuild that fails answers `500` with `{ "error": "<message>" }`.

The route does not compile anything. It reads the Locks the last pass wrote.

| Code | When |
| --- | --- |
| `200` | The Entity index was rebuilt. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `500` | The rebuild failed. |

## Examples

```sh
# Run a forced pass and read every line.
curl -s -N -X POST http://127.0.0.1:8000/api/update \
  -H 'content-type: application/json' -d '{"force": true}'

# Compare a Daemon before delegating work.
curl -s http://127.0.0.1:8000/api/identity

# Rebuild the Entity index after a manual Lock edit.
curl -s -X POST http://127.0.0.1:8000/api/reset

# Reload the config and the Logic manifest after an edit.
curl -s -X POST http://127.0.0.1:8000/api/reload
```
