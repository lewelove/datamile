# Playback and MPD

Owns: d.mpd, music_directory, session state, elapsed time, the state pipeline, and playback Actions.
Code homes: crates/datamile-mpd, crates/datamile-domain, crates/datamile-server

Playback changes are configuration Actions. They call the `d.mpd` primitives to read and change an MPD session. One live state pipeline builds the session state returned by `GET /api/sessions` and `d.mpd.state()` from the same raw MPD sample and the current Entity index.

## `d.mpd` namespace

`d.mpd` exists in the Action VM only.

- `d.mpd.state()` returns the current session object.
- Every other function returns nothing on success and raises a Lua error on
  failure.
- When MPD is disabled, every `d.mpd` call fails with an error that names MPD as disabled.
- When the MPD connection is down, a call fails with an error that names the operation.

### Function set

The function set maps to MPD protocol primitives. `replace` and multi-path `add` send one MPD command list. `state()` reads the sampled state. `seek_by` picks one signed `seekcur` form. Every other function maps to one MPD command.

| Function | Effect | MPD primitive |
| --- | --- | --- |
| `d.mpd.state()` | Returns the current session object | `status` and `playlistinfo` |
| `d.mpd.replace(paths, { start = 0 })` | Clears the queue, adds all paths, starts at the 0-based `start` position | `clear`, `addid` per path, `play <start>` |
| `d.mpd.add(paths, { at = pos })` | Appends paths or inserts at the 0-based position, keeping input order | `addid <uri> [<position>]` per path |
| `d.mpd.remove(id)` | Removes one queue item by id | `deleteid <id>` |
| `d.mpd.move(id, position)` | Moves one queue item to the 0-based position | `moveid <id> <position>` |
| `d.mpd.clear()` | Empties the queue | `clear` |
| `d.mpd.shuffle()` | Shuffles the queue | `shuffle` |
| `d.mpd.play()` | Plays the current item or resumes | `play` |
| `d.mpd.jump(id)` | Plays one queue item by id | `playid <id>` |
| `d.mpd.pause()` | Pauses the player | `pause 1` |
| `d.mpd.resume()` | Resumes a paused item | `pause 0` |
| `d.mpd.stop()` | Stops playback | `stop` |
| `d.mpd.next()` | Skips to the next item | `next` |
| `d.mpd.previous()` | Goes to the previous item | `previous` |
| `d.mpd.seek(seconds)` | Seeks the current item to an absolute time | `seekcur <seconds>` |
| `d.mpd.seek_by(seconds)` | Seeks the current item forward or backward | `seekcur +<seconds>` or `seekcur -<seconds>` |
| `d.mpd.seek_id(id, seconds)` | Seeks one queue item to an absolute time | `seekid <id> <seconds>` |
| `d.mpd.set_volume(percent)` | Sets volume 0 to 100 | `setvol <percent>` |
| `d.mpd.set_repeat(on)` | Turns repeat on or off | `repeat 0` or `repeat 1` |
| `d.mpd.set_random(on)` | Turns random order on or off | `random 0` or `random 1` |
| `d.mpd.set_single(mode)` | Sets single mode `off`, `on`, or `oneshot` | `single 0`, `single 1`, or `single oneshot` |
| `d.mpd.set_consume(on)` | Turns consume mode on or off | `consume 0` or `consume 1` |
| `d.mpd.set_crossfade(seconds)` | Sets crossfade length | `crossfade <seconds>` |
| `d.mpd.set_replay_gain(mode)` | Sets replay gain `off`, `track`, `album`, or `auto` | `replay_gain_mode <mode>` |

Queue positions are 0-based, like MPD. Queue item ids are stable while the item remains in the queue. When `add` has an `at` position, each path goes to the next position so input order is preserved. The function set is the table above. Add functions when an action needs them.

## Paths and `music_directory`

Every path passed to `d.mpd` is an absolute path from `location.path`. Rust subtracts the configured `mpd.music_directory` before sending an MPD URI. On read, Rust joins an MPD `file` URI with `mpd.music_directory` and returns the absolute path.

- `mpd.music_directory` is required when MPD is enabled and must be an absolute directory path. Missing or relative values fail configuration load.
- A path outside `music_directory` fails before send with an error naming the path.
- A remote URL stays as MPD reports it and resolves to an empty owner list.
- The server translates between absolute paths and MPD URIs. Clients use absolute paths from `location.path`.

## Session state

`GET /api/sessions` returns:

```json
{
  "sessions": [ ... ]
}
```

With MPD only, `sessions` has one session. The playback update frame is a
push-only notification:

```json
{ "type": "SESSIONS_UPDATE", "revision": 43 }
```

A client that receives `SESSIONS_UPDATE` calls `GET /api/sessions`. One session
object:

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

- `player` is `"mpd"`.
- `state` is `play`, `pause`, or `stop`.
- `current` is the current queue item id, or `null`.
- `elapsed` and `duration` are seconds. A missing value is `0.0`.
- `volume`, `repeat`, `random`, `single`, `consume`, and `crossfade` come from MPD `status`.
- `items` comes from MPD `playlistinfo`. Each item has its MPD `id`, 0-based `position`, absolute `path`, MPD song tags `title`, `artist`, `album`, `duration`, and `owners`.
- `title`, `artist`, `album`, and `duration` come from MPD song tags. A missing tag is `null`. Entity tags come from the Lock through Views and Actions.
- `path` is the absolute form of MPD `file`. A remote URL stays as MPD reports it.
- `owners` is the Datamile field on an item. It is the list of Targets whose `location.path` equals `path`, sorted by Target identity. The owner uniqueness rule in `model/locations.md` makes Media type unique inside an owner list. An unindexed path has `owners: []`.
- A client joins a queue item or the current item to Entity Lock data by its `owners` `(media, id)` pair. Entity tags, objects, images, and nodes come from a View. The MPD song tags stay as the fallback when there is no owner or no tree.
- `d.mpd.state()` returns one session object.

## Elapsed time

The server stores the last raw MPD sample with its monotonic sample time. When
it answers `GET /api/sessions` or `d.mpd.state()`, it computes elapsed for a
playing session:

```
elapsed = min(sample.elapsed + now - sample.sampled_at, duration)
```

It caps at `duration` only when `duration > 0`. For `pause`, it keeps the sampled elapsed. For `stop`, it uses zero. The value is fresh at read time, including after an index change.

Elapsed time is computed at read time. A client ticks elapsed locally between frames from its receipt time. The server owns the sampled truth; the client owns the animation between samples.

## One state pipeline

All playback state changes go through one builder. It takes the last raw MPD sample and the current Entity index and builds the session state.

- An MPD subsystem event or a completed `d.mpd` command produces a new raw sample. The builder sends `SESSIONS_UPDATE`.
- An index change from Reload, Reset, or an Update pass changes owner results. The builder rebuilds from the last raw sample and sends `SESSIONS_UPDATE`, so owners update without waiting for MPD.
- A new socket subscribes first, receives `INIT`, and asks MPD for a refresh. The client calls `GET /api/sessions` after `INIT`. Subscribing before the refresh prevents a missed state. A completed refresh sends `SESSIONS_UPDATE`.
- An Action changes MPD through `d.mpd`. The MPD actor reads the new status and the builder sends `SESSIONS_UPDATE`.
- The builder derives owners at build time from the current Entity index.

## Playback Actions and wire

Playback changes are ordinary Actions under `config/actions.md`. `POST /api/x` is the one action call shape. The client call shape is a client convention.

- A playback Action receives file Node Targets. Each target's `value` has a `location`; the action checks `location.kind == "file"` and raises an error for any other value.
- The action reads `target.value.location.path` and passes the paths to `d.mpd.replace`, `d.mpd.add`, or another command.
- Duplicate targets keep their order, so a queue action can enqueue the same file twice.
- `execute: false` returns Locks and target coordinates. A CLI action runs the same Lua with the same `d.mpd` namespace and configuration.

Example playback action:

```lua
datamile.action("play", {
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

## Playback reads and wire

Playback changes use configuration Actions under `config/actions.md` through `POST /api/x`. Playback state is read through `GET /api/sessions`.

The socket carries the push-only `SESSIONS_UPDATE` frame. Clients read playback state from `GET /api/sessions`. The actor accepts the primitives that `d.mpd` maps to, and clients pick an owner by Media type.

## Boundaries

- MPD is the player in this model. The `sessions` list carries one entry per player.
- The client ranks owners. The server returns every owner for a path. The web
  client builds its `"queue"` View from album owner ids as defined in
  `clients/web-app/view.md`.
- The playback Action checks its own target shapes and fails loudly.
- A client records the queue source when it issues the queue action. Path owners map playing files to work owners.
- Locations use absolute paths (`model/locations.md`).
