# `d.mpd`

`d.mpd` reads and changes the MPD playback session from an Action or `eval`
call. The table exists in every Action and `eval` VM during one call.

- `d.mpd.session()` returns the current tagged session object, including the
  `disabled` and `unavailable` lifecycle states. It reads the current service
  view.
- Every other function returns nothing on success and raises a Lua error on
  failure.
- Every call other than `session()` goes to the active MPD service. The service
  owns the error. A disabled service raises `MPD is disabled`; an enabled
  service before its first sample raises `MPD connection is down`. The error
  names the function, for example `d.mpd.play: MPD is disabled`.
- An Action uses `pcall` or reads `d.mpd.session().state` when it wants its own
  handler.

The web playback API uses the session object and these functions. See
[../web/playback.md](../web/playback.md).

## Argument types

The Lua values convert directly to `mpd_client 1.4.1` types.

| Lua value | `mpd_client` type | Rule |
| --- | --- | --- |
| `id` | `SongId(u64)` | Integer `0..=2^53-1` |
| `position`, `start`, `at` | `SongPosition(usize)` | Integer `0..=2^53-1`, 0-based |
| `seconds` | `Duration` | Finite number, `0` or more |
| `percent` | `u8` | Integer `0..=100` |
| `single` mode | `SingleMode` | `"disabled"`, `"enabled"`, or `"oneshot"` |
| `replay_gain` mode | `ReplayGainMode` | `"off"`, `"track"`, `"album"`, or `"auto"` |

A wrong type or an out-of-range value raises a Lua error that names the function
and the argument.

## Functions

| Function | Effect |
| --- | --- |
| `d.mpd.session()` | Return the current session object. |
| `d.mpd.replace(paths, { start = 0 })` | Clear the queue, add all paths, and start at the 0-based `start` position in one command list. |
| `d.mpd.add(paths, { at })` | Append paths, or insert them at the 0-based position `at`. The `i`th path goes to `at + i`. |
| `d.mpd.remove(id)` | Remove one queue item by id. |
| `d.mpd.move(id, position)` | Move one queue item to the 0-based position. |
| `d.mpd.clear()` | Empty the queue. |
| `d.mpd.shuffle()` | Shuffle the whole queue. |
| `d.mpd.play()` | Play or resume the current item. |
| `d.mpd.jump(id)` | Play one queue item by id. |
| `d.mpd.pause()` | Pause the player. |
| `d.mpd.resume()` | Resume a paused item. |
| `d.mpd.stop()` | Stop playback. |
| `d.mpd.next()` | Skip to the next item. |
| `d.mpd.previous()` | Go to the previous item. |
| `d.mpd.seek(seconds)` | Seek the current item to an absolute time. |
| `d.mpd.seek_by(seconds)` | Seek forward for a positive value and backward for a negative value. |
| `d.mpd.seek_id(id, seconds)` | Seek one queue item to an absolute time. |
| `d.mpd.set_volume(percent)` | Set volume from 0 to 100. |
| `d.mpd.set_repeat(on)` | Turn repeat on or off. |
| `d.mpd.set_random(on)` | Turn random order on or off. |
| `d.mpd.set_single(mode)` | Set the single mode. |
| `d.mpd.set_consume(on)` | Turn consume mode on or off. |
| `d.mpd.set_crossfade(seconds)` | Set the crossfade length. |
| `d.mpd.set_replay_gain(mode)` | Set the replay gain mode. |

Queue positions are 0-based. Queue item ids are `SongId` values and stay stable
while the item stays in the queue.

`add` puts the `i`th path at `at + i` inside one command list, so input order
holds. An `at` past the queue length appends. Without `at`, the paths append in
order.

## Paths and `mpd.music_directory`

Every path passed to `d.mpd` is an absolute path from `location.path`. Rust
subtracts the configured `mpd.music_directory` before it sends an MPD URI. On
read, Rust joins an MPD `file` URI with `mpd.music_directory` and returns the
absolute path.

- `mpd.music_directory` is required and must be absolute when MPD is enabled.
  A missing or relative value fails the configuration load.
- A path outside `music_directory` fails before send with an error that names
  the path.
- A remote URL stays as MPD reports it and has an empty owner list.

## Session object

`d.mpd.session()` returns the same object as the `mpd` field of a full
`SESSIONS` frame. The object is always present. Its `state` is `disabled`,
`unavailable`, or a player state. The lifecycle states carry only `state`. The
player states carry the full fields below.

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
or `null`, full MPD `tags` map, and `owners`. The `owners` list holds every
Target whose `location.path` equals the item path, sorted by Target identity. An
unindexed path and a remote URL have an empty `owners` list.

`elapsed` follows three rules:

- `playing`: sampled elapsed plus the time since the sample, capped at a
  positive `duration`.
- `paused`: the sampled elapsed.
- `stopped`: `0.0`.

## Example Actions

```lua
local function album_paths(album, disc)
    local paths = {}
    for _, track in ipairs(album.nodes.track) do
        if disc == nil or tonumber(track.info.discnumber or 1) == disc then
            paths[#paths + 1] = track.location.path
        end
    end
    return paths
end

local function paths_for(targets, disc)
    local paths = {}
    for _, target in ipairs(targets) do
        for _, path in ipairs(album_paths(target.lock[target.media], disc)) do
            paths[#paths + 1] = path
        end
    end
    return paths
end

datamile.action("play_album", {
    run = function(ctx)
        d.mpd.replace(paths_for(ctx.targets, nil), { start = 0 })
    end,
})

datamile.action("queue_album", {
    run = function(ctx)
        d.mpd.add(paths_for(ctx.targets, nil))
    end,
})

datamile.action("play_disc", {
    run = function(ctx)
        local disc = tonumber(ctx.options[1])
        d.mpd.replace(paths_for(ctx.targets, disc), { start = 0 })
    end,
})

datamile.action("queue_disc", {
    run = function(ctx)
        local disc = tonumber(ctx.options[1])
        d.mpd.add(paths_for(ctx.targets, disc))
    end,
})

datamile.action("play_track", {
    run = function(ctx)
        for _, target in ipairs(ctx.targets) do
            local track = target.value
            local disc = tonumber(track.info.discnumber or 1)
            local start = tonumber(track.info.tracknumber) - 1
            local album = target.lock[target.media]
            d.mpd.replace(album_paths(album, disc), { start = start })
        end
    end,
})

datamile.action("queue_track", {
    run = function(ctx)
        local paths = {}
        for _, target in ipairs(ctx.targets) do
            paths[#paths + 1] = target.value.location.path
        end
        d.mpd.add(paths)
    end,
})

datamile.action("toggle_pause", {
    run = function(ctx)
        local state = d.mpd.session().state
        if state == "playing" then
            d.mpd.pause()
        elseif state == "paused" then
            d.mpd.resume()
        else
            d.mpd.play()
        end
    end,
})

datamile.action("jump", {
    run = function(ctx)
        local id = tonumber(ctx.options[1])
        if not id then error("jump expects a queue item id") end
        d.mpd.jump(id)
    end,
})
```
