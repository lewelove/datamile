# The workspace crates

This directory documents the public Rust API of every library crate in the
workspace. Each page describes what another crate can call, what it gets back,
and which rule the call keeps.

Two crates have no page here:

- `datamile` is the command line binary. Its contract belongs to
  `../cli/`.
- `datamile-tests` is the test harness. It holds no production API.

The pages describe the code as it is today. Read a page before you call a crate,
and read the crate before you change its public shape.

## The crate graph

An arrow points from a crate to a crate it depends on. The graph is a DAG: no
crate reaches back up to a crate that depends on it.

```text
datamile-server
    │
    └──> datamile-domain
             │
             ├──> datamile-images ──> datamile-cache ──> datamile-fs
             │            └──────────────────────────────> datamile-fs
             ├──> datamile-lock ─────────────────────────> datamile-fs
             ├──> datamile-logic ────────────────────────> datamile-lock
             ├──> datamile-stdlib
             ├──> datamile-mpd ──────────────────────────> datamile-fs
             └──> datamile-fs

datamile-server also depends on datamile-fs, datamile-images, datamile-lock,
datamile-logic, and datamile-mpd.

libactions ──> datamile-lock ──> datamile-fs
```

The same graph as a table:

| Crate | Depends on |
| --- | --- |
| `datamile-fs` | nothing in the workspace |
| `datamile-stdlib` | nothing in the workspace |
| `datamile-mpd` | `datamile-fs` |
| `datamile-lock` | `datamile-fs` |
| `datamile-cache` | `datamile-fs` |
| `datamile-logic` | `datamile-lock` |
| `datamile-images` | `datamile-cache`, `datamile-fs` |
| `libactions` | `datamile-lock` |
| `datamile-domain` | `datamile-cache`, `datamile-fs`, `datamile-images`, `datamile-lock`, `datamile-logic`, `datamile-stdlib`, `datamile-mpd` |
| `datamile-server` | `datamile-fs`, `datamile-images`, `datamile-lock`, `datamile-logic`, `datamile-domain`, `datamile-mpd` |

## The layers

The graph has five levels. A level calls the levels below it and never the
levels above it.

| Level | Crates | What lives here |
| --- | --- | --- |
| 4 | `datamile-server` | The daemon: HTTP, WebSocket, the entity index, and the Lua actor thread. |
| 3 | `datamile-domain` | The media engine: `init.lua`, discovery, compile, state files, and the watcher. |
| 2 | `datamile-images`, `libactions` | Image rendering, and the shared helpers of the action binaries. |
| 1 | `datamile-cache`, `datamile-logic`, `datamile-mpd` | The object cache, the query index, and the MPD run actor. |
| 0 | `datamile-fs`, `datamile-lock`, `datamile-stdlib` | Paths, atomic writes, and process lock guards; the lock shape; and the Lua standard library. |

## Layer rules

The `lint` script in `devenv.nix` enforces every rule below except the action
dependency rule.

- `datamile-domain` must not depend on `datamile-server`. The engine returns
  typed records. The server owns the async queue and the entity index.
- `datamile-domain` must not depend on `tokio`. It is fully synchronous.
- `datamile-domain` must not mention `LogicEngine`. It produces and consumes
  logic types, and never builds the entity index.
- `datamile-cache` must not depend on `datamile-lock` or `walkdir`. It caches
  reader output and knows nothing about a lock or a directory walk.
- `datamile-logic` must not depend on `mlua` or `datamile-domain`. The entity
  index holds typed data and never runs Lua.
- `actions/` crates can depend on `datamile-lock`, never on a server or an
  engine crate. This one is not in the `lint` script.
- The removed `trait MediaBackend` must not come back. The engine is a concrete
  struct, not a trait object.
- A `crates/` crate must not expose a plain `pub` field typed `RwLock` or `Mutex`.
  A crate owns its lock behind a method. A `pub(crate)` field can hold one.

## Thread and time rules

Three crates have a strict runtime shape. A caller that breaks it sees a hang
or a panic, not a compile error.

- `datamile-domain` is synchronous and runs one `MediaVm` on one thread. It also
  runs compile and evaluation work on its own worker pool. The server keeps the
  main VM alive on one blocking thread.
- `datamile-server` owns the daemon's Tokio runtime. It starts the MPD service, the
  watcher, and the HTTP listener. It calls the engine through `spawn_blocking`.
  The CLI and some action binaries also use Tokio for their own async work.
- `datamile-mpd` is async and reconnects on its own. Its sample feed is a
  broadcast channel, so any number of consumers can read the same sample.

## Reading order

Read the pages bottom-up when you are new to the workspace:

1. [datamile-fs.md](datamile-fs.md): paths, stats, atomic writes, and process
   lock guards.
2. [datamile-lock.md](datamile-lock.md): the compiled lock.
3. [datamile-cache.md](datamile-cache.md): the object cache.
4. [datamile-logic.md](datamile-logic.md): the query index.
5. [datamile-images.md](datamile-images.md): image masters and derivatives.
6. [datamile-stdlib.md](datamile-stdlib.md): the Lua standard library
   and its host seams.
7. [datamile-mpd.md](datamile-mpd.md): the MPD run actor.
8. [datamile-domain.md](datamile-domain.md): the media engine.
9. [datamile-server.md](datamile-server.md): the daemon.
10. [libactions.md](libactions.md): helpers for the action binaries.

## Vocabulary

The pages use the terms from `GLOSSARY.md` at the repository root. Read that
file first when a term is new to you.

A page of this tree describes a contract. It does not walk the code line by
line. For the Lua side of the same system, read `../stdlib/` and `../config/`.
