# `/ws`

One WebSocket endpoint. Every frame is JSON text. The Daemon sends the Entity
index and its changes. Queries use the HTTP routes.

## The connection

1. The client upgrades `GET /ws`.
2. The Daemon subscribes the socket and asks MPD for a fresh status, so an
   `MPD_STATUS` frame can follow `INIT` at once.
3. The Daemon sends `INIT` first, before any other frame.

The endpoint has no authentication. The `Host` and `Origin` guard does not run
on it, so any page can open the socket.

A client that falls behind misses old frames. The broadcast channel drops the
oldest frames for a slow reader, and the socket stays open.

## Server frames

Every server frame carries a `type` field.

### `INIT`

The first frame. It carries the whole Entity index and the configuration a
client needs to render.

```json
{
  "type": "INIT",
  "media": { "album": { "SAW 85-92": { "id": "SAW 85-92", "path": "/music/SAW 85-92", "tags": {}, "objects": {}, "images": {} } } },
  "logic": { "filters": {}, "groupers": {}, "orders": {} },
  "presets": {},
  "actions": {},
  "ui_state": {}
}
```

| Field | Meaning |
| --- | --- |
| `media` | Every indexed Entity, keyed by Media type and then by id. |
| `logic` | The logic units in natural name order, with optional labels and Grouper `groups` lists. |
| `presets` | Every Preset, nested by role and then name, with defaults applied. |
| `actions` | The flat action map, `{ name: { label?, description? } }`. |
| `ui_state` | The saved UI state. A fresh state directory gives `{}`. |

One Entity in `media` is the Entity surface: `{ id, path, tags, objects,
images }`. It is the same shape `MEDIA_UPDATED` sends.

### `MEDIA_UPDATED`

Sent once per Media type after an Update pass changes it.

```json
{
  "type": "MEDIA_UPDATED",
  "media_type": "album",
  "updated": { "SAW 85-92": { "id": "SAW 85-92", "path": "/music/SAW 85-92", "tags": {}, "objects": {}, "images": {} } },
  "removed": ["Old Album"]
}
```

| Field | Meaning |
| --- | --- |
| `media_type` | The Media type this frame covers. |
| `updated` | The Entities whose Lock bytes changed or that are new. |
| `removed` | The ids that left the Entity index. |

An Entity that was verified and found clean is not in the frame. Only a changed
or new Entity appears in `updated`.

### `LOGIC_UPDATE`

Sent after a configuration reload and after `POST /api/reset`.

```json
{
  "type": "LOGIC_UPDATE",
  "logic": { "filters": {}, "groupers": {}, "orders": {} },
  "presets": {},
  "actions": {}
}
```

The `logic` object replaces the previous `logic` maps, and `presets` replaces
the previous Preset map.

A reload re-runs every logic hook against the stored Lock text. No Lock is
recompiled, so no `MEDIA_UPDATED` follows unless a pass runs.

### `MPD_STATUS`

Sent when MPD reports a new state, after every command, and once on connect.

```json
{
  "type": "MPD_STATUS",
  "state": "play",
  "owners": [
    { "media": "album", "id": "SAW 85-92", "steps": ["nodes", "track", 1] }
  ],
  "file": "SAW 85-92/01 Xtal.flac",
  "elapsed": 12.5,
  "duration": 294.0,
  "title": "Xtal",
  "artist": "Aphex Twin",
  "queue": [
    {
      "id": 0,
      "file": "SAW 85-92/01 Xtal.flac",
      "title": "Xtal",
      "artist": "Aphex Twin",
      "owners": [
        { "media": "album", "id": "SAW 85-92", "steps": ["nodes", "track", 1] }
      ]
    }
  ]
}
```

| Field | Meaning |
| --- | --- |
| `state` | `play`, `pause`, or `stop`. |
| `owners` | Every Target that owns the playing file, sorted by media type, id and steps. |
| `file` | The playing URI, or `""` when nothing plays. |
| `elapsed`, `duration` | Seconds. A missing value is `0.0`. |
| `title`, `artist` | The MPD tags, or `null`. |
| `queue` | One entry per song in the queue, each with its own `owners`. |

A queue entry whose file matches no indexed Node keeps its MPD fields and sets
`owners` to an empty list. The server does not pick one owner; the client picks
the one for its media type.

## Client frames

The socket reads no request frames. A text frame is ignored, and a close frame
ends the connection.
