# HTTP API

Owns: HTTP read routes and the /api/init snapshot shared with the socket INIT frame.
Code homes: crates/datamile-server

This document owns the `/api/init` snapshot and its use by HTTP clients. Domain
documents own the sections inside the snapshot and the routes that belong to
their domain.

## The snapshot

`GET /api/init` returns one object with the full client bootstrap state:

```json
{
  "revision": 42,
  "media": ["album", "film"],
  "filters": ["main_library", "vapor_memory"],
  "orders": ["az", "default"],
  "facets": {
    "artist_tree": [],
    "chroma": ["Unsorted", "Monochrome", "Bleak", "Standard", "Vivid", "Saturated"]
  },
  "presets": {},
  "actions": ["play", "queue"],
  "ui_state": {}
}
```

| Field | Meaning |
| --- | --- |
| `revision` | Monotonic number for the committed server state. Each state publish that changes state and each successful UI state save increases it. |
| `media` | Declared Media type names in natural name order. |
| `filters` | Filter names in natural name order. `engine/logic.md` owns their meaning. |
| `orders` | Order names in natural name order. `engine/logic.md` owns their meaning. |
| `facets` | Facet names in natural name order, each mapped to its ordered facet value list. `engine/logic.md` owns this shape. |
| `presets` | Every Preset nested by role and name. `config/presets.md` owns this shape. |
| `actions` | Declared Action names in natural name order. `config/actions.md` owns this shape. |
| `ui_state` | The saved UI state object. |

The WebSocket `INIT` frame in `wire/ws.md` carries the same snapshot with a `type`
field set to `"INIT"`. Both transports build the snapshot from the same server
state.

## Read routes

| Method and path | Document | Meaning |
| --- | --- | --- |
| `GET /api/init` | This document | The snapshot above. |
| `POST /api/view` | `engine/view.md` | View query and Entity data read. |
| `POST /api/x` | `config/actions.md` | Action resolution and execution. |
| `GET /api/sessions` | `playback/playback.md` | Current playback sessions. |
| `GET /api/images/{file}` | `library/images.md` | Image derivative read. |
| `POST /api/state` | `wire/system.md` | Saves the UI state. |
| `POST /api/update` | `wire/system.md` | Runs an update pass and streams its events. |
| `POST /api/media/{media_type}/update/{id}` | `wire/system.md` | Forced compile of one Entity. |
| `POST /api/reload` | `wire/system.md` | Reloads the configuration. |
| `POST /api/reset` | `wire/system.md` | Rebuilds the Entity index from disk Locks. |
| `GET /api/identity` | `wire/system.md` | Server identity for client checks. |

`CONFIG_UPDATE` on `/ws` tells a client to call `GET /api/init`. `MEDIA_UPDATE`
tells a client to call `POST /api/view`. `SESSIONS_UPDATE` tells a client to
call `GET /api/sessions`.

The route table above names every route the server registers. `GET` routes
skip the request guard; mutating routes pass it. Either rule belongs to
`wire/system.md`.

## Boundaries

- `/api/init` carries configuration-derived data, the declared Media type list,
  the saved UI state, and the revision.
- Every HTTP Entity data read uses `POST /api/view`. A live client reads Entity
  data through open Views on `/ws` as defined in `wire/ws.md` and
  `clients/web-app/view.md`.
- `POST /api/state` saves UI state. The saved value appears in the next
  `GET /api/init` response or `INIT` frame.
