# `/ws`

One WebSocket endpoint. Every frame is JSON text. One connection carries the
bootstrap snapshot, push-only update notifications, named View subscriptions,
and the playback session object. The View request shapes and response sections
are defined in [view.md](view.md). The snapshot shape is defined in
[../config/logic.md](../config/logic.md#snapshot-sections). The session object
is defined in [playback.md](playback.md).

## The connection

1. The client upgrades `GET /ws`.
2. The Daemon subscribes the socket to the broadcast channel before it sends
   `INIT`. This makes sure that later state changes reach the socket.
3. The Daemon sends `INIT` first. It then sends one full `SESSIONS` frame
   built from the current state, with the same revision. The socket stores that
   revision as its session base.
4. After `INIT`, the client can call HTTP read routes and send `VIEW_REQUEST`
   or `VIEW_CLOSE` frames.

The endpoint has no authentication. The `Host` and `Origin` guard runs on
mutating `/api/` requests only, so it does not run on `GET /ws`.

The broadcast channel holds 1024 state events. When a socket falls behind and
the channel reports lag, the Daemon closes that socket with close code `1011`
and the reason `broadcast lagged; reconnect to refresh state`. The client
reconnects, receives a fresh `INIT`, and sends `VIEW_REQUEST` again for the
Views it needs.

## Shared revision

The Daemon keeps one monotonic state revision. Every state publish that changes
state increases it. Browser-local UI state never changes the revision. `INIT`, `CONFIG_UPDATE`, `MEDIA_UPDATE`, `SESSIONS`, and
`SESSIONS_DELTA` carry the revision. All frames from one state publish carry
the same revision. A `SESSIONS_DELTA` also carries `base`, the revision of the
previous session frame on that socket. `base` can be less than `revision - 1`
because a publish that sends no session frame still advances the revision.
`VIEW`, `VIEW_DELTA`, and `VIEW_ERROR` carry no revision field. A session
change advances the revision and sends one session frame. A session change is
a new MPD sample, a lifecycle state change, a reload rebuild that differs
outside elapsed, or a publish whose rebuilt owners differ from the previous
session. A publish whose session stays equal sends its update frames and no
session frame.

## Server frames

Every server frame is a JSON object with a `type` string. Server frame types
are `INIT`, `CONFIG_UPDATE`, `MEDIA_UPDATE`, `SESSIONS`, `SESSIONS_DELTA`,
`VIEW`, `VIEW_DELTA`, `VIEW_ERROR`, and `ERROR`.

### `INIT`

The first frame. It carries the snapshot from `GET /api/init` with `type` set
to `"INIT"`.

```json
{
  "type": "INIT",
  "revision": 42,
  "media": ["album", "film"],
  "filters": ["main_library", "vapor_memory"],
  "orders": ["az", "default"],
  "facets": { "genre": ["Jazz", "Rock"] },
  "presets": {},
  "actions": ["play", "queue"]
}
```

| Field | Meaning |
| --- | --- |
| `revision` | Monotonic revision of the committed server state. |
| `media` | Declared Media type names in natural name order. |
| `filters` | Filter names in natural name order. |
| `orders` | Order names in natural name order. |
| `facets` | Facet names in natural name order, each mapped to its ordered facet value list. |
| `presets` | Every Preset nested by role and name in natural name order, emitted verbatim. |
| `actions` | Declared Action names in natural name order. |

`INIT` replaces all earlier server state for the client.

### `CONFIG_UPDATE`

```json
{ "type": "CONFIG_UPDATE", "revision": 43 }
```

The `/api/init` snapshot may have changed. A configuration reload always sends
this frame, and an Update pass sends it when a Facet value order changed. This
covers declared Media types, filters, orders, facets or facet value order,
Presets, and Actions. The client calls `GET /api/init`.

### `MEDIA_UPDATE`

```json
{
  "type": "MEDIA_UPDATE",
  "revision": 43,
  "media_type": "album",
  "changed": ["SAW 85-92"],
  "removed": ["Old Album"]
}
```

Sent once per Media type after an Update pass changes that Media type.

| Field | Meaning |
| --- | --- |
| `revision` | Monotonic revision of the state publish. |
| `media_type` | The Media type this frame covers. |
| `changed` | New or changed Entity ids in natural string order. |
| `removed` | Entity ids that left the index in natural string order. |

An Entity that was verified and found clean is not in the frame. The frame
appears only when `changed` or `removed` holds at least one id. Frames for one
publish use Media type natural order. The client calls `POST /api/view` for
its current View or for the changed Entities.

### `SESSIONS`

```json
{ "type": "SESSIONS", "revision": 43, "mpd": { "state": "playing", "items": [] } }
```

Playback session state. The full frame carries the complete session object as
the `mpd` field. The object is always present. Its `state` is `disabled`,
`unavailable`, or a player state. The lifecycle states carry only `state`.
The player states carry the complete player fields in [playback.md](playback.md).

The client replaces its session state with this frame and stores `revision`.
A socket gets a full `SESSIONS` frame after `INIT`. A lifecycle state change
uses a full frame, and a player change uses a full frame when it is not larger
than the delta.

### `SESSIONS_DELTA`

```json
{
  "type": "SESSIONS_DELTA",
  "base": 42,
  "revision": 43,
  "mpd": { "state": "paused", "elapsed": 13.0 }
}
```

One playback session change against the previous session frame on this socket.
The `mpd` field is a player-state object. A delta applies only between two
player states.

- `base` is the revision of the previous session frame sent on this socket.
  A publish that sends no session frame can leave a gap between `base` and
  `revision`.
- `revision` is the new revision after the client applies this frame.
- A field present in `mpd` replaces the session field with that name.
- A field absent from `mpd` stays unchanged.
- `null` is a real value. `"duration": null` sets duration to null and
  `"current": null` clears the current item.
- `items`, when present, replaces the whole `items` array. A present `items`
  field replaces every item and its `tags` map as one value.
- The server sends a delta only when its encoded frame is smaller than the
  encoded full `SESSIONS` frame.
- The client applies a delta only when `base` matches its stored revision.
  On a mismatch it drops the delta and closes the socket for a fresh `INIT`
  and full `SESSIONS` frame.

### `VIEW`

```json
{
  "type": "VIEW",
  "view": "grid",
  "targets": [
    { "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" }
  ],
  "trees": {
    "album": {
      "AFX - 2005 - Hangable Auto Bulb": {
        "tags": { "album": "Hangable Auto Bulb" },
        "info": { "total_discs": 1 }
      }
    }
  },
  "buckets": []
}
```

A complete current document for one View. It replaces the client's entire
state for that View.

- `targets` is always present and ordered by the request's `sequence`.
- `trees` is present when the request carried `branches`.
- `buckets` is present when the request carried `split`.

The server sends `VIEW` as the answer to every valid `VIEW_REQUEST`, when a
recomputed delta is not smaller than the full frame, and on reconnect when the
client sends `VIEW_REQUEST` again.

### `VIEW_DELTA`

```json
{
  "type": "VIEW_DELTA",
  "view": "grid",
  "trees": {
    "album": {
      "Syro": {
        "tags": { "album": "Syro" },
        "info": { "total_discs": 1 }
      }
    }
  }
}
```

A delta carries only sections that differ from the last complete document the
server sent for that View. An absent section is unchanged. A present section
replaces or merges by its rule:

- `targets` present replaces the full ordered target list. The client drops
  `trees` entries whose target leaves the new `targets`.
- `trees` present is an object of target entries. A present entry replaces
  that target's whole tree. A `null` entry removes that target's tree. An
  absent entry stays unchanged.
- `buckets` present replaces the whole bucket section.
- A present empty value (`targets: []`, `trees: {}`, `buckets: []`) clears
  that section.
- `trees` and `buckets` appear only for Views whose request carried `branches`
  or `split`.

The server compares the encoded delta with the encoded full `VIEW`. It sends
`VIEW_DELTA` only when the delta is smaller, and sends `VIEW` otherwise.

### `VIEW_ERROR`

```json
{ "type": "VIEW_ERROR", "view": "grid", "error": "split[0]: unknown facet 'none'" }
```

- `view` is present when the client frame had a valid non-empty `view` string.
  It is omitted when the frame did not name a valid View.
- `error` names the failing field path and cause. Validation messages match
  `POST /api/view`.

A failed `VIEW_REQUEST` leaves an existing open View unchanged. A failed
request for an unopened id leaves that id closed. A failed frame keeps the
socket and other open Views alive.

When a server-side recompute for an open View fails, the server sends
`VIEW_ERROR` for that View and keeps its last-sent document. A later
successful recompute sends `VIEW` or `VIEW_DELTA` from that kept document.

### `ERROR`

```json
{ "type": "ERROR", "error": "unknown frame type 'play'" }
```

`ERROR` carries only `type` and `error`. The server sends it for malformed
JSON, JSON that is not an object, a missing or non-string `type`, or a `type`
string outside `VIEW_REQUEST` and `VIEW_CLOSE`. It keeps the socket open.

## Client frames

The server dispatches on exact `type` values. The client frame types are
`VIEW_REQUEST` and `VIEW_CLOSE`.

### `VIEW_REQUEST`

```json
{
  "type": "VIEW_REQUEST",
  "view": "grid",
  "predicate": { "media": "album" },
  "sequence": { "order": "az" },
  "split": [{ "facet": "genre" }],
  "branches": {
    "album": [["tags"], ["info"], ["images"], ["objects"]]
  }
}
```

- `type` is `"VIEW_REQUEST"`.
- `view` is required and must be a non-empty string.
- `predicate`, `sequence`, `split`, and `branches` use the exact shapes and
  defaults in [view.md](view.md).
- Unknown request fields fail with `VIEW_ERROR`.
- A `VIEW_REQUEST` for an unopened id opens that View.
- A `VIEW_REQUEST` for an open id replaces its request and resets its last-sent
  state.
- Every valid `VIEW_REQUEST` receives one complete `VIEW` frame.
- A socket holds at most 16 open Views. A request that opens a seventeenth
  View fails with `VIEW_ERROR`. Replacing an open View keeps its slot.

### `VIEW_CLOSE`

```json
{ "type": "VIEW_CLOSE", "view": "focus" }
```

- `type` and `view` are the only allowed fields.
- `view` is required and must be a non-empty string.
- The server removes the View and all its server state.
- A close for an id that is not open is ignored.
- `VIEW_CLOSE` sends no reply.
- Closing the socket drops every open View.

## Frame order

One writer task per socket keeps frame order. `INIT` is always first. One
state publish sends frames in this order:

1. `CONFIG_UPDATE` when the snapshot sections changed.
2. `MEDIA_UPDATE` for each changed Media type in Media type natural order.
3. `VIEW` or `VIEW_DELTA` for each open View in open-view order.
4. `SESSIONS` or `SESSIONS_DELTA` when the publish changes session state.

A valid `VIEW_REQUEST` answer is one `VIEW` frame and can follow any earlier
frame.

## View recomputation

A socket holds a map from open View ids to the accepted request, the last
complete document sent to that client, and the base for the next delta.

- On `VIEW_REQUEST`, the server evaluates the request against the current
  Entity index and Logic state and sends one full `VIEW`.
- On an Entity index change, Logic change, or configuration reload, the server
  re-evaluates every open View.
- If the new document equals the last-sent document, the server sends nothing
  for that View.
- Otherwise the server builds the section delta and the full frame. It sends
  the delta only when its encoded JSON is smaller than the encoded full frame.
  It stores the sent document as the new last-sent state.
- A reconnecting client starts with a fresh `INIT` and sends `VIEW_REQUEST`
  again. The answer is a full `VIEW`.
