# Playback

The socket carries playback state in session frames. A full `SESSIONS` frame
carries the complete session object in `mpd`. A `SESSIONS_DELTA` frame carries
changed player fields against the previous session frame. The frame shapes
and order are in [ws.md](ws.md). The session object is always present. Its
`state` tag is `disabled`, `unavailable`, `playing`, `paused`, or `stopped`.

## Playback Actions

The web app calls nine fixed Action names when the snapshot `actions` list
declares them. An undeclared Action hides its own control.

| Control | Action name | Targets | Options |
| --- | --- | --- | --- |
| Play album | `play_album` | One whole album target | none |
| Play disc | `play_disc` | One whole album target | `["<track info.discnumber>"]` |
| Play track (drawer row double-click) | `play_track` | One clicked track target | none |
| Queue album | `queue_album` | One whole album target | none |
| Queue disc | `queue_disc` | One whole album target | `["<track info.discnumber>"]` |
| Play or pause | `toggle_pause` | none | none |
| Next track | `next` | none | none |
| Previous track | `previous` | none | none |
| Activate a queue row | `jump` | none | `["<queue item id>"]` |

A whole album target is:

```json
{ "media": "album", "id": "<album id>", "steps": [] }
```

A clicked track target is:

```json
{ "media": "album", "id": "<album id>", "steps": ["nodes", "track", 1] }
```

The `track` index is 1-based in the album track node list. Album and disc
controls send one whole album target. Disc controls send the track
`info.discnumber` value as a string in `options[0]`. Double-clicking a drawer track row sends one clicked
track target. The config Action decides the queue paths and the start position
from the target, the album Lock, the track info, and the track tags. Each control
is visible
only when its own Action is declared. Drawer track rows and queue rows take no
keyboard focus. Queue rows jump on click.

The Actions call `d.mpd`. The function set is in
[../config/mpd.md](../config/mpd.md). `toggle_pause`, `next`, `previous`, and
`jump` read `d.mpd.session()`.

Example calls:

```sh
# Play every track of one album.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name":"play_album","targets":[{"media":"album","id":"SAW 85-92","steps":[]}]}'

# Play one track's disc from the clicked track.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name":"play_track","targets":[{"media":"album","id":"SAW 85-92","steps":["nodes","track",1]}]}'

# Jump to queue item 7.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name":"jump","options":["7"]}'

# Toggle pause.
curl -s -X POST http://127.0.0.1:8000/api/x \
  -H 'content-type: application/json' \
  -d '{"name":"toggle_pause"}'
```

A failed `d.mpd` call raises a Lua error and fails the Action request. The
service owns the error. A disabled service answers `<function>: MPD is
disabled`; an enabled service before its first sample answers `<function>: MPD
connection is down`. An Action handles an expected failure with `pcall` or by
reading `d.mpd.session().state`.

## Session object

```json
{
  "state": "playing",
  "volume": 80,
  "repeat": false,
  "random": false,
  "single": "disabled",
  "consume": false,
  "crossfade": 0,
  "elapsed": 12.5,
  "duration": 294.0,
  "current": { "position": 0, "id": 7 },
  "items": [
    {
      "id": 7,
      "position": 0,
      "path": "/music/SAW 85-92/01 Xtal.flac",
      "duration": 294.0,
      "tags": {
        "Title": ["Xtal"],
        "Artist": ["Aphex Twin"],
        "Album": ["Selected Ambient Works 85-92"]
      },
      "owners": [
        { "media": "album", "id": "SAW 85-92", "steps": ["nodes", "track", 1] }
      ]
    }
  ]
}
```

| Field | Type | Rule |
| --- | --- | --- |
| `state` | `"playing"`, `"paused"`, or `"stopped"` | MPD player state. |
| `volume` | integer 0..100 | MPD volume. |
| `repeat`, `random`, `consume` | boolean | MPD flags. |
| `single` | `"disabled"`, `"enabled"`, or `"oneshot"` | MPD single mode. |
| `crossfade` | seconds | MPD crossfade length. |
| `elapsed` | seconds | Computed when the object is built. |
| `duration` | seconds or `null` | `null` when MPD reports no total. |
| `current` | `{ "position", "id" }` or `null` | The current queue item pointer. |
| `items` | array | Queue items in queue order. |

Each item carries its MPD `id`, 0-based `position`, absolute `path`, `duration`
or `null`, full MPD `tags` map, and `owners`.

The `owners` list holds every Target whose `location.path` equals the item
path, sorted by Target identity. An unindexed path and a remote URL have an
empty `owners` list. A client joins an item to Entity data by its owner
`(media, id)` pair. Entity display fields come from that owner's View tree.
When the item has no matching tree, each Entity display field shows `—` and
the item keeps its queue position, identity, duration, and `tags` protocol
map.

`elapsed` is fresh when the server builds the frame. A `playing` session adds
the time since the last MPD sample to the sampled elapsed, capped at a positive
`duration`. A `paused` session uses the sampled elapsed. A `stopped` session
uses `0.0`. The client ticks `elapsed` locally between frames while the state
is `"playing"`. A session frame that carries `elapsed` resets the local base.
A `SESSIONS_DELTA` without `elapsed` keeps the local base.

## Lifecycle session objects

A session object always exists. `disabled` means `mpd.enabled` is false.
`unavailable` means MPD is enabled and the active run has no sample yet, or
the active run lost its connection and retries. Both lifecycle states carry
only `state`:

```json
{ "state": "disabled" }
```

```json
{ "state": "unavailable" }
```

The player states `playing`, `paused`, and `stopped` carry the full player
fields.

## When a frame is sent

A new MPD sample from a `Player`, `Queue`, or `Options` change sends one
session frame. A successful `d.mpd` command sends one session frame. Connection
loss clears the sample and sends a lifecycle session frame with `unavailable`.
A reconnect sample sends a full `SESSIONS` frame. An index publish (Update
pass or configuration reload) rebuilds the item owners from the last raw sample
and sends one session frame when the rebuilt session differs outside elapsed. An
unchanged session sends no session frame and still advances the revision. A
new socket receives `INIT` and then one full `SESSIONS` frame with the current
state. Later player changes use `SESSIONS_DELTA` when that frame is smaller
than `SESSIONS`. A lifecycle change uses a full frame.

`SESSIONS_DELTA` carries `base`, the revision of the previous session frame on
that socket, and `revision`, the new revision. `base` can be less than
`revision - 1` because a publish that sends no session frame still advances the
revision. Present fields replace, absent fields stay, and `items` replaces the
whole array. The client applies a delta only when `base` matches its stored
revision. A mismatch closes the socket so reconnect gives a fresh full frame.
