# Playback and MPD

Owns: d.mpd, music_directory, the session object, elapsed time, the state pipeline, and playback Actions.
Code homes: crates/datamile-mpd, crates/datamile-domain, crates/datamile-server

Playback changes are configuration Actions. They call the `d.mpd` primitives to
read and change an MPD session. One state pipeline builds one session object
from the active MPD service view and the current Entity index. The socket
carries that object in its session frames. There is no playback read route.

## `d.mpd` namespace

`d.mpd` exists in every Action VM and in the `eval` VM
(`clients/cli.md`).

- `d.mpd.session()` returns the current session object, including the
  `disabled` and `unavailable` lifecycle states. It reads the service state
  and uses no MPD connection.
- Every other function returns nothing on success and raises a Lua error on
  failure.
- Every call other than `session` goes to the active MPD service. The
  service owns every call failure. When the service cannot take the call, the
  Lua error names the function and the cause, such as
  `d.mpd.play: MPD is disabled` or `d.mpd.play: MPD connection is down`. An
  Action uses `pcall` or checks `session.state` when it wants its own handler.

Every `d.mpd` command in any VM goes through one host seam in
`crates/datamile-domain`: trait `MpdHost` with
`session(&self) -> Result<SessionObject, String>` and
`call(&self, call: MpdCall) -> Result<(), String>`. `MpdCall` carries the
named fields of one `mpd_command` request (`wire/control.md`).
`install_mpd_host(lua, host)` in `crates/datamile-domain` binds one
`Arc<dyn MpdHost>` to the VM's `d.mpd` table for one Action or `eval` run.
The Lua layer checks argument types and ranges first. The daemon service
checks enabled and connection state, translates absolute paths with the
committed `music_directory`, then executes the command. The daemon host runs
a call in process; the CLI host sends it as one `mpd_command` request and maps
the returned cause to the Lua error. `d.mpd.session()` returns the session
object built in the daemon.

### Argument types

The function set maps one `d.mpd` call to `mpd_client 1.4.1` types and
commands. Lua values convert directly:

| Lua value | `mpd_client` type | Rule |
| --- | --- | --- |
| `id` | `SongId(u64)` | Integer `0..=2^53-1` |
| `position`, `start`, `at` | `SongPosition(usize)` | Integer `0..=2^53-1`, 0-based |
| `seconds` | `Duration` | Finite number; `0` or more except `seek_by`, which accepts a negative value for backward. |
| `percent` | `u8` | Integer `0..=100` |
| `single` mode | `SingleMode` | `"disabled"`, `"enabled"`, or `"oneshot"` |
| `replay_gain` mode | `ReplayGainMode` | `"off"`, `"track"`, `"album"`, or `"auto"` |

A wrong type or out-of-range value raises a Lua error that names the function
and the argument.

### Function set

| Function | `mpd_client` command | Effect |
| --- | --- | --- |
| `d.mpd.session()` | none | Returns the current session object. Reads no MPD connection. |
| `d.mpd.replace(paths, { start = 0 })` | One command list: `ClearQueue`, `Add::uri(uri)` per path, `Play::song(Song::Position(pos))` | Clears the queue, adds all paths, starts at the 0-based `start` position. |
| `d.mpd.add(paths, { at })` | `Add::uri(uri).at(SongPosition(at + i))` per path when `at` is present, else `Add::uri(uri)` per path | Appends paths, or inserts them at the 0-based position `at`, keeping input order. |
| `d.mpd.remove(id)` | `Delete::id(SongId)` | Removes one queue item by id. |
| `d.mpd.move(id, position)` | `Move::id(SongId).to_position(SongPosition)` | Moves one queue item to the 0-based position. |
| `d.mpd.clear()` | `ClearQueue` | Empties the queue. |
| `d.mpd.shuffle()` | `Shuffle::queue()` | Shuffles the whole queue. |
| `d.mpd.play()` | `Play::current()` | Plays or resumes the current item. |
| `d.mpd.jump(id)` | `Play::song(Song::Id(SongId))` | Plays one queue item by id. |
| `d.mpd.pause()` | `SetPause(true)` | Pauses the player. |
| `d.mpd.resume()` | `SetPause(false)` | Resumes a paused item. |
| `d.mpd.stop()` | `Stop` | Stops playback. |
| `d.mpd.next()` | `Next` | Skips to the next item. |
| `d.mpd.previous()` | `Previous` | Goes to the previous item. |
| `d.mpd.seek(seconds)` | `Seek(SeekMode::Absolute(Duration))` | Seeks the current item to an absolute time. |
| `d.mpd.seek_by(seconds)` | `Seek(SeekMode::Forward(Duration))` or `SeekMode::Backward(Duration)` | Seeks forward for zero or a positive value, backward for a negative value. |
| `d.mpd.seek_id(id, seconds)` | `SeekTo(Song::Id(SongId), Duration)` | Seeks one queue item to an absolute time. |
| `d.mpd.set_volume(percent)` | `SetVolume(u8)` | Sets volume 0 to 100. |
| `d.mpd.set_repeat(on)` | `SetRepeat(bool)` | Turns repeat on or off. |
| `d.mpd.set_random(on)` | `SetRandom(bool)` | Turns random order on or off. |
| `d.mpd.set_single(mode)` | `SetSingle(SingleMode)` | Sets single mode. |
| `d.mpd.set_consume(on)` | `SetConsume(bool)` | Turns consume mode on or off. |
| `d.mpd.set_crossfade(seconds)` | `Crossfade(Duration)` | Sets crossfade length. |
| `d.mpd.set_replay_gain(mode)` | `SetReplayGainMode(ReplayGainMode)` | Sets replay gain. |

Rules:

- Queue positions are 0-based. Queue item ids are `SongId`s and stay stable
  while the item remains in the queue.
- `add` with `at` puts the `i`th path at position `at + i` inside one command
  list, so input order holds. An `at` past the queue length appends. Without
  `at`, the paths append in order.
- `replace` sends one command list, so the clear, the adds, and the start apply
  as one MPD unit. After the service readiness check, an empty `paths` list
  still clears the queue and plays `start`.
- After the service readiness check, `add` with an empty `paths` list sends no
  MPD command and succeeds.
- `seek_by` uses `Forward` for `seconds >= 0`, including `0` and `-0.0`, and
  `Backward` for `seconds < 0`.
- `session()` returns the same object as the full `SESSIONS` frame `mpd`
  field when the build succeeds, built at call time from the committed service
  view and current Entity index. Its `state` is `disabled` when MPD is off,
  `unavailable` when MPD is on with no sample, and a player state when a
  sample exists. A failed build raises the build error; the frame uses the
  `unavailable` object (`One state pipeline`).

## Paths and `music_directory`

`mpd.music_directory` is required when MPD is enabled, must be an absolute
directory path, and is canonicalized at configuration load. A missing,
relative, or unresolvable value fails configuration load naming
`mpd.music_directory` and the path.

Every path passed to `d.mpd` is an absolute path from `location.path`. The Lua
layer checks argument types and ranges. The daemon translation step runs
these checks in order:

1. A path that is not absolute fails naming the path.
2. Apply `normalize_path` from `library/storage.md`.
3. The normalized path must equal the canonical base or start with the base
   followed by a path separator. Otherwise it fails naming the path and
   `mpd.music_directory`.
4. Subtract the base and send the MPD URI. Symlinks are not resolved by this
   check.

- A remote URL is an MPD `file` value with a non-empty scheme of ASCII letters,
  digits, `+`, `-`, or `.` immediately before the first `://`. It stays as MPD
  reports it and resolves to an empty owner list.
- Clients use absolute paths from `location.path`; MPD URI translation stays
  inside the daemon.
- On read, the daemon applies the remote URL rule first. For a local `file`
  value, it joins the value with the canonical `mpd.music_directory` and
  applies `normalize_path` from `library/storage.md`; an absolute value
  replaces the base at the join. When the normalized path is outside the
  base, the item skips canonicalization; the item `path` is that normalized
  absolute path and `owners` is `[]`. When the normalized path is inside the
  base, the session builder canonicalizes it. When canonicalization succeeds,
  the item `path` is the canonical absolute path. When that canonical path is
  inside the base, the item gets the derived owner lookup entry for that path;
  when it is outside the base, `owners` is `[]`. When canonicalization fails,
  the item `path` is the normalized absolute path and `owners` is `[]`.

## Session object

A session object, written `SessionObject` in Rust code, always exists. One
session object is the `mpd` field of a full `SESSIONS` frame and the value of
`d.mpd.session()`. Its `state` tag selects the shape. The lifecycle states
carry only `state`:

```json
{ "state": "disabled" }
```

```json
{ "state": "unavailable" }
```

The connected player states `"playing"`, `"paused"`, and `"stopped"` carry the
complete object:

```json
{
  "state": "playing",
  "volume": 80,
  "repeat": false,
  "random": false,
  "single": "disabled",
  "consume": false,
  "crossfade": 0.0,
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
| `state` | `"disabled"`, `"unavailable"`, `"playing"`, `"paused"`, `"stopped"` | Lifecycle state or MPD player state. |
| `volume` | integer 0..100 | MPD volume. Present in player states. |
| `repeat`, `random`, `consume` | boolean | MPD flags. Present in player states. |
| `single` | `"disabled"`, `"enabled"`, `"oneshot"` | MPD single mode. Present in player states. |
| `crossfade` | seconds number | MPD crossfade length. Present in player states. |
| `elapsed` | seconds number | Computed when the object is built. See "Elapsed time". Present in player states. |
| `duration` | seconds number or `null` | `null` when MPD reports no total. Present in player states. |
| `current` | object or `null` | `{ "position": <SongPosition>, "id": <SongId> }`, or `null` when there is no current item. Present in player states. |
| `items` | array | Queue items in queue order. Present in player states. |

`current.position` and `current.id` name the item in `items` at that position
with that id. It is the direct projection of `Status.current_song`; no item is
copied.

An item:

| Field | Type | Rule |
| --- | --- | --- |
| `id` | integer | MPD `SongId`. Stable while the item stays in the queue. |
| `position` | integer | 0-based queue position. |
| `path` | string | Canonical absolute path when canonicalization succeeds, the normalized absolute path when the input is outside the base or canonicalization fails, or a remote URL. |
| `duration` | seconds number or `null` | `null` when MPD reports no song duration. |
| `tags` | object | MPD song tags: tag name to a list of string values. |
| `owners` | array | Derived owner targets for a canonical local `path` inside `mpd.music_directory`; otherwise `[]`. |

Owner rules:

- For a local item, the item `path` and owner lookup key follow the read rule
  in "Paths and `music_directory`".
- `owners` is the derived canonical owner lookup entry for `path` when
  canonicalization succeeded and the canonical path is inside
  `mpd.music_directory`, sorted by Target identity. The owner uniqueness rule
  makes the Media type unique inside one owner list.
- An outside-base path, a failed canonicalization, an unindexed path, and a
  remote URL have `owners: []`.
- A client joins a queue item or the current item to Entity data by its
  `owners` `(media, id)` pair. The Entity tags, info, objects, images, and
  nodes come from a View. Raw item `tags` stay on the session object and are
  not Entity display data.

The object is a direct projection of `mpd_client`'s `Status` and `Queue`
types; `playback/mpd.md` owns the source table.

### Lifecycle states

A session object always exists. `disabled` means `mpd.enabled` is false.
`unavailable` means MPD is enabled and the active run has no sample yet, the
connection is down and retrying, or a session build fails. Both lifecycle
states carry only `state`.

The session object leaves `disabled` or `unavailable` when the active run has
a sample and the build succeeds. It enters `unavailable` when the connection
drops, an address change clears the sample, or a session build fails, and
enters `disabled` when MPD is disabled. A frame always carries this object in
its `mpd` field.

## Elapsed time

The server stores the last raw MPD sample with its monotonic sample time. It
computes `elapsed` when it builds a session object:

- `state == "playing"`: sampled elapsed (or `0.0` when MPD reports none), plus
  the time since the sample. Cap at `duration` when `duration` is a number
  greater than `0`.
- `state == "paused"`: the sampled elapsed.
- `state == "stopped"`: `0.0`.

`elapsed` is seconds as a number. It is fresh when the server builds the
frame and when an Action calls `d.mpd.session()`.

A client ticks `elapsed` locally between session frames while `state` is
`"playing"`, capped at `duration`. When a session frame carries `elapsed`, the
client resets its local base to that value. When a `SESSIONS_DELTA` omits
`elapsed`, the client keeps its local elapsed base. The server sends no timer
frames.

## One state pipeline

All playback state goes through one builder, `build_session`, in
`crates/datamile-domain`. Its view is `SessionView`:

```rust
pub enum SessionView {
    Off,
    On { base: PathBuf, sample: Option<MpdSample> },
}

pub fn build_session(
    view: &SessionView,
    owners: &HashMap<PathBuf, Vec<OwnerTarget>>,
    now: Instant,
) -> Result<SessionObject>
```

- `Off` builds the `disabled` session object.
- `On` with no sample builds the `unavailable` session object.
- `On` with a sample builds the player projection from that sample and the
  current Entity owner lookup at `now`.
- A local path that is not valid UTF-8 fails the build with an error naming
  the path. `d.mpd.session()` raises that error; the daemon session frame
  builder logs it and uses the `unavailable` session object.

The builder takes one `SessionView`, the current Entity owner lookup, and the
build time. The daemon projects its committed service view into
`SessionView`: `Off` when MPD is disabled, and `On` with the service
translation base and active sample when MPD is enabled. One build uses one
view, so a base change and a sample cannot mix inside one object.

- A new active sample publishes one session frame.
- Connection loss clears the active sample. The session state becomes
  `unavailable`, and the publish carries a full `SESSIONS` frame with
  `{"state": "unavailable"}`.
- The first sample after a reconnect publishes a full `SESSIONS` frame.
- A session change publishes one session frame. A session change is a new
  sample, a lifecycle state change, or a reload or index publish rebuild that
  differs from the last published session outside elapsed. A publish with no
  session change sends no session frame.
- A `SESSIONS_DELTA` applies only between two player states. A change between
  a lifecycle state and a player state uses a full `SESSIONS` frame.
- A reload rebuilds the session from the active sample, the translation base
  of the committed configuration, and the current Entity owners. A
  `music_directory` change keeps the sample and updates only that base. Entity
  records and Locks do not change.
- An Entity index publish rebuilds the session through `build_session` with
  the current Entity owners. The same sample supplies the other item fields.
  An unindexed path keeps `owners: []`. The session item and its queue row
  stay present, and the builder never invents an owner or a fake player state.
- A new socket gets `INIT` then one full `SESSIONS` frame built from the current
  state, both at the current revision. A connect requests no MPD sample. The
  active run keeps the current sample.
- A failed `d.mpd` call raises an error and publishes nothing.
- One publish carries at most one session frame. `wire/ws.md` owns the frame
  envelope, `base`, merge rules, revision, and order.

## Playback Actions

Playback changes are ordinary Actions (`config/actions.md`). `POST /api/x` is
the one call shape; there is no fixed playback route.

- A queue-changing Action reads the target Locks and values, collects the
  file `location.path` values it wants to queue, and passes those paths to
  `d.mpd`. Path translation stays in the server. A target shape that the
  Action does not accept fails the Action.
- An Action that does not change the queue receives no targets. It works
  against `d.mpd.session()`; `jump` takes the queue item id in an option.
- The web app sends whole album Targets to album and disc Actions and one
  clicked track Target to track Actions. `clients/web-app/view.md` owns the
  control names, target shapes, and option values.
- Targets keep written order and duplicates. The same file may enter the queue
  twice.
- A CLI Action resolves targets and calls `d.mpd` through its control session.
  It runs the same Lua with the same `d.mpd` namespace and committed
  configuration (`wire/control.md`, `clients/cli.md`).

Example Actions:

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

The web app's fixed control names, target payloads, and option values are in
`clients/web-app/view.md`.

## Boundaries

- `playback/mpd.md` owns the MPD connection, the observed subsystems, the raw
  sample, and the direct projection table from `mpd_client` types.
- `wire/ws.md` owns the session frames, `base`, merge rules, revision, and frame
  order.
- `wire/http.md` owns the HTTP route table. It has no playback read route.
- `config/config.md` owns the `mpd` configuration keys and defaults.
- `config/actions.md` owns Action declaration, `/api/x`, targets, and options.
- `engine/update.md` owns the Update pass publish.
- `model/locations.md` owns owner uniqueness and owner sorting.
- `clients/web-app/view.md` owns the web app control names, target building,
  and queue View updates.
- `wire/control.md` owns the control session and its `mpd_session` and
  `mpd_command` requests.
- `clients/cli.md` owns `eval` and the CLI Action caller.
