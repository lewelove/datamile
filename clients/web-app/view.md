# Web app data and live Views

Owns: Web client data sources, the open View set, request updates, playback control conventions, offline behavior, the summary map, and prewarmer order.
Code homes: interfaces/web-app

The web app reads configuration from `GET /api/init` and the socket `INIT`
frame, and applies saved UI state from browser storage at start. It reads
Entity data from live View subscriptions on
`/ws`. The View request and response shapes are in `engine/view.md`. The socket
frames, ordering, and reconnect rules are in `wire/ws.md`. The Preset data
model and validation are in `config/presets.md`. Playback state arrives in the
socket session frames; its shape is in `playback/playback.md`. Playback
changes go through configuration Actions.

## Preset roles and View composition

The role names are a web app convention; the Preset data model itself lives in
`config/presets.md`. Four option roles drive the menus:

| Option role | Ready-made value | Meaning in the app |
| --- | --- | --- |
| `filter` | `predicate` | A selectable refinement of the screen's base predicate |
| `order` | `sequence` | A selectable ordering of the targets |
| `group` | `split` | A selectable bucket split for the sidebar |
| `action` | `action` | A button that calls a declared Action |

Screen and container roles are also app conventions: `library`, `cabinet`, and
`shelf`. A screen Preset carries its base `predicate`, `sequence`, and optional
`split`, and lists its options and children in `presets`. The app filters the
references by role to build each menu and keeps reference order as menu order.

Action Presets use role `action`. They carry `label`, optional `description`,
and `action` naming the declared Action. A screen lists action Presets in
`presets` like other options. The app shows the Preset text and calls the
Action by the `action` field value with its chosen targets.

Example option Presets:

```lua
datamile.preset({ "filter", "main_library" }, {
  label = "Main Library",
  predicate = { filter = "main_library" },
})

datamile.preset({ "order", "az" }, {
  label = "Alphabetical",
  sequence = { order = "az" },
})

datamile.preset({ "group", "genre" }, {
  label = "Genre",
  split = { { facet = "genre" } },
})

datamile.preset({ "group", "artist_year" }, {
  label = "Artist / Year",
  split = {
    { facet = "artist_tree" },
    { facet = "year" },
  },
})
```

Example action Preset:

```lua
datamile.preset({ "action", "play" }, {
  label = "Play",
  description = "Replace the queue with the chosen tracks",
  action = "play",
})
```

Example screen Preset:

```lua
datamile.preset({ "library", "all_albums" }, {
  label = "All Albums",
  predicate = { media = "album" },
  sequence = { order = "default" },
  presets = {
    { "filter", "main_library" },
    { "order", "default" },
    { "order", "az" },
    { "group", "genre" },
    { "group", "artist_year" },
    { "action", "play" },
  },
})
```

View composition builds one View request from the screen Preset and the chosen
option Presets:

- Base values come from the screen Preset: declared `predicate`, `sequence`,
  and optional `split`. A declared value carries into the View request. An
  undeclared `predicate` or `sequence` stays absent, and the server applies
  the View default at call time.
- A chosen `filter` option contributes its `predicate`. When the screen Preset
  declares a base predicate, the request predicate is `{ "and": [
  base.predicate, option.predicate ] }`. Otherwise the option predicate is
  used directly.
- A chosen `order` option replaces `sequence` with its own value.
- A chosen `group` option replaces `split` with its own value.
- An `action` Preset exposes a declared Action. The app shows its label and
  description and calls the Action by its `action` field value with its chosen
  targets.
- The app sets the `branches` Media type map for its rendering in the request.
- The selected option is kept as a Preset reference while the screen is open,
  so its label and description are available without another lookup.

An option Preset exists where the app exposes it. A screen may use a primitive
directly in its base predicate or sequence. One primitive may back several
Presets, for example a chain of Facets each with its own label.

## The View set

The app keeps four named Views open on its socket. Each id lives for the
connection. A changed request replaces the request under the same id. The app
does not send `VIEW_CLOSE` during normal use.

| View id | Request | Purpose |
| --- | --- | --- |
| `"grid"` | The active View request composed from the screen Preset per `config/presets.md`, with the app's row `branches` map and `split` | Paints the grid rows and sidebar buckets |
| `"focus"` | `predicate: false` and `branches: {}` when the drawer is closed. While the drawer is open, `predicate: { "media": media, "id": id }` and `branches: { "<media>": [[]] }`. `sequence` and `split` are omitted. | Gives the focused Entity object to the drawer |
| `"queue"` | `branches: { "album": [[]] }` when `album` is declared, else `branches: {}`, with `sequence` and `split` omitted. With owned albums, `predicate` is `{ "or": [ { "media": "album", "id": id }, ... ] }` over the unique album owner ids from the queue items and the current item. With no owned album, `predicate` is `false`. | Gives one whole album Entity object per owned album in the queue and current item |
| `"covers"` | `predicate: { "media": "album" }`, with `sequence` and `split` omitted, and `branches: { "album": [["images", "main", 1, "address"]] }`. When `album` is not declared, `predicate` is `false` and `branches` is `{}`. | Gives the cover address of every album for the prewarmer |

The `"grid"` row `branches` has one entry for every Media type in the
snapshot `media` list. Each entry is
`[["tags"], ["info"], ["images"], ["objects"]]`. A key absent from a Lock
stays absent from that target's tree.

## Display fields

Entity text comes from `tags`, typed display values come from `info`,
structured JSON comes from `objects`, and covers come from `images`.

Album and track duration uses `info.duration_ms` in milliseconds. The app
formats the duration text from `duration_ms`.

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
`"focus"` request uses `predicate: false` and `branches: {}`. The `"queue"`
request uses the remaining album owner ids and uses `branches: {}` when
`album` is not declared.

The app sends `VIEW_REQUEST` for each View whose request changed. An unchanged
View keeps its request and receives the server recompute for that state
publish.

## Playback controls

The app's playback state is the `mpd` field of the last session frame. It is
always an object; its `state` and fields are in `playback/playback.md`. The
lifecycle states `disabled` and `unavailable` show no playback controls and no
player state. A player state shows the player controls. The app ticks
`elapsed` locally between frames. A `SESSIONS` frame replaces the whole
session and stores its revision as the base. A `SESSIONS_DELTA` applies when
its `base` matches the stored revision, and the app then stores the new
revision. On a mismatch the app drops the delta and closes the socket so
reconnect gives a fresh `INIT` and full `SESSIONS` frame. A session frame that
carries `elapsed` resets the local elapsed base.

The app changes playback only through configured Actions, called with
`POST /api/x` (`config/actions.md`). It calls an Action by a fixed name only
when the snapshot `actions` list declares that name. An undeclared Action
hides its control.

| Control | Action name | Targets | Options |
| --- | --- | --- | --- |
| Play album | `play_album` | One whole album target | none |
| Play disc | `play_disc` | One whole album target | `["<discnumber>"]` |
| Play track (drawer row double-click) | `play_track` | One clicked track target | none |
| Queue album | `queue_album` | One whole album target | none |
| Queue disc | `queue_disc` | One whole album target | `["<discnumber>"]` |
| Play or pause | `toggle_pause` | none | none |
| Next track, previous track | `next`, `previous` | none | none |
| Activate a queue row (click) | `jump` | none | `["<queue item id>"]` |

- A whole album target is `{ "media": "album", "id": "<album id>", "steps": [] }`.
  Its value is the whole album Entity object, and its Lock is the full Lock
  envelope.
- A clicked track target is `{ "media": "album", "id": "<album id>",
  "steps": ["nodes", "track", N] }`, where `track` is the album's track node
  list and `N` is the 1-based index in that list. Its value is the clicked
  track node, and its Lock is the full album Lock envelope.
- The app sends one target per control. The config Action decides the queue
  paths and the start position from that target, the album Lock, and the
  track tags and info. The app sends no prebuilt track list.
- Drawer track rows play on double-click only. Queue rows jump on click only.
  Track rows take no keyboard focus and no Enter activation.
- `play_disc` and `queue_disc` send the track's `info.discnumber` value as a
  string in `options[0]`. Album and track actions send no options.
- Each Action name is independent. An undeclared Action hides its own control
  while the other controls stay visible.
- Actions that do not change the queue (`toggle_pause`, `next`, `previous`,
  `jump`) receive no targets and read `d.mpd.session()`. `jump` takes the queue
  item `id` from the session item in `options[0]`.
- Config Actions keep duplicate paths and target order when they build a
  queue. The same file may enter the queue twice.
- `/api/x` is the only playback call; there is no fixed playback route.

## Queue Entity data

Playback session state is the `mpd` object of the last session frame. It owns
queue membership, item order, item ids and positions, the current item pointer,
player fields, elapsed, duration, path, tags, and owners.
`playback/playback.md` defines that object.

The app joins each queue item and the current item to the `"queue"` trees by
the item `owners` `(media, id)` pair. The tree supplies the Entity tags, info,
objects, images, and nodes. Every item stays in its queue or current-item
position and keeps its session `duration`.

A session frame delivers the queue items and current item. Before the first
session frame arrives, the app shows no placeholder. An item whose `owners`
list is empty shows the placeholder `—` in each Entity display field. An item
with at least one owner reads each Entity display field from its matching
tree entry and track fields. When the tree entry or field is absent, that
field is empty until a later View update supplies the value. A `null` value
in a tree field displays as empty, the same as an absent field. Session item
`tags` are never rendered as Entity data.

The app sends a new `"queue"` request only when the set of owned album ids
changes. A queue reorder or a track change inside the same album set keeps the
request and the accepted trees.

## Summary map and prewarmer

Every accepted tree from the four Views feeds one summary map keyed by
`(media, id)`. The map supplies the cover address, tags, info, objects, and
images used by grid cards, queue headers, the now-playing screen, and the
prewarmer.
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
- `config/presets.md` owns the Preset data model, validation, and wire
  shape.
- This document owns the web app Preset roles, menu building, and the rules
  for composing a View request from Preset values.
- `playback/playback.md` owns the session object and owner derivation.
- This document owns the web app playback control names, target payloads,
  option values, and the queue View updates.
- `wire/http.md` owns the snapshot and the HTTP read routes.
- This document owns the web client View set, request updates, offline
  behavior, summary map, and prewarmer order.
- `library/images.md` owns the image routes and image rendering.
- `clients/web-app/ui.md` owns UI layout, styling, saved UI state, and
  keyboard shortcuts.
