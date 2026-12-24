# Web app data and live Views

Owns: Web client data sources, the open View set, request updates, offline behavior, the summary map, and prewarmer order.
Code homes: interfaces/web-app

The web app reads configuration and saved UI state from `GET /api/init` and
the socket `INIT` frame. It reads Entity data from live View subscriptions on
`/ws`. The View request and response shapes are in `engine/view.md`. The socket
frames, ordering, and reconnect rules are in `wire/ws.md`. The rules for
composing a View request from Preset values are in `config/presets.md`. Playback
session state is in `playback/playback.md`.

## The View set

The app keeps four named Views open on its socket. Each id lives for the
connection. A changed request replaces the request under the same id. The app
does not send `VIEW_CLOSE` during normal use.

| View id | Request | Purpose |
| --- | --- | --- |
| `"grid"` | The active View request composed from the screen Preset per `config/presets.md`, with the app's row `branches` and `split` | Paints the grid rows and sidebar buckets |
| `"focus"` | `predicate: false` and `branches: [[]]` when the drawer is closed. While the drawer is open, `predicate: { "media": media, "id": id }` and `branches: [[]]`. `sequence` and `split` are omitted. | Gives the focused Entity object to the drawer |
| `"queue"` | `branches: [[]]`, with `sequence` and `split` omitted. With owned albums, `predicate` is `{ "or": [ { "media": "album", "id": id }, ... ] }` over the unique album owner ids from the queue items and the current item. With no owned album, `predicate` is `false`. | Gives one whole album Entity object per owned album in the queue and current item |
| `"covers"` | `predicate: { "media": "album" }`, with `sequence` and `split` omitted, and `branches: [["images", "main", 1, "address"]]`. When `album` is not declared, `predicate` is `false`. | Gives the cover address of every album for the prewarmer |

## Lifecycle

The app sends no frame before `INIT`. After `INIT`, it sends the current
request for all four Views. A later change to a View request replaces that
request under the same id.

A socket close drops the server View state. The app keeps its last accepted
documents drawn while the socket is closed. It drops user actions until the
next `INIT` and sends no frame during that time. It shows no connection
banner, modal, or loading state. After the next `INIT`, it sends the current
request for all four Views again.

The app applies `VIEW` and `VIEW_DELTA` in arrival order. A `VIEW` replaces the
last accepted document for that View. A `VIEW_DELTA` applies its sections to
that document by the rules in `wire/ws.md`.

A `VIEW_ERROR` leaves the last accepted document for that View in place. The
app writes the error to the console. A later `VIEW` or `VIEW_DELTA` updates
the screen in place.

## Snapshot changes

`CONFIG_UPDATE` leads to `GET /api/init`. The app applies the new snapshot and
re-validates its screen Preset state.

The app filters the Media types of focus and queue owners against the declared
`media` list. If the focused Media type is gone, the drawer closes and the
`"focus"` request uses `predicate: false`. The `"queue"` request uses the
remaining album owner ids.

The app sends `VIEW_REQUEST` for each View whose request changed. An unchanged
View keeps its request and receives the server recompute for that state
publish.

## Queue Entity data

Playback session state owns queue membership, item order, item ids, the current
item, player fields, elapsed, duration, path, owners, and MPD song tags.
`playback/playback.md` defines that state.

The app joins each queue item and the current item to the `"queue"` trees by
the item `owners` `(media, id)` pair. The tree supplies the Entity tags,
objects, images, and nodes. An item with no owner or no tree uses its playback
fields as the fallback.

The app sends a new `"queue"` request only when the set of owned album ids
changes. A queue reorder or a track change inside the same album set keeps the
request and the accepted trees.

## Summary map and prewarmer

Every accepted tree from the four Views feeds one summary map keyed by
`(media, id)`. The map supplies the cover address, tags, objects, and images
used by grid cards, queue headers, the now-playing screen, and the prewarmer.
An entry leaves the map when no accepted View document holds that target.

The prewarmer warms covers in two passes. It takes the current `"grid"`
targets first, in grid order. It then takes the remaining targets from
`"covers"` in their target order. A grid change moves the new grid targets
ahead of the remaining albums without a new `"covers"` request. A covers delta
updates the set of valid cover addresses and drops stale covers.

## Boundaries

- `wire/ws.md` owns socket frames, frame order, connection lifecycle, and the
  server View state.
- `engine/view.md` owns the View request and response shapes, projection, and
  single-entity read.
- `config/presets.md` owns Preset values and the rules for composing a View
  request from them.
- `playback/playback.md` owns playback session state and owner derivation.
- `wire/http.md` owns the snapshot and the HTTP read routes.
- This document owns the web client View set, request updates, offline
  behavior, summary map, and prewarmer order.
- `library/images.md` owns the image routes and image rendering.
- `clients/web-app/ui.md` owns UI layout, styling, saved UI state, and
  keyboard shortcuts.
