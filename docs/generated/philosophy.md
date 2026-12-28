# Datamile philosophy

Datamile is a media library engine, not a media player. It gives you a fast Rust
runtime and a Lua configuration. Everything about what your collection is comes
from that configuration.

## 1. An engine, not an application

Think of Neovim. Neovim does not assume your layout, your plugins, or your
keybindings. It gives you a fast core, a Lua runtime, and a small standard
library, and you build the editor you want in `init.lua`.

Datamile takes the same approach for a personal media collection:

- No built-in Media type. Rust knows nothing about albums, tracks, films, shows,
  MusicBrainz, or Discogs. An empty `init.lua` manages nothing.
- No default to fight. You never override a hidden behaviour, because the engine
  has none. Your configuration is the whole definition of your collection.
- Ownership from the first line. Collections differ: FLAC albums with TOML
  manifests, manifestless folders, series with seasons, audiobooks with
  chapters. In every case you write the rules in Lua and you own them.

## 2. Nothing hidden

A short demo gets shorter when the engine guesses. A real collection becomes
impossible to reason about. Datamile does not guess.

- Every field a hook reads comes from the Compile context, from the `ctx` hook
  you declare, or from an explicit `d.fs` call.
- The tree is literal. `d.media` declares a Media root, `d.node` declares a
  Node, and every child list sits under `nodes.<name>` in the order you wrote
  it.
- The hook order is fixed. Root compile runs `ctx`, tags, info, `id`, objects,
  images, and child nodes. A Node runs `ctx`, tags, info, objects, `sort`,
  images, and child nodes. The tags, info, and objects maps are computed fields:
  a hook can read any field on first read, and a dependency cycle fails with the
  full field chain.
- Validation fails loud and early. A wrong Lock is worse than a stopped load.
  Any of these stops the load before a Compile:

- a Node cycle,
- an unregistered Node,
- a missing `select`,
- two root Entities of one Media type that nest.

## 3. Plain-text source, compiled truth

Datamile treats a collection like source code.

- Media files stay untouched. Manifests, notes, lyrics, scraped data, themes, and
  metrics live beside them as text that any editor can change and Git can
  version.
- Each Entity compiles to one readable `<media_type>.lock.json`. One Entity dir
  can hold Locks for several Media types side by side.
- There is no database. You can inspect a Lock, diff it, search it, or pipe it
  through `jq`.
- The Compile is incremental. Every file a hook reads through `d.fs` is recorded
  as a dependency, and a file outside the Entity dir is watched too. The Entity
  dir is walked, so a new or changed file marks the Entity dirty. The State
  entry also records the stat of the Lock, so a deleted or hand-edited Lock
  marks the Entity dirty as well.
- The Daemon watches the same inputs. A change recompiles the affected Entities
  and leaves the rest alone.

## 4. A small standard library

Datamile ships a compact Lua toolkit instead of dozens of rigid integrations.

- Ten modules: `d.fmt`, `d.fn`, `d.fs`, `d.get`, `d.json`, `d.list`, `d.str`,
  `d.system`, `d.tbl`, and `d.toml`.
- The media engine adds two readers to `d.fs`: `read_audio` and `read_image`.
- The utility modules follow the conventions of Neovim's `vim.*`, so a Lua user
  feels at home.
- External scrapers, taggers, renamers, and image tools stay outside the core.
  You drive them through `d.system` and `d.action`. If one breaks, you change a
  script, not the engine.

## 5. Compile, then logic, then serve

The system has three layers. A layer never reaches into the one above it.

1. Compile. `d.media` and `d.node` read the files on disk and produce the
   Lock.
2. Logic. `d.filter`, `d.facet`, `d.order`, and `d.preset` run over the
   compiled Entity. The logic layer does not walk the disk the way a Compile
   does.
3. Serve and interface. `d.action`, `d.interface`, the HTTP routes, and the
   WebSocket frames. The web app is one client. A terminal client, a script, or
   your own front end talks to the same API.

## 6. The trade-offs

This model gives something up on purpose.

- It is not a zero-configuration player. You write an `init.lua` that describes
  your Media types, Nodes, Tags, Info, and Objects.
- In exchange you get a library engine with no lock-in and transparent data you
  can keep in Git. You also get full control over how the collection is
  structured and presented.

## Where to read next

- `stdlib/` for the Lua standard library.
- `config/` for the configuration DSL and the Lock.
- `crates/` for the Rust crate boundaries.
- `cli/` for the command line.
- `web/` for the HTTP and WebSocket API.

`GLOSSARY.md` at the repository root defines the domain terms these pages use.
