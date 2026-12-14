# `datamile-mpd`

The MPD actor: one background task that keeps a connection open, runs commands,
and publishes a raw status snapshot. The crate depends on nothing else in the
workspace.

It is async and it reconnects on its own. It knows no media type: the payload it
publishes is raw MPD data, and a caller enriches it with its own lookups.

## `MpdConfig`

```rust
pub struct MpdConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub music_directory: Option<String>,
}
```

The `d.config({ mpd = { ... } })` block. The type is `Default`, `Serialize`, and
`Deserialize`, and it rejects an unknown key.

| Field | Default | Meaning |
| --- | --- | --- |
| `enabled` | `true` | Whether the daemon starts the actor. |
| `host` | `"127.0.0.1"` | The MPD host. |
| `port` | `6600` | The MPD port. |
| `music_directory` | `None` | MPD's own music directory. |

`music_directory` must match MPD's setting. A playable URI is a lock path with
this base subtracted, so a mismatch makes MPD refuse every file.

```rust
pub fn addr(&self) -> String;
pub fn with_env_overrides(self) -> Self;
```

- `addr` returns `host:port`, the address the actor and one-shot queries use.
- `with_env_overrides` applies `MPD_HOST` and `MPD_PORT` on top of the config.
  An empty host is ignored. A port that does not parse is ignored.

## `MpdCommand`

```rust
pub enum MpdCommand {
    Play { tracks: Vec<String>, offset: usize },
    Queue { tracks: Vec<String> },
    Jump { index: usize },
    Clear,
    Stop,
    Next,
    Prev,
    TogglePause,
    Refresh,
}
```

One command for the actor.

| Command | Effect |
| --- | --- |
| `Play` | Clears the queue, adds every track, and starts at `offset`. One atomic command list. |
| `Queue` | Appends every track to the queue. An empty list does nothing. |
| `Jump` | Plays the song at `index` in the current queue. |
| `Clear` | Clears the queue. |
| `Stop` | Stops playback. |
| `Next`, `Prev` | Moves one song. |
| `TogglePause` | Pauses a playing song, resumes a paused one, and plays the current song when stopped. |
| `Refresh` | Publishes a fresh status snapshot and changes nothing else. |

Every command publishes a status snapshot when it finishes, even when it failed.
The failure goes to the log, not to the caller.

## `MpdEngine`

```rust
pub struct MpdEngine { /* command channel */ }

pub const fn new(tx: tokio::sync::mpsc::Sender<MpdCommand>) -> Self;
pub async fn send(&self, command: MpdCommand);
```

The handle a caller keeps. `new` wraps a command channel, for a caller that owns
the actor loop itself, such as a disabled MPD where the receiver is dropped.

`send` queues one command and waits for room in the channel. A send to a closed
channel is ignored, so a stopped actor never turns a user action into an error.

The handle is `Clone`, so any number of tasks can share it.

## `start_actor`

```rust
pub fn start_actor(
    addr: String,
    shutdown: tokio::sync::watch::Receiver<bool>,
) -> (MpdEngine, tokio::sync::broadcast::Sender<RawMpdStatus>);
```

Starts the reconnecting actor and returns the command handle plus the status
feed.

- The status feed is a broadcast channel, so any number of consumers can read
  the same snapshot. A consumer that falls behind misses old frames, not new
  ones.
- The command channel holds 32 pending commands. The status channel holds 64
  frames.
- The function spawns the task and returns at once.

The loop behaves like this:

1. Connect to `addr`.
2. On a connection, raise MPD's binary limit so large artwork can be read, and
   publish one status snapshot.
3. Wait for a subsystem change, a command, or a shutdown.
4. On a `Player`, `Queue`, or `Options` change, publish a snapshot.
5. On any other command, run it, then publish a snapshot.
6. On a closed connection, log it and retry after 2 seconds.

`shutdown` stops the loop, including the 2-second retry wait. A stopped daemon
therefore leaves no actor task behind.

## The status payload

```rust
pub enum MpdPlayState {
    Play,
    Pause,
    Stop,
}

pub struct RawQueueSong {
    pub id: usize,
    pub file: String,
    pub title: Option<String>,
    pub artist: Option<String>,
}

pub struct RawMpdStatus {
    pub state: MpdPlayState,
    pub file: String,
    pub elapsed: f64,
    pub duration: f64,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub queue: Vec<RawQueueSong>,
}
```

One snapshot of the player, the current song, and the queue.

- `MpdPlayState` serializes as `"play"`, `"pause"`, or `"stop"`.
- `file` is the current song URI, or `""` when nothing is playing.
- `elapsed` and `duration` are seconds. A missing value becomes `0.0`.
- `title` and `artist` are `None` when the song has no such tag. `artist` is the
  first artist only.
- `queue` holds every song with its position as `id`.
