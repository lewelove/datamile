# MPD connection

One MPD connection serves the daemon. An actor owns the connection, runs
MPD commands, and publishes one raw sample after every change. The
sessions built from that sample are defined in `playback/playback.md`.

Owns: the MPD connection config, the actor queue and reconnect rules, the sampled MPD fields, and the command protocol mapping.
Code homes: crates/datamile-mpd, crates/datamile-server

## Configuration

`d.config` declares MPD keys under `mpd`; defaults and validation are in
`config/config.md`.

| Key | Meaning |
| --- | --- |
| `enabled` | Start the MPD actor. When false, every `d.mpd` call fails with the disabled-MPD error. |
| `host`, `port` | MPD address. `MPD_HOST` and `MPD_PORT` override them. |
| `music_directory` | Absolute base directory for path and URI translation. |

`mpd.music_directory` is required and absolute when `mpd.enabled` is true.
A missing or relative value fails the configuration load.

## Actor

One actor task owns the MPD connection:

- The command channel holds 32 queued commands. A sender waits for capacity
  and does not fail when the actor is gone.
- The status broadcast holds 64 samples. Sending a sample never blocks;
  with no receivers the sample is dropped.
- The actor connects, sends `binarylimit 131072`, and publishes one sample.
- A disconnection or a handshake failure logs and retries after two
  seconds. A shutdown signal ends the retry wait and the actor.
- A subsystem change in `player`, `queue`, or `options` publishes a new
  sample. Other subsystems are not observed.
- Every completed command publishes a new sample, including a command
  that failed. A failed command logs `MPD Execution Error`; the failure
  does not stop the actor.

With `mpd.enabled` false, the engine is a no-op and no sample exists.

## Sampled state

A sample is taken with one command list of `status`, `currentsong`, and
`playlistinfo`. It records:

- Player state: `play`, `pause`, or `stop`, from MPD `state`.
- Elapsed time and total duration in milliseconds; absent values are
  `0.0`.
- Player flags: `volume`, `repeat`, `random`, `single`, `consume`,
  `crossfade`.
- The current song: its MPD song id, its file URI, and the first `title`,
  `artist`, and `album` tags.
- Queue items in queue order: each item's MPD song id, its file URI, and
  the first `title`, `artist`, and `album` tags.

A missing tag is absent from the sample. A missing current song gives a
null current item.

Each sample carries its monotonic sample time. The session read rule that
computes elapsed from the last sample belongs to `playback/playback.md`.

## Command mapping

The `d.mpd` function set and its argument semantics belong to
`playback/playback.md`. The protocol mapping is:

| Operation | MPD command list |
| --- | --- |
| Replace the queue and start at a position | `clear`, one `addid <uri>` per path, then `play <position>` |
| Append or insert paths | One `addid <uri> [<position>]` per path |
| Clear the queue | `clear` |
| Remove one queue item | `deleteid <id>` |
| Move one queue item | `moveid <id> <position>` |
| Shuffle the queue | `shuffle` |
| Start playback | `play` |
| Jump to one queue item | `playid <id>` |
| Pause, resume | `pause 1`, `pause 0` |
| Stop | `stop` |
| Next, previous | `next`, `previous` |
| Seek the current item to an absolute time | `seekcur <seconds>` |
| Seek the current item by a delta | `seekcur +<seconds>` or `seekcur -<seconds>` |
| Seek one queue item to an absolute time | `seekid <id> <seconds>` |
| Set the volume | `setvol <percent>` |
| Repeat, random, single, consume | `repeat`, `random`, `single`, `consume` with 0 or 1 |
| Crossfade | `crossfade <seconds>` |
| Replay gain mode | `replay_gain_mode <mode>` |
| Read current state | The sample command list above |

A multi-command operation sends one MPD command list so it applies as one
unit. MPD aborts the list on the first failed command. The command
protocol sends `command_list_ok_begin` and `command_list_end` around the
list.

## Path translation

MPD speaks URIs relative to `music_directory`. The daemon translates
absolute Location paths to MPD URIs before send and translates MPD URIs
back to absolute paths on read:

- A path under `music_directory` becomes the relative URI.
- A path outside `music_directory` fails before send and names the path.
- An MPD URI outside the base stays a remote URL.

Owner lists are derived from the current Entity index at build time. A
remote URL and an unindexed path have an empty owner list. The full rule
set belongs to `playback/playback.md`.

## Boundaries

- `playback/playback.md` owns the `d.mpd` function set, argument rules,
  path translation contract, session state, elapsed time, and the state
  pipeline that turns one raw sample into sessions.
- `config/config.md` owns the `mpd` configuration keys and their defaults.
- `wire/ws.md` owns `SESSIONS_UPDATE` and socket frame ordering.
- `wire/http.md` owns `GET /api/sessions`.
- `config/actions.md` owns the Actions that call `d.mpd`.
