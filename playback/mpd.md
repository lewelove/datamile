# MPD connection

Owns: the MPD connection actor, reconnect rules, observed subsystems, the raw sample from `mpd_client 1.4.1`, and the projection table from `mpd_client` types to the session object.
Code homes: crates/datamile-mpd, crates/datamile-server

A daemon uses one MPD connection. One actor task owns that connection and
publishes raw samples. The session object built from a sample is defined in
`playback/playback.md`.

## Configuration

`d.config` declares MPD keys under `mpd`; keys, defaults, and the
`MPD_HOST` / `MPD_PORT` overrides are in `config/config.md`.
`mpd.music_directory` is required and absolute when MPD is enabled; the path
translation rule is in `playback/playback.md`.

## Actor

The actor starts with the server when `mpd.enabled` is true. When it is false,
no actor runs and every MPD call fails with the disabled error.

- The command channel holds 32 pending `d.mpd` calls. A sender waits for
  capacity and does not fail when the actor is gone.
- The sample broadcast holds 64 samples. Sending never blocks; with no receiver
  the sample is dropped.
- The actor connects to `host:port` through `mpd_client::Client::connect` and
  sets the binary limit with `SetBinaryLimit(131072)`.
- On connect it takes and publishes one sample.
- Connection loss logs and reconnects after two seconds. A failed connect or
  handshake also retries after two seconds. A shutdown signal ends the wait and
  the actor.
- The actor subscribes to `ConnectionEvents`. A `SubsystemChange` on `Player`,
  `Queue`, or `Options` takes and publishes a sample. Other subsystems are
  ignored. `ConnectionClosed` ends the connection.
- A queued `d.mpd` call runs the matching `mpd_client` command; the command
  table is in `playback/playback.md`. On success the actor takes and publishes
  one sample. On failure the call raises a Lua error, logs it, and takes no
  sample.
- One actor serializes MPD commands: two Actions never send overlapping MPD
  commands.

## Raw sample

One sample is one `client.command_list((Status, Queue))` response:
`(Status, Vec<SongInQueue>)`, plus the monotonic time the response arrived.

- No `CurrentSong` command is sent. `Status.current_song` is
  `Option<(SongPosition, SongId)>` and names the current queue item.
- `SongInQueue.song.url` is the MPD `file` value. The projection translates it
  to an absolute path as defined in `playback/playback.md`.
- The sample is immutable. A new sample replaces it.

## Projection to the session object

`Status` and `Queue` project directly. Field names are the crate names
lowercased and enum values are the crate variant names lowercased.

| Session field | From `mpd_client 1.4.1` |
| --- | --- |
| `state` | `Status.state: PlayState`: `Playing` to `"playing"`, `Paused` to `"paused"`, `Stopped` to `"stopped"` |
| `volume` | `Status.volume: u8` |
| `repeat`, `random`, `consume` | `Status.repeat`, `Status.random`, `Status.consume`: `bool` |
| `single` | `Status.single: SingleMode`: `Enabled` to `"enabled"`, `Disabled` to `"disabled"`, `Oneshot` to `"oneshot"` |
| `crossfade` | `Status.crossfade: Duration`: seconds |
| `elapsed` | `Status.elapsed: Option<Duration>` and the sample time; see "Elapsed time" |
| `duration` | `Status.duration: Option<Duration>`: seconds or `null` |
| `current` | `Status.current_song: Option<(SongPosition, SongId)>`: `{ "position", "id" }` or `null` |
| `items` | `Queue: Vec<SongInQueue>`, in queue order |

Each item projects `SongInQueue`:

| Item field | From `mpd_client 1.4.1` |
| --- | --- |
| `id` | `SongInQueue.id: SongId(u64)` |
| `position` | `SongInQueue.position: SongPosition(usize)` |
| `path` | `SongInQueue.song.url: String`, translated |
| `duration` | `SongInQueue.song.duration: Option<Duration>`: seconds or `null` |
| `tags` | `SongInQueue.song.tags: HashMap<Tag, Vec<String>>`: tag name to string list |
| `owners` | Entity index lookup of `path`; see `model/locations.md` |

Tag names are MPD protocol names, such as `Title`, `Artist`, `Album`, `Disc`,
and `Track`. A tag unknown to `mpd_client` stays under its raw name. The
`mpd_client` helpers `title()`, `artists()`, and `album()` read the first value
of the `Title`, `Artist`, and `Album` tags; the session object carries the full
`tags` map instead of separate text fields.

These `Status` fields are not projected: `next_song`, `playlist_version`,
`playlist_length` (`items` length gives it), `bitrate`, `update_job`, `error`,
and `partition`.

These `SongInQueue` and `Song` fields are not projected: `range`, `priority`,
`format`, and `last_modified`.

## Boundaries

- `playback/playback.md` owns the `d.mpd` function set, argument rules, the
  session object shape and rules, the elapsed time rule, the state pipeline,
  and playback Actions.
- `config/config.md` owns the `mpd` configuration keys and environment
  overrides.
- `wire/ws.md` owns the session frames, `base`, merge rules, revision, and
  order.
- `model/locations.md` owns owner uniqueness and owner sorting.
- `wire/system.md` owns the server startup and shutdown that start and stop the
  actor.
