# `/ws` socket

Owns: The single /ws socket: connection lifecycle, update frames, View subscriptions, errors, and ordering.
Code homes: crates/datamile-server

One WebSocket endpoint carries the live push protocol. A connection holds the
bootstrap snapshot, push-only update notifications, named View subscriptions,
and the playback session object. The request fields and response sections for
a View are defined in `engine/view.md`. The snapshot shape is defined in
`wire/http.md`. The session object is defined in `playback/playback.md`.

## Frames and directions

Client to server:

- `VIEW_REQUEST`
- `VIEW_CLOSE`

Server to client:

- `INIT`
- `CONFIG_UPDATE`
- `MEDIA_UPDATE`
- `SESSIONS`
- `SESSIONS_DELTA`
- `VIEW`
- `VIEW_DELTA`
- `VIEW_ERROR`
- `ERROR`

Every frame is a JSON text object with a `type` string. Update frames are
push-only server-to-client notifications. A client acts on one by calling the
HTTP read route named by the frame. `SESSIONS` carries the complete playback
state and `SESSIONS_DELTA` carries a change against the last session frame on
the socket. Playback frames name no HTTP read route.

## Connection lifecycle

1. The client upgrades `GET /ws`.
2. The server subscribes the socket before it sends `INIT`. This makes sure that
   later state changes reach the socket.
3. The server sends `INIT` first, before any other frame. It then sends one
   full `SESSIONS` frame built from the current state, with the same revision.
   The socket stores that revision as its session base.
4. After `INIT`, the client can call HTTP read routes and send `VIEW_REQUEST`
   frames.

`INIT` carries the snapshot from `wire/http.md` with `"type": "INIT"` and the
current `revision`. It replaces all earlier server state for the client.

## Revision

Every committed state change increases the monotonic `revision`.
`INIT`, `CONFIG_UPDATE`, `MEDIA_UPDATE`, `SESSIONS`, and `SESSIONS_DELTA`
carry the revision; all frames from one state publish that carry a revision
carry the same value. `INIT` carries the revision at send time.

A session change advances the revision and sends one session frame. A session
change is a new sample, a lifecycle state change, a reload rebuild whose
session differs outside elapsed, or a publish whose rebuilt item owners differ
from the last published owners (`playback/playback.md`). A publish whose
session stays equal sends its update frames and no session frame. A pass that
changes nothing advances no revision and sends no frame.

A `SESSIONS_DELTA` also carries `base`, the revision of the previous session
frame sent on that socket. `base` can be less than `revision - 1` because a
publish that sends no session frame still advances the revision. `VIEW` and
`VIEW_DELTA` carry no revision field; their content reflects the state at send
time.

## Update frames

### `CONFIG_UPDATE`

```json
{ "type": "CONFIG_UPDATE", "revision": 42 }
```

The `/api/init` snapshot changed. This covers declared Media types, `filters`,
`orders`, `facets` or facet value order, `presets`, and `actions`. The client
calls `GET /api/init`.

### `MEDIA_UPDATE`

```json
{
  "type": "MEDIA_UPDATE",
  "revision": 42,
  "media_type": "album",
  "changed": ["AFX - 2005 - Hangable Auto Bulb"],
  "removed": ["Old Album"]
}
```

Entity data changed for one Media type. `changed` lists new or changed Entity
ids. `removed` lists ids that left the index. Both arrays use natural string
order. A `MEDIA_UPDATE` occurs for a Media type with at least one id in
`changed` or `removed`.

The client calls `POST /api/view` for its current View or for the changed
Entities.

### `SESSIONS`

```json
{ "type": "SESSIONS", "revision": 43, "mpd": { "state": "playing", "items": [] } }
```

Playback session state. The full frame carries the complete session object as
the `mpd` field. The object and its fields are defined in
`playback/playback.md`. The object is always present. Its `state` is
`disabled`, `unavailable`, or a player state.

The client replaces its session state with this frame and stores `revision`.
A socket gets a full `SESSIONS` frame after `INIT`, and the server sends a full
frame on a later session change when it cannot send a smaller
`SESSIONS_DELTA`. No request is sent and no close frame exists;
`playback/playback.md` owns when a session frame is sent.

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
The `mpd` field is a player-state object. The server sends `SESSIONS_DELTA`
only between two player states and only when its encoded frame is smaller than
the encoded full `SESSIONS` frame. A change between a lifecycle state and a
player state uses a full `SESSIONS` frame.

- `base` is the revision of the previous session frame sent on this socket.
- `revision` is the new revision after the client applies this frame.
- A field present in `mpd` replaces the session field with that name.
- A field absent from `mpd` stays unchanged.
- `null` is a real value. `"duration": null` sets duration to null and
  `"current": null` clears the current item.
- `items`, when present, replaces the whole `items` array. The server sends no
  nested merge inside an item or its `tags` map.

The client applies a delta only when `base` equals its stored session revision,
then it stores `revision`. On a mismatch, the client drops the delta and closes
the socket to reconnect for a fresh `INIT` and full `SESSIONS` frame.

## Frame order

One writer task per socket keeps frame order. `INIT` is always first.

One state publish sends frames in this order:

1. `CONFIG_UPDATE` when the snapshot sections changed.
2. `MEDIA_UPDATE` for each changed Media type.
3. `VIEW` or `VIEW_DELTA` for each open View, in open-view order.
4. `SESSIONS` or `SESSIONS_DELTA` when the publish changes session state.
   A lifecycle state change uses a full `SESSIONS` frame.

A valid `VIEW_REQUEST` answer is one `VIEW` frame. The client can send
`VIEW_REQUEST` at any time after `INIT`.

## View ids

Every `VIEW_REQUEST` and `VIEW_CLOSE` frame carries a `view` field. The client
chooses a non-empty string for each open View on its socket. The id is unique
among the open Views on its socket and lives for one open View on one
connection. A client can use names such as `"grid"`, `"focus"`, or `"queue"`.

## Client frames

### `VIEW_REQUEST`

```json
{
  "type": "VIEW_REQUEST",
  "view": "grid",
  "predicate": { "and": [ { "media": "album" }, { "filter": "main_library" } ] },
  "sequence": { "order": "az" },
  "split": [ { "facet": "artist_tree" }, { "facet": "year" } ],
  "branches": {
    "album": [["tags"], ["info"], ["images"], ["objects"]]
  }
}
```

- `view` is required and must be a non-empty string.
- `predicate`, `sequence`, `split`, and `branches` have the exact shapes and
  defaults in `engine/view.md`.
- Unknown request fields fail with `VIEW_ERROR`.
- If `view` is not open, this opens it.
- If `view` is open, this replaces its request and its last-sent state.
- Every valid `VIEW_REQUEST` receives one `VIEW` frame.

### `VIEW_CLOSE`

```json
{ "type": "VIEW_CLOSE", "view": "focus" }
```

- `type` and `view` are the only allowed fields.
- `view` is required and must be a non-empty string.
- The server removes the View and all its server state.
- The server ignores a close for an id that is not open.
- `VIEW_CLOSE` is silent.
- Closing the socket drops every open View.
- The socket allows 16 open Views. A `VIEW_REQUEST` that opens a seventeenth
  View fails with `VIEW_ERROR`. Replacing an open View keeps its existing slot.

## Server frames

### `INIT`

The current snapshot from `wire/http.md` with `"type": "INIT"`.

### `VIEW`

```json
{
  "type": "VIEW",
  "view": "grid",
  "targets": [
    { "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" },
    { "media": "album", "id": "Aphex Twin - 1996 - Richard D. James Album" }
  ],
  "trees": {
    "album": {
      "AFX - 2005 - Hangable Auto Bulb": { "tags": { "album": "Hangable Auto Bulb" }, "info": { "total_discs": 1 } }
    }
  },
  "buckets": [
    {
      "facet": "artist_tree",
      "value": "Aphex Twin",
      "targets": [ { "media": "album", "id": "Aphex Twin - 1996 - Richard D. James Album" } ]
    }
  ]
}
```

A `VIEW` frame is the complete current document for that View. It replaces the
client's entire state for that View:

- `targets` is always present and ordered by the request's `sequence`.
- `trees` is present if and only if the request carried `branches`.
- `buckets` is present if and only if the request carried `split`.

The server sends `VIEW`:

1. as the answer to every valid `VIEW_REQUEST`;
2. when a server-side change would produce a `VIEW_DELTA` whose JSON is not
   smaller than the full `VIEW`;
3. on reconnect, in answer to each `VIEW_REQUEST` the client sends again.

### `VIEW_DELTA`

```json
{
  "type": "VIEW_DELTA",
  "view": "grid",
  "trees": {
    "album": {
      "Syro": { "tags": { "album": "Syro" }, "info": { "total_discs": 1 } }
    }
  }
}
```

A `VIEW_DELTA` carries only sections that differ from the server's last-sent
document for that View. An absent section is unchanged. A present section
replaces or merges by its rule:

- `targets` present: replace the full ordered target list. The client drops
  `trees` entries whose target leaves the new `targets`.
- `trees` present: an object of target entries. A present entry replaces that
  target's whole tree. An entry value of `null` removes that target's tree. An
  absent entry stays unchanged.
- `buckets` present: replace the whole `buckets` section.
- A present section with an empty value (`targets: []`, `trees: {}`,
  `buckets: []`) clears that section.
- `trees` and `buckets` appear only for Views whose request carried `branches`
  or `split`.

### `VIEW_ERROR`

```json
{ "type": "VIEW_ERROR", "view": "grid", "error": "split[0]: unknown facet 'none'" }
```

- `view` is present when the client frame had a valid non-empty view string.
  It is omitted when the frame did not name a valid View.
- `error` is a string naming the failing field path and cause, using the same
  messages as `POST /api/view` validation.
- A failed `VIEW_REQUEST` leaves an existing open View unchanged. A failed
  request for an unopened id leaves that id closed.
- A failed frame keeps the socket and other open Views unchanged.
- If a server-side recomputation for an open View fails, for example an
  unreadable stored Lock during tree projection, the server sends `VIEW_ERROR`
  for that View and keeps its last-sent state. A later successful recomputation
  sends `VIEW` or `VIEW_DELTA`.

### `ERROR`

```json
{ "type": "ERROR", "error": "unknown frame type 'play'" }
```

`ERROR` carries `type` and `error`. The server replies with `ERROR` for a frame
with malformed JSON, JSON that is not an object, a missing or non-string
`type`, or a `type` string outside `VIEW_REQUEST` and `VIEW_CLOSE`.

The server dispatches on exact `type` values.

Both `VIEW_ERROR` and `ERROR` keep the socket open.

## View lifecycle and recomputation

- A socket holds a map from open View ids to View state. Each entry holds the
  last accepted request, the last-sent complete document, and the comparison
  base for the next delta.
- On `VIEW_REQUEST`, the server evaluates the request against the current Entity
  index and Logic state and sends one `VIEW` frame. It stores that document as
  the last-sent state for the View.
- On an Entity index change, Logic change, or Reload, the server re-evaluates
  each open View on the socket against the current state. If the result equals
  the last-sent document, it sends nothing for that View.
- If the result differs, the server builds the section delta and encodes both
  the delta and the full `VIEW`. If the encoded delta is not smaller than the
  encoded full frame, it sends `VIEW`. Otherwise, it sends `VIEW_DELTA`. It
  then stores the document it sent as the new last-sent state.
- The comparison uses the last state sent on this socket.
- Frames on one socket are ordered. A batch of frames from one state publish
  uses the order in the Frame order section.
- TCP delivery keeps frames in order. The server holds the comparison base. A
  reconnect repairs state when the client sends `VIEW_REQUEST` again, and the
  first answer is `VIEW`. A reconnecting client establishes each View with
  `VIEW_REQUEST`.

## Slow socket

The server broadcasts state events through one channel with room for 1024
frames. If a socket falls behind and the channel reports lagged frames, the
server closes that socket with a clear close reason. The client reconnects,
receives a fresh `INIT` and full `SESSIONS`, fetches the HTTP read routes it
needs, and sends `VIEW_REQUEST` again for its open Views.

## Boundaries

- `/ws` is the only WebSocket endpoint. This document owns its connection,
  frames, ordering, and View subscription lifecycle.
- `wire/http.md` owns the `INIT` snapshot shape and HTTP read routes.
- `engine/view.md` owns the View request and response sections shared with HTTP.
- `playback/playback.md` owns the session object and when a session frame is
  sent. This document owns the session frame shapes, `base`, merge rules,
  revision, and order.
- `config/presets.md`, `engine/logic.md`, `config/actions.md`, and `playback/playback.md` own the shapes
  of the snapshot sections and the state behind update frames.
- `clients/web-app/view.md` owns the web client View set, request updates, offline
  behavior, and data use.
- Update frames are notifications. Resource data comes from HTTP read routes or
  open View subscriptions. Session frames are the exception: they carry the
  session object itself.
