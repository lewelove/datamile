# Playback routes

| Method | Path | Effect |
| --- | --- | --- |
| `POST` | `/api/media/{media_type}/play/{id}` | replace the queue and play a slice |
| `POST` | `/api/media/{media_type}/queue/{id}` | append a slice to the queue |
| `GET` | `/api/playback/current` | the file MPD reported last |
| `POST` | `/api/playback/jump/{index}` | play the song at one queue position |
| `POST` | `/api/playback/next` | move one song forward |
| `POST` | `/api/playback/prev` | move one song back |
| `POST` | `/api/playback/stop` | stop playback |
| `POST` | `/api/playback/clear` | clear the queue |
| `POST` | `/api/playback/toggle-pause` | pause, resume, or start the current song |

Every `POST` route answers `{ "status": "ok" }` with `200`. The route answers
once the command is queued, not after MPD runs it. A command that MPD refuses
goes to the Daemon log, not to the caller.

A `POST` under `/api/` also passes the `Host` and `Origin` guard, so a refused
request answers `403`.

`index` is the position in the MPD queue, which is the `id` field of a
`MPD_STATUS` queue entry. A value that is not a whole number answers `400`.

`toggle-pause` pauses a playing song, resumes a paused one, and starts the
current song when MPD is stopped.

## Playable URIs

A playable URI is the path of one file-backed Node, relative to
`mpd.music_directory`. The server derives the list from the entity's file
Locations at request time, so the index stores no playable URI list. The routes
send those URIs to MPD, so the order is the Node order the Compile decided.

An Entity with no playable Node has no URIs. Both routes still answer `200`. A
play request clears the queue and plays nothing. A queue request sends no
command at all.

## `POST /api/media/{media_type}/play/{id}`

| Query | Default | Meaning |
| --- | --- | --- |
| `start` | `0` | The first URI to send. Clamped to the list length. |
| `count` | the rest of the list | How many URIs to send. |
| `offset` | `0` | The queue position to start playback at. |

The command clears the queue, adds the slice, and starts at `offset`. The whole
step is one MPD command list, so a client never sees a half-built queue.

A parameter that is not a whole number answers `400` before any command runs.
The same rule stops a mistyped `start` from playing the whole album.

## `POST /api/media/{media_type}/queue/{id}`

| Query | Default | Meaning |
| --- | --- | --- |
| `start` | `0` | The first URI to send. Clamped to the list length. |
| `count` | the rest of the list | How many URIs to send. |

The command appends the slice to the existing queue. An `offset` parameter is
accepted and ignored, because appending has no start position.

A bad `start`, `count`, or `offset` answers `400`.

## `GET /api/playback/current`

```json
{ "file": "SAW 85-92/01 Xtal.flac" }
```

The file MPD reported last. The field is `""` before the first report, and it
keeps the last file when MPD stops.

## Status codes

| Code | When |
| --- | --- |
| `200` | The command was queued. |
| `400` | A query parameter is not a whole number. |
| `403` | The `Host` or `Origin` guard refused the request. |

## Examples

```sh
# Play the first five tracks, starting at queue position 0.
curl -s -X POST "http://127.0.0.1:8000/api/media/album/play/SAW%2085-92?start=0&count=5"

# Append the rest of the album.
curl -s -X POST "http://127.0.0.1:8000/api/media/album/queue/SAW%2085-92?start=5"

# What is MPD playing?
curl -s http://127.0.0.1:8000/api/playback/current

# Pause or resume.
curl -s -X POST http://127.0.0.1:8000/api/playback/toggle-pause
```
