# `datamile-mpd`

One MPD run actor. One background task keeps one connection to MPD, runs
commands, and publishes raw sample events. The crate depends on `datamile-fs`
for the process lock guard.

The crate knows no Media type and no Entity index. It publishes raw MPD data.
The server builds the session object from a sample and the Entity index. The
`d.mpd` Lua functions are documented in [../config/mpd.md](../config/mpd.md).

## `MpdConfig`

```rust
pub struct MpdConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub music_directory: Option<String>,
}
```

The `d.config({ mpd = { ... } })` block. The type is `Default`, `Serialize`,
and `Deserialize`, and it rejects an unknown key.

| Field | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | Start an MPD run with the daemon. |
| `host` | `"127.0.0.1"` | The MPD host. |
| `port` | `6600` | The MPD port. |
| `music_directory` | `None` | MPD's own music directory. |

When `enabled` is `true`, `music_directory` is required and must be an absolute
path. `validate` returns an error that names `mpd.music_directory` for a missing
or relative value.

```rust
pub fn addr(&self) -> String;
pub fn with_env_overrides(self) -> Self;
pub fn validate(&self) -> Result<(), String>;
pub fn music_directory_path(&self) -> Result<PathBuf, String>;
```

- `addr` returns `host:port`.
- `with_env_overrides` applies `MPD_HOST` and `MPD_PORT` on top of the config.
  An empty host and a port that does not parse are ignored.
- `validate` checks the `music_directory` rule when MPD is enabled.
- `music_directory_path` returns the absolute path. It canonicalizes the path
  when the directory exists.

## `MpdCommand`

```rust
pub enum MpdCommand {
    Replace { uris: Vec<String>, start: usize },
    Add { uris: Vec<String>, at: Option<usize> },
    Remove { id: u64 },
    Move { id: u64, position: usize },
    Clear,
    Shuffle,
    Play,
    Jump { id: u64 },
    Pause,
    Resume,
    Stop,
    Next,
    Previous,
    Seek { absolute: Duration },
    SeekBy { direction: SeekDirection, amount: Duration },
    SeekId { id: u64, absolute: Duration },
    SetVolume { percent: u8 },
    SetRepeat { on: bool },
    SetRandom { on: bool },
    SetSingle { mode: SingleMode },
    SetConsume { on: bool },
    SetCrossfade { duration: Duration },
    SetReplayGain { mode: ReplayGainMode },
}
```

Each variant maps to one `mpd_client 1.4.1` command or command list. `Replace`
is one command list with `ClearQueue`, one `Add::uri` per URI, and
`Play::song(Song::Position)`. `Add` is one command list that inserts at
`at + i` or appends. The other variants map to one command.

`operation` returns the name used in error messages, such as `replace`, `add`,
`jump`, or `set_volume`.

`SingleMode` serializes as `"disabled"`, `"enabled"`, or `"oneshot"`.
`SeekDirection` is `Forward` or `Backward`. `ReplayGainMode` is `Off`, `Track`,
`Album`, or `Auto`.

## `MpdEngine`

```rust
#[derive(Clone)]
pub struct MpdEngine { /* command channel and last sample */ }

impl MpdEngine {
    pub fn unavailable() -> Self;
    pub fn execute(&self, command: MpdCommand) -> Result<(), String>;
    pub fn latest_sample(&self) -> Option<MpdSample>;
}
```

The handle a caller keeps. Any number of tasks can share a clone.

- `unavailable` builds an engine for a disabled service. Each `execute` call
  fails with a message that names the operation.
- `execute` queues one command and waits for its answer. Call it from a
  blocking thread, never directly from an async task. A failed connection or
  command returns a message that names the operation, and the actor sends no
  sample event.
- `latest_sample` returns the last raw sample the actor received. Connection
  loss clears the stored sample.

## `MpdEvent`

```rust
pub enum MpdEvent {
    Sample(MpdSample),
    Disconnected,
}
```

One ordered update from a run to its sample bridge. `Sample` carries one raw
sample. `Disconnected` reports a lost connection after the actor clears its
stored sample.

## `MpdPrepared` and `prepare_actor`

```rust
pub fn prepare_actor(
    addr: String,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> MpdPrepared;

impl MpdPrepared {
    pub fn engine(&self) -> MpdEngine;
    pub fn start(self) -> tokio::sync::broadcast::Receiver<MpdEvent>;
}
```

`prepare_actor` creates the command handle and sample receiver without
starting the task. The server installs the engine as the active run, then
calls `start` so the first sample cannot miss the active run.

## `start_actor`

```rust
pub fn start_actor(
    addr: String,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> (MpdEngine, tokio::sync::broadcast::Receiver<MpdEvent>);
```

Starts the reconnecting actor and returns the command handle and the event
feed. It calls `prepare_actor` followed by `start`.

- The command channel holds 32 pending commands.
- The sample broadcast channel holds 64 events. Sending never blocks. A receiver
  that falls behind misses old events.
- The function spawns the task and returns at once.

The actor runs this loop:

1. Connect to `addr` with `mpd_client::Client::connect`.
2. Set the binary limit to 131072 and publish one `Sample` event.
3. Wait for a subsystem change, a command, a shutdown, or connection loss.
4. On a `Player`, `Queue`, or `Options` subsystem change, publish one `Sample`
   event.
5. On a command, run it. A successful command publishes one `Sample` event. A
   failed command returns the error and sends no sample event.
6. On connection loss, clear the stored sample, publish `Disconnected`, log it,
   and retry after 2 seconds. A failed connect logs it and retries after 2
   seconds.

The shutdown signal ends the wait and the actor.

## Raw sample

```rust
pub enum PlayerState {
    Playing,
    Paused,
    Stopped,
}

pub struct MpdCurrent {
    pub position: usize,
    pub id: u64,
}

pub struct MpdItem {
    pub id: u64,
    pub position: usize,
    pub file: String,
    pub duration: Option<f64>,
    pub tags: BTreeMap<String, Vec<String>>,
}

pub struct MpdSample {
    pub state: PlayerState,
    pub volume: u8,
    pub repeat: bool,
    pub random: bool,
    pub single: SingleMode,
    pub consume: bool,
    pub crossfade: f64,
    pub elapsed: Option<f64>,
    pub duration: Option<f64>,
    pub current: Option<MpdCurrent>,
    pub items: Vec<MpdItem>,
    pub sampled_at: Instant,
}
```

One sample is one `(Status, Queue)` command list plus the monotonic time the
answer arrived. `Status.current_song` names the current queue item by position
and id.

- `PlayerState` serializes as `"playing"`, `"paused"`, or `"stopped"`.
- `MpdItem.file` is the MPD `file` value. It is an MPD URI or a remote URL.
  The server translates it to an absolute path and derives owners.
- `tags` keeps the MPD protocol tag names and every value.
- `elapsed` and `duration` are seconds, or `None` when MPD reports no value.
- `crossfade` is seconds.
