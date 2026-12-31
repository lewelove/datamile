# MPD connection

Owns: the MPD service, run lifecycle, reconnect rules, observed subsystems, the raw sample from `mpd_client 1.4.1`, and the projection table from `mpd_client` types to the session object.
Code homes: crates/datamile-mpd, crates/datamile-server

A daemon owns one MPD service. The service follows the committed
configuration, and one active run owns the MPD connection. The session object
built from a sample is defined in `playback/playback.md`.

## Configuration

`d.config` declares MPD keys under `mpd`; keys and defaults are in
`config/config.md`.
`mpd.music_directory` is required, absolute, and canonicalized when MPD is
enabled; the path translation rule is in `playback/playback.md`.

## Service and runs

The committed configuration gives the service one target:

- Off when `mpd.enabled` is false.
- On with address `host:port` when `mpd.enabled` is true. An IPv6 host is
  bracketed as `[addr]:port`.

`mpd.music_directory` is the translation base. It is not part of the target
and it does not select a run.

An On target has one run. A run owns one actor task, one connection attempt
loop, one command channel, one last sample, one sample bridge, and one stop
signal. Each run has a unique run id. At most one run is active. A retired run
publishes nothing.

The action host and the daemon session-frame layer read the current service
on every call and pass its projected `SessionView` to `build_session`
(`playback/playback.md`). A service view holds the active run id, the
translation base, and the active sample. A control session's `mpd_session`
and `mpd_command` requests read this service under the session's pinned
generation (`wire/control.md`).

### Reconcile rule

Startup and every successful reload apply this rule to the committed
configuration:

- Off to Off: no service change.
- Off to On: create the run, make it active, then start its actor and sample
  bridge.
- On to Off: make the active run inactive first, drop its sample, then request
  its stop signal.
- On with address A to On with address B: create run B, make it active in
  place of run A first, drop the sample, then request run A stop and start run
  B actor and bridge.
- On with the same address and a changed `mpd.music_directory`: keep the
  active run, connection, and last sample. Update only the translation base.
  Entity records and Locks stay unchanged. The session builder uses the same
  sample and the current Entity owner lookup.
- On with the same address and base: no MPD service change.

A failed reload changes no MPD service state. A successful reload applies the
rule inside the server commit gate in `wire/system.md`.

## Actor and connection

- The command channel holds 32 pending `d.mpd` calls. A sender waits for
  capacity.
- The sample broadcast holds 64 samples. Sending never blocks; with no receiver
  the sample is dropped.
- The actor connects to `host:port` through `mpd_client::Client::connect` and
  sets the binary limit with `SetBinaryLimit(131072)`.
- On connect the actor takes and publishes one sample.
- Connection loss drops the current sample and logs the loss. The session
  state becomes `unavailable`.
- A failed connect or handshake retries after two seconds. After a connection
  loss the actor retries after two seconds. The stop signal ends a connection
  attempt, a reconnect wait, or the connected loop at once.
- The actor subscribes to `ConnectionEvents`. A `SubsystemChange` on `Player`,
  `Queue`, or `Options` takes and publishes a sample. Other subsystems are
  ignored. `ConnectionClosed` ends the connection.
- A `d.mpd` call runs the matching `mpd_client` command; the command table is
  in `playback/playback.md`. On success the actor takes and publishes one
  sample. On failure the call raises a Lua error, logs it, and takes no
  sample.
- The service is the only owner of MPD call failures. The Lua layer forwards
  every call other than `session`.
- An Off service makes a call fail at once with the error
  `MPD is disabled` and takes no sample.
- An On service with no active connection makes a call fail at once with the
  connection down error and takes no sample.
- `d.mpd.session()` reads the service view and takes no connection.
- Commands belong to one run. Retiring a run ends its command channel. A
  queued command fails with the connection down error. A command already in
  progress finishes on that connection or fails with the connection down
  error. No command moves to another run.
- Retiring a run stops its actor and sample bridge. A sample carries its run
  id. The server accepts a sample only when that run id is active and drops all
  other samples. Retiring a run drops its sample store.
- One actor serializes MPD commands. Every daemon Action command and every
  control-session `mpd_command` request reaches the active run through that
  actor.

## Raw sample

One raw sample, written `MpdSample` in Rust code, is one
`client.command_list((Status, Queue))` response: `(Status, Vec<SongInQueue>)`,
plus the monotonic time the response arrived.

- No `CurrentSong` command is sent. `Status.current_song` is
  `Option<(SongPosition, SongId)>` and names the current queue item.
- `SongInQueue.song.url` is the MPD `file` value. The projection translates it
  to an absolute path as defined in `playback/playback.md`.
- The sample is immutable. A new sample replaces it.

## Projection to the session object

`Status` and `Queue` project the connected player states directly. The `disabled`
and `unavailable` lifecycle states are defined in `playback/playback.md`.
Field names are the crate names lowercased and enum values are the crate
variant names lowercased.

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
| `owners` | Derived owner targets for a canonical local `path` inside `mpd.music_directory`; otherwise `[]`. See `playback/playback.md` owner rules. |

Tag names are MPD protocol names, such as `Title`, `Artist`, `Album`, `Disc`,
and `Track`. A tag unknown to `mpd_client` stays under its raw name. The
`mpd_client` helpers `title()`, `artists()`, and `album()` read the first value
of the `Title`, `Artist`, and `Album` tags; the session object carries the full
`tags` map instead of separate text fields. A client keeps `tags` as raw
sample data and does not use them as Entity display values.

These `Status` fields are not projected: `next_song`, `playlist_version`,
`playlist_length` (`items` length gives it), `bitrate`, `update_job`, `error`,
and `partition`.

These `SongInQueue` and `Song` fields are not projected: `range`, `priority`,
`format`, and `last_modified`.

## Boundaries

- `playback/playback.md` owns the `d.mpd` function set, argument rules, the
  session object shape and rules, the elapsed time rule, the state pipeline,
  and playback Actions.
- `config/config.md` owns the `mpd` configuration keys and defaults.
- `wire/ws.md` owns the session frames, `base`, merge rules, revision, and
  order.
- `model/locations.md` owns owner uniqueness and owner sorting.
- `wire/system.md` owns the server commit gate and the startup, reload, and
  shutdown steps that apply this service rule.
