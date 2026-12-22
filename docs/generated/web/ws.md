# `/ws`

One WebSocket endpoint. Every frame is JSON text. The Daemon sends the Entity
index and its changes, and answers three request frames.

## The connection

1. The client upgrades `GET /ws`.
2. The Daemon sends `INIT` first, before any other frame.
3. The Daemon subscribes the socket and asks MPD for a fresh status, so an
   `MPD_STATUS` frame can follow `INIT` at once.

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
  "manifest": { "filters": {}, "libraries": {}, "groupers": {}, "orders": {}, "shelves": {}, "cabinets": {} },
  "logic": { "filters": {}, "groupers": {}, "orders": {} },
  "presets": {},
  "actions": {},
  "shelves": { "recent": ["SAW 85-92"] },
  "ui_state": {}
}
```

| Field | Meaning |
| --- | --- |
| `media` | Every indexed Entity, keyed by Media type and then by id. |
| `manifest` | The legacy manifest, including the `*_order` lists and the `allowed_*` target lists. |
| `logic` | The logic units in natural name order, with optional labels and Grouper `groups` lists. |
| `presets` | Every Preset, nested by role and then name, with defaults applied. |
| `actions` | The flat action map, `{ name: { label?, description? } }`. |
| `shelves` | The ids of each shelf, in manifest order. |
| `ui_state` | The saved UI state. A fresh state directory gives `{}`. |

One Entity in `media` is the Entity surface: `{ id, path, tags, objects,
images }`. It is the same shape `MEDIA_UPDATED` sends.

A shelf that spans several Media types is an empty list, because it has no one
Media type to resolve against.

### `MEDIA_UPDATED`

Sent once per Media type after an Update pass changes it.

```json
{
  "type": "MEDIA_UPDATED",
  "media_type": "album",
  "updated": { "SAW 85-92": { "id": "SAW 85-92", "path": "/music/SAW 85-92", "tags": {}, "objects": {}, "images": {} } },
  "removed": ["Old Album"],
  "shelves": { "recent": ["SAW 85-92"] }
}
```

| Field | Meaning |
| --- | --- |
| `media_type` | The Media type this frame covers. |
| `updated` | The Entities whose Lock bytes changed or that are new. |
| `removed` | The ids that left the Entity index. |
| `shelves` | The shelf views of this Media type. |

An Entity that was verified and found clean is not in the frame. Only a changed
or new Entity appears in `updated`.

### `LOGIC_UPDATE`

Sent after a configuration reload and after `POST /api/reset`.

```json
{
  "type": "LOGIC_UPDATE",
  "manifest": { "filters": {}, "libraries": {} },
  "logic": { "filters": {}, "groupers": {}, "orders": {} },
  "presets": {},
  "actions": {}
}
```

The `logic` object replaces the previous `logic` maps, and `presets` replaces
the previous Preset map. The `manifest` key stays until the client reads
`logic`.

A reload re-runs every logic hook against the stored Lock text. No Lock is
recompiled, so no `MEDIA_UPDATED` follows unless a pass runs.

### `VIEW_DATA`

The answer to a `VIEW_REQUEST`.

```json
{ "type": "VIEW_DATA", "media_type": "album", "ids": ["SAW 85-92"] }
```

`media_type` is `null` when the request resolved to no Media type. `ids` is
then empty.

### `SHELF_DATA`

The answer to a `SHELF_REQUEST`.

```json
{ "type": "SHELF_DATA", "media_type": "album", "ids": ["SAW 85-92"] }
```

### `GROUP_RESULT`

The answer to a `GROUP_REQUEST`.

```json
{
  "type": "GROUP_RESULT",
  "media_type": "album",
  "key": "genre",
  "result": [{ "value": "Ambient", "label": "Ambient", "count": 12, "children": [] }]
}
```

| Field | Meaning |
| --- | --- |
| `key` | The grouper name the request named, or `""`. |
| `result` | The buckets inside the view, in the grouper's order. |
| `value` | The bucket value. |
| `label` | The text a client shows. It equals `value` today. |
| `count` | The Entity count in the bucket. |
| `children` | Always empty today. |

A bucket appears only when at least one Entity in the view holds its value.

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

Every client frame carries a `type` field. A frame that does not parse, or whose
`type` matches no variant, is dropped without a reply.

### `VIEW_REQUEST`

```json
{
  "type": "VIEW_REQUEST",
  "media_type": "album",
  "library": "library",
  "library_filter": "owned",
  "sort": "alpha",
  "reverse": false,
  "filter": { "key": "genre", "val": "Ambient" }
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `media_type` | the library's Media type | The Media type to view. |
| `library` | `library` | The Library name. |
| `library_filter` | none | A Filter inside the Library. |
| `sort` | `default` | The Order name. |
| `reverse` | `false` | Reverse the finished list. |
| `filter` | none | A grouper key and value. |

- An omitted or empty `media_type` takes the single Media type the Library
  declares. A Library that spans several Media types resolves to `null`.
- A `filter` with only one half counts as absent.
- A grouper `key` of `search` treats `val` as a search string.

The reply is `VIEW_DATA`.

### `SHELF_REQUEST`

```json
{
  "type": "SHELF_REQUEST",
  "media_type": "album",
  "shelf": "recent",
  "order": "alpha",
  "reverse": false
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `media_type` | the shelf's Media type | The Media type to view. |
| `shelf` | `""` | The Shelf name. |
| `order` | none | An Order name, or `original`. |
| `reverse` | `false` | Reverse the finished list. |

- An omitted or empty `media_type` takes the single Media type the Shelf
  declares. A Shelf that spans several Media types resolves to `null`.
- No `order`, or `original`, keeps the Shelf's own order.
- An unknown Order also keeps the Shelf's own order.

The reply is `SHELF_DATA`.

### `GROUP_REQUEST`

```json
{
  "type": "GROUP_REQUEST",
  "media_type": "album",
  "library": "library",
  "library_filter": "owned",
  "key": "genre"
}
```

| Field | Default | Meaning |
| --- | --- | --- |
| `media_type` | the library's Media type | The Media type to group. |
| `library` | `library` | The Library name. |
| `library_filter` | none | A Filter inside the Library. |
| `key` | `""` | The Grouper name. |

The reply is `GROUP_RESULT`.

## The omitted Media type

All three requests resolve an omitted `media_type` the same way: they ask the
named Library or Shelf for its single Media type.

| Case | Result |
| --- | --- |
| the unit names one Media type | that Media type |
| the unit names several | `null` |
| the name is unknown | `null` |
| the request names a Media type | that Media type, whatever the unit says |

A `null` Media type gives an empty `ids` or `result`. The Daemon never guesses
the first of several types.
