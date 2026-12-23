# The HTTP and WebSocket API

The Daemon serves one HTTP listener and one WebSocket endpoint. A web app, a
script, or the CLI talks to it.

| Area | Path | Page |
| --- | --- | --- |
| Init | `/api/init` | [view.md](view.md) and [ws.md](ws.md) |
| Media | `/api/media`, `/api/media/{type}`, `/api/media/{type}/{id}` | [media.md](media.md) |
| View | `/api/view` | [view.md](view.md) |
| Playback | `/api/media/{type}/play/{id}`, `/api/playback/*` | [playback.md](playback.md) |
| Images | `/api/images/{file}` (`GET` and `HEAD`) | [images.md](images.md) |
| System | `/api/state`, `/api/update`, `/api/identity`, `/api/reload`, `/api/reset` | [system.md](system.md) |
| Actions | `/api/x` | [x.md](x.md) |
| WebSocket | `/ws` | [ws.md](ws.md) |

The address is `server.host:server.port` from the configuration. The resolved
port is the one the Daemon binds, so a configured `0` means `8000`.

## Security

Two checks run on every request.

### The `Host` and `Origin` guard

The guard runs on a mutating request: `POST`, `PUT`, or `DELETE` under `/api/`.
A read request and `/ws` skip it.

1. The request must carry a `Host` header. The guard strips its port.
2. The host must be allowed.
3. When an `Origin` header is present, its host must be allowed too.

An allowed host is one of these:

- a loopback address, or the name `localhost`,
- an address in `192.168.0.0/16`,
- the address in `server.host`,
- a host or range declared in `server.allowed_origins`.

A refused request answers `403` with `{ "error": "<reason>" }`. A request with
no `Host` header, or a host that only a DNS rebinding attack (a page that
points its own name at the Daemon) produces, fails here.

### CORS

The policy answers a browser preflight and a cross-origin request from an
allowed origin.

- `Access-Control-Allow-Origin` echoes the request origin when it is allowed.
- `Access-Control-Allow-Methods` allows every method.
- `Access-Control-Allow-Headers` allows `content-type`.

An origin that is not allowed gets no CORS header, so the browser blocks the
response.

The image route also sets `Access-Control-Allow-Origin: *` on its own response,
so an image loads from any page.

## Status codes

| Code | Meaning in this API |
| --- | --- |
| `200` | The request succeeded. |
| `304` | The client's `If-None-Match` matches the current `ETag`. |
| `400` | A parameter or a body value is wrong. |
| `403` | The `Host` or `Origin` guard refused the request. |
| `404` | The Entity, the image, or the Action does not exist. |
| `415` | A route that requires a JSON content type received another content type. |
| `422` | A route maps a malformed JSON body to `422`. |
| `500` | The Daemon cannot read its own cache directory. |

Error responses use `{ "error": "<message>" }` except where a route documents an
empty body. Route-specific rules apply: `/api/view` answers `400` for a rejected
JSON body, while `/api/x` answers `422` for malformed JSON and `400` for a
request-shape error.

A `404` means "not in the Entity index". It never means "the Daemon is broken".

## Payload conventions

- A JSON response uses the field names in these pages.
- The Entity surface is `{ id, path, tags, objects, images }`.
- A full Lock is the file text, so a client reads the same shape the Compile
  wrote.
- A time is seconds as a number.
- A missing optional field is absent, not `null`, unless the page says
  otherwise.
- An NDJSON stream sends one JSON object per line, each ending with `\n`.

## The Entity index

The Daemon holds every compiled Entity in one Entity index. A route reads that
Entity index, never a Lock file on disk, with one exception: the full Lock
route serves the stored Lock text. `POST /api/reset` scans the Lock files on
disk to rebuild the index.

The Entity index changes on three events:

- an Update pass compiles an Entity,
- a config reload (`POST /api/reload` or a watched config edit) re-runs the logic hooks,
- `POST /api/reset` rebuilds the Entity index from the Lock files on disk.

Each change broadcasts a frame on `/ws`, so a connected client stays current
without polling.

## Terms

The pages use the terms from `GLOSSARY.md` at the repository root. An Entity is
one compiled instance of a Media root. A Lock is its compiled JSON. The Entity
Entity index is the Daemon's in-memory catalog.

The configuration side is in `../config/`. The CLI side is in `../cli/`.
