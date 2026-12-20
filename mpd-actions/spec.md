# MPD primitives in Lua, playback through Actions

## Problem Statement

Playback control is built into the Daemon. Fixed HTTP routes start an album,
change the queue, jump, stop, and toggle pause. A fixed MPD command layer
decides what each route does. The MPD bridge adds Datamile data to raw MPD
state, picks an album owner for a file, and copies lock metadata such as title,
artist, and duration into the status frame. The web app calls the fixed routes
and runs its own elapsed-time ticker.

This conflicts with the Action model. An **Action** is user-written Lua over
**Targets**. The configuration decides what a playback command means. Datamile
must provide clean primitives to read and change MPD state, not a second
playback policy layer. A client must see the same state that an **Action** reads,
and it must be able to call an **Action** to change that state.

The path boundary from `specs/location-uniqueness` is absolute
`location.path`. A playback primitive must accept that path and let Rust handle
the MPD URI form. A client must not learn `music_directory` or MPD protocol
details.

## Solution

Add one Lua namespace, `d.mpd`. It has one read function, `d.mpd.state()`, and a
small set of named commands that map to MPD protocol primitives. Commands take
absolute paths. Rust subtracts the configured `music_directory` before it sends
the command. On read, Rust joins the MPD URI with `music_directory` and returns
the absolute path.

Remove the fixed playback HTTP routes and the fixed MPD policy command layer.
Playback actions live in configuration and call `d.mpd`. Clients call them
through the existing `POST /api/x` contract. The configuration does not declare
or enforce the client call shape. A client convention sends file **Node** value
**Targets** to the playback actions.

Replace the old status frame with one `SESSIONS` frame. Each queue item inside
a session carries its `path` and its `owners` inline. The MPD fields such as `title` and
`artist` come only from MPD. Datamile data enters the state only through
`owners`, and the client resolves its own data from them. The Daemon builds one
state snapshot for both the WebSocket frame and `d.mpd.state()`.

The Daemon computes the current elapsed value when it builds a frame from the
last raw MPD sample. It does not run a broadcast timer. The client ticks between
frames with its own clock.

## User Stories

1. As an action author, I want `d.mpd.state()` to return the current MPD session,
   so that my action can branch on the player state and queue.
2. As an action author, I want the state shape to be the same as one session in
   the `SESSIONS` frame, so that I write one set of field names for Lua and for
   clients.
3. As an action author, I want `d.mpd.replace(paths, { start })` to clear the
   queue, add the paths, and start at one position, so that "play these files"
   is one call and one MPD command list.
4. As an action author, I want `d.mpd.add(paths, { at })` to append paths or
   insert them at one position, so that queue insertion keeps its order.
5. As an action author, I want `d.mpd.remove(id)` and `d.mpd.move(id, position)`
   to change the queue by stable item id, so that a concurrent queue change does
   not hit the wrong item.
6. As an action author, I want `d.mpd.clear()` and `d.mpd.shuffle()` to cover the
   remaining queue edits, so that common queue actions need no raw MPD command.
7. As an action author, I want `d.mpd.play()`, `pause()`, `resume()`, `stop()`,
   `next()`, and `previous()`, so that transport control is one clear verb.
8. As an action author, I want `d.mpd.jump(id)` to play a queue item by id, so
   that the client can play a queue row without computing its position.
9. As an action author, I want `d.mpd.seek(seconds)`, `seek_by(seconds)`, and
   `seek_id(id, seconds)`, so that absolute and relative seeks are explicit.
10. As an action author, I want setters for volume, repeat, random, single,
    consume, crossfade, and replay gain, so that player options stay in Lua
    instead of becoming more fixed routes.
11. As an action author, I want every command to fail with a Lua error when MPD
    rejects it or the connection is down, so that a broken action never reports
    success.
12. As an action author, I want to pass absolute `location.path` values, so that
    my action never reads `music_directory` or builds an MPD URI.
13. As a collector, I want Rust to subtract `mpd.music_directory` from an
    absolute path before it sends an MPD command, so that my configuration has
    one path base and my actions have one path shape.
14. As a collector, I want a path outside `music_directory` to fail before the
    send with an error that names the path, so that a wrong path is not a silent
    MPD rejection.
15. As a collector, I want `mpd.music_directory` to be required when MPD is
    enabled, so that path conversion always has one base.
16. As a collector, I want `d.mpd` calls to fail loudly when MPD is disabled, so
    that a playback action cannot look like a no-op.
17. As a client developer, I want the old fixed playback routes gone, so that
    every playback change goes through a declared **Action**.
18. As a client developer, I want `POST /api/x` to stay the one call shape for
    actions, so that playback actions need no special request path.
19. As a client developer, I want the `ActionMap` on `INIT` and `LOGIC_UPDATE` to
    list the playback actions, so that the client can render the controls the
    configuration declares.
20. As an album client, I want to send file **Node** value **Targets** to
    playback actions, so that the action body stays short and reads one
    `location.path` per target.
21. As a config author, I want the client call shape to stay a convention and not
    a config field, so that `d.action` keeps only `label`, `description`, and
    `run`.
22. As an action author, I want the action to check the target at runtime and
    fail loudly when it is not a file node, so that a wrong client call is not
    hidden.
23. As a client developer, I want one `SESSIONS` frame on `/ws`, so that the
    player state, queue, and owner targets arrive together.
24. As a client developer, I want each session item to carry `owners` inline, so
    that I do not need a second lookup table or a second request.
25. As a client developer, I want every item to carry its MPD `path`, `title`,
    `artist`, `album`, and `duration`, so that a queue row can render without a
    lock lookup.
26. As a client developer, I want `title`, `artist`, `album`, and `duration` to
    come only from MPD, so that the state never mixes player tags with lock
    tags.
27. As a client developer, I want missing MPD tags to be `null`, so that an
    absent value has one spelling.
28. As a client developer, I want `owners` to be the only Datamile field in an
    item, so that I know where to resolve my own data.
29. As a client developer, I want an item with no indexed owner to have
    `owners: []`, so that a file from outside the library stays visible.
30. As a client developer, I want queue positions to be 0-based like MPD, so that
    no layer converts between two position rules.
31. As a client developer, I want each queue item to carry a stable `id` and its
    current `position`, so that actions and UI can address the right row.
32. As a client developer, I want `current` to be the playing item id or `null`,
    so that I can find the current row in `items` without a second object.
33. As a client developer, I want `elapsed` to be fresh at the moment the frame
    is sent, so that a new socket or an index change does not show an old value.
34. As a client developer, I want the server to compute `elapsed` from the last
    MPD sample and a monotonic time, so that the Rust side owns the sampled
    truth.
35. As a client developer, I want the server to send no periodic tick frames,
    so that `/ws` traffic stays tied to real state changes.
36. As a client developer, I want to tick elapsed locally between frames, so
    that the progress bar moves without server work.
37. As a client developer, I want `elapsed` to stop at `duration` when duration
    is known, so that the progress bar does not pass the end.
38. As a client developer, I want pause to keep the sampled elapsed and stop to
    show zero, so that the state matches the player.
39. As a client developer, I want a new socket to get the current session and a
    fresh MPD status, so that it never waits for the next player event.
40. As a client developer, I want an index change to rebuild the owners in the
    current session frame, so that owners update without waiting for MPD.
41. As a Daemon maintainer, I want one snapshot builder for `d.mpd.state()` and
    `SESSIONS`, so that an action and a client cannot see different state.
42. As a Daemon maintainer, I want owners derived from the current **Entity
    index** at frame build time, so that no stored copy can drift.
43. As a Daemon maintainer, I want an action to change MPD only through the MPD
    actor, so that commands stay ordered and the state feed has one source.
44. As a Daemon maintainer, I want the actor to read status and queue after every
    command and subsystem event, so that the next frame matches MPD.
45. As a Daemon maintainer, I want to remove the album-owner fallback and the
    **Playable** lookup, so that owner selection moves to the client.
46. As a Daemon maintainer, I want to remove the fixed playback routes, so that
    the server has no second playback policy to keep in sync with actions.
47. As a Daemon maintainer, I want one `SESSIONS` list with one MPD session now,
    so that a second player such as mpv can join later without a new frame.
48. As a CLI user, I want a local action to have the same `d.mpd` namespace and
    configuration, so that `execute: false` runs the same action code as the
    Daemon.
49. As a web app user, I want the controls to call declared actions, so that my
    configuration decides what each button does.
50. As a web app user, I want the queue and player state from `SESSIONS`, so that
    the app no longer depends on the old MPD status shape.

## Implementation Decisions

### 1. The `d.mpd` namespace

`d.mpd` exists in the Action VM. It does not exist in **Compile** hooks or Logic
hooks. `d.mpd.state()` returns one session object. Commands return nothing on
success and raise a Lua error on failure.

When MPD is disabled, `d.mpd` calls fail with an error that names MPD as
disabled. When the connection is down, calls fail with an error that names the
operation.

### 2. The function set

The function set maps to MPD protocol primitives. `replace` and multi-path `add`
send one MPD command list. The other functions map one to one.

| Function | Effect | MPD primitive |
| --- | --- | --- |
| `d.mpd.state()` | Returns the current MPD session snapshot. | `status` and `playlistinfo` |
| `d.mpd.replace(paths, { start = 0 })` | Clears the queue, adds all paths, and starts at the 0-based position. | command list: `clear`, `addid` per path, `play <start>` |
| `d.mpd.add(paths, { at = pos })` | Adds paths at the end, or at a 0-based position. It keeps the input order. | `addid <uri> [<position>]` per path |
| `d.mpd.remove(id)` | Removes one queue item by id. | `deleteid <id>` |
| `d.mpd.move(id, position)` | Moves one queue item to a 0-based position. | `moveid <id> <position>` |
| `d.mpd.clear()` | Empties the queue. | `clear` |
| `d.mpd.shuffle()` | Shuffles the queue. | `shuffle` |
| `d.mpd.play()` | Plays the current song. It resumes a paused song and starts a stopped one. | `play` |
| `d.mpd.jump(id)` | Plays one queue item by id. | `playid <id>` |
| `d.mpd.pause()` | Pauses the player. | `pause 1` |
| `d.mpd.resume()` | Resumes a paused song. | `pause 0` |
| `d.mpd.stop()` | Stops playback. | `stop` |
| `d.mpd.next()` | Skips to the next song. | `next` |
| `d.mpd.previous()` | Goes back to the previous song. | `previous` |
| `d.mpd.seek(seconds)` | Seeks the current song to an absolute time. | `seekcur <seconds>` |
| `d.mpd.seek_by(seconds)` | Seeks the current song forward or backward. | `seekcur +<seconds>` or `seekcur -<seconds>` |
| `d.mpd.seek_id(id, seconds)` | Seeks one queue item to an absolute time. | `seekid <id> <seconds>` |
| `d.mpd.set_volume(percent)` | Sets volume from 0 to 100. | `setvol <percent>` |
| `d.mpd.set_repeat(on)` | Turns repeat on or off. | `repeat 0` or `repeat 1` |
| `d.mpd.set_random(on)` | Turns random order on or off. | `random 0` or `random 1` |
| `d.mpd.set_single(mode)` | Sets single mode to `off`, `on`, or `oneshot`. | `single 0`, `single 1`, or `single oneshot` |
| `d.mpd.set_consume(on)` | Turns consume mode on or off. | `consume 0` or `consume 1` |
| `d.mpd.set_crossfade(seconds)` | Sets the crossfade length. | `crossfade <seconds>` |
| `d.mpd.set_replay_gain(mode)` | Sets replay gain mode to `off`, `track`, `album`, or `auto`. | `replay_gain_mode <mode>` |

Queue positions are 0-based, same as MPD. Queue item ids are stable while the
item stays in the queue. When `add` has an `at` position, each path goes to the
next position so the input order stays intact.

The first set does not include MPD playlists, outputs, stickers, range delete,
or database update. Add them when an action needs them.

### 3. Absolute paths and `music_directory`

Every path passed to `d.mpd` is an absolute path from `location.path`. Rust
subtracts `mpd.music_directory` from the path before it sends the URI to MPD. On
read, Rust joins the MPD `file` URI with `music_directory` and returns the
absolute path. A path outside `music_directory` fails before the send with an
error that names the path.

When MPD is enabled, `mpd.music_directory` is required and must be an absolute
directory path. A missing or relative value fails configuration load. A remote
URL stays as MPD reports it and has no owners.

### 4. State shape

`SESSIONS` carries a list of sessions. With MPD only, the list has one session.
One session object has this shape:

```json
{
  "player": "mpd",
  "state": "play",
  "current": 7,
  "elapsed": 12.5,
  "duration": 294.0,
  "volume": 80,
  "repeat": false,
  "random": false,
  "single": "off",
  "consume": false,
  "crossfade": 0,
  "items": [
    {
      "id": 7,
      "position": 0,
      "path": "/music/SAW 85-92/01 Xtal.flac",
      "title": "Xtal",
      "artist": "Aphex Twin",
      "album": "Selected Ambient Works 85-92",
      "duration": 294.0,
      "owners": [
        {
          "media": "album",
          "id": "SAW 85-92",
          "steps": ["nodes", "track", 1]
        }
      ]
    }
  ]
}
```

The fields come from MPD only:

- `state`, `elapsed`, `duration`, `volume`, `repeat`, `random`, `single`,
  `consume`, and `crossfade` come from MPD `status`.
- `current` is the current queue item id, or `null`.
- `items` comes from MPD `playlistinfo`. Each item has its MPD id, 0-based
  position, absolute path, and MPD song tags.
- `title`, `artist`, `album`, and `duration` are MPD song tags. A missing tag is
  `null`.
- `path` is the absolute form of MPD `file`. A remote URL stays as MPD reports
  it.
- `owners` is the only Datamile field. It is the list of **Targets** whose
  `location.path` equals `path`, sorted by **Target** identity. The uniqueness
  rule from `specs/location-uniqueness` makes the **Media type** unique inside
  one owner list. An unknown path has an empty list.

`d.mpd.state()` returns one session object without the `type` and `sessions`
wrapper. The old top-level `media_type`, `media_id`, `node_index`, and
lock-metadata fallbacks leave the state.

### 5. Elapsed time

The server stores the last raw MPD sample with its monotonic sample time. When it
builds a frame or answers `d.mpd.state()`, it computes elapsed for a playing
session:

```text
elapsed = min(sample.elapsed + now - sample.sampled_at, duration)
```

It caps at `duration` only when `duration > 0`. For `pause`, it keeps the
sampled elapsed. For `stop`, it uses zero. The value is fresh at send time, even
when the frame is rebuilt for an index change or a new socket.

The server does not run a periodic broadcast timer. The client ticks locally
between frames from its own receipt time. The server owns the sampled truth. The
client owns the animation.

### 6. One state pipeline

All state changes go through one builder. It takes the last raw MPD sample and
the current **Entity index**, builds one `SESSIONS` frame, and broadcasts it.

- An MPD subsystem event or a completed `d.mpd` command produces a new raw
  sample. The builder broadcasts a new frame.
- An index change from **Reload**, **Reset**, or an **Update pass** changes the
  owners. The builder rebuilds from the last raw sample and broadcasts, so owners
  change without waiting for MPD.
- A new socket subscribes first, receives `INIT`, gets the current frame if one
  exists, and asks MPD for a refresh. The subscribe-before-refresh rule prevents
  a missed event.
- An **Action** never builds a WebSocket frame. It changes MPD through `d.mpd`.
  The MPD actor reads the new status and the builder sends the frame.

Owners are never stored in the player queue. They are derived at build time from
the current **Locks**.

### 7. Actions and the wire

`d.action(name, { label?, description?, run })` keeps its strict keys. The
client call shape is a convention, not a configuration field. The client action
name convention is future work in the client. An action that accepts file
**Node** targets reads `target.value.location.path` and passes the paths to
`d.mpd`. The action checks `location.kind == "file"` and raises an error when the
caller sends another target.

`POST /api/x` keeps the shape from `specs/api-x`:

```json
{
  "name": "play",
  "targets": [
    {
      "media": "album",
      "id": "SAW 85-92",
      "steps": ["nodes", "track", 1]
    }
  ],
  "options": [],
  "execute": true
}
```

A playback action is one normal action:

```lua
d.action("play", {
  label = "Play",
  run = function(ctx)
    local paths = {}
    for _, target in ipairs(ctx.targets) do
      local location = target.value and target.value.location
      if not location or location.kind ~= "file" then
        error("play expects file nodes")
      end
      paths[#paths + 1] = location.path
    end
    d.mpd.replace(paths, { start = 0 })
  end,
})
```

Duplicate targets keep their order, so a queue action can enqueue the same file
twice. `execute: false` still returns locks and target coordinates only. A CLI
action runs the same Lua with the same `d.mpd` namespace and configuration.

### 8. Removal and transition

The fixed playback routes leave the HTTP API: media play, media queue, current
playback, jump, next, previous, stop, clear, and toggle pause. Playback changes
go through `POST /api/x` and the configured actions.

The fixed MPD command layer leaves the MPD crate. The actor accepts the primitive
commands that `d.mpd` maps to. The old `MPD_STATUS` frame leaves `/ws` and
`SESSIONS` replaces it. The old bridge fields and the album-owner rule leave the
Daemon.

The web app calls actions through `/api/x` with file **Node** targets. It reads
`SESSIONS`, takes `media` and `id` from the inline owners, reads cover data
through `POST /api/view` with a set, a sequence, and branches, and ticks elapsed
locally between frames.
It no longer calls the fixed playback routes.

## Testing Decisions

A good test drives a real **Action** or a real Daemon and asserts what the caller
sees: the MPD command list, the `SESSIONS` frame, the action error, or the HTTP
response. It does not inspect the snapshot builder or the owner lookup map.

### Seam 1: Action VM and MPD actor

Tests run a real configuration with a real Action VM and an MPD actor connected
to a test MPD endpoint. They assert that `d.mpd` commands send the expected MPD
command lists, that absolute paths lose `music_directory` on write and gain it
on read, that a path outside `music_directory` fails before the send, that MPD
disabled fails loudly, and that `d.mpd.state()` matches the session shape.

Prior art: the existing MPD actor tests and the Lua action tests.

### Seam 2: Daemon HTTP and WebSocket

`TestServer` and `TestSocket` tests cover a `play` action called through
`POST /api/x` with file **Node** targets. They assert the MPD command list, the
`SESSIONS` frame with MPD fields and inline owners, a duplicate file **Node**
target reaching the action twice in order, an owner update after a **Reload** or
**Reset** without an MPD event, a new socket receiving the current session after
the refresh, and the old playback routes no longer answering.

Prior art: the existing `TestServer` and `TestSocket` tests, including the
subscribe-before-refresh test.

### Seam 3: CLI action

A CLI action run with `execute: false` uses the same action code and the same
`d.mpd` namespace. The test asserts the resulting MPD command, not the internal
bridge.

Prior art: the existing `x_cli` end-to-end tests.

### Seam 4: Web app

The web app tests assert that playback controls call declared actions through
`/api/x`, that the player store consumes `SESSIONS`, and that elapsed ticks
locally between frames without the old status frame.

Prior art: the existing web app API tests and player tests.

## Out of Scope

- An mpv backend. The `SESSIONS` list allows a second player later, but this
  spec implements MPD only.
- MPD playlists, outputs, stickers, range delete, and database update.
- A server timer that broadcasts elapsed time every second.
- Server-side owner selection when owners from several **Media types** match one
  path.
- Enforcing the client target shape in configuration.
- The client action name convention and the client binding of controls to
  action names. That is future work in the client.
- Changing the **Target** shape, the **Action** contract, the locator rules, or
  the Logic model.
- Portable locks whose paths are relative to a media root.
- A visual redesign of the web app beyond moving playback calls and state
  consumption.

## Further Notes

The owner list and the uniqueness invariant come from
`specs/location-uniqueness`. The **Target** shape comes from `specs/api-x`,
which owns the action target. The **Action** request and context come from the
same spec. A **View** result from `specs/api-view` chains into the same
`POST /api/x` call, so the client needs no playback-specific view.

The word "session" in this spec means one player state with its queue. The word
"item" means one entry in that queue. An "owner" is a **Target** whose
`location.path` equals the item path.
