# Datamile

**Datamile** is a data-driven media library engine built from the first Unix Philosophy principles for archivist-minded collectors. It uses compiler architecture to manage library's metadata, and brings full Lua scriptability, plain-text data management, and Ahead-Of-Time library compilation guarantees to your album collection. Currently it focuses only on collection of music albums, being an MPD client.

## Quick Project Rundown

**Datamile** is built around the compiler architecture and the radical separation of concerns. Here's the quick rundown:

### Principles

- **The album as the fundamental unit.** This project focuses solely on collection and management of music albums (for now). The point, I guess, is to bring back the feeling of physical collecting to the digital world. The importance of the album for this project reflects how you collect music in real life.
- **Immutable audio / Mutable metadata.** Audio files making up the album should be a bit-perfect preservation of the original media. Audio files are inherently static. Your metadata is inherently dynamic. The engine treats audio as a read-only source. Everything mutable is expected to exist as ancillary files alongside it.
- **Power to the User.** The entire creative vision of this project was conceived around a stance: you should not be bound by your collection interface choices. Every active decision made for this project reflects it.

### Architecture

- **Plain-text power.** Store anything that you care about in plain-text alongside the album. Custom date added values, lyrics, your own personal notes, source URLs, ReplayGain values, static album analysis results, *anything*. Edit these files in Neovim, RipGrep/Sed them. Plain-text is *the* universal interface.
- **Album as a compiled data object.** Take these metadata files, take the audio source, the cover, and *compile* them. Result: machine-readable, standardized `album.lock.json`. Use this object to interface the album in any way imaginable.
- **Database-less storage.** No opaque SQLite databases somewhere in media player cache. 1 Album = 1 Directory = 1 Source of Truth. Everything in plain sight. Zero lock-in.
- **Decoupled backend and frontend.** Datamile is the Rust web server first — the user interface intentionally comes second. The interface choice is yours. You can write interfaces in any language that supports Web API communications with the running backend. You can build TUI apps, Godot based game-interfaces, or you can even straight up use Curl. The project's goal is to provide robust primitives and allow you to build upon them.

## Why This Way?

The reasons behind architecture choices are a few cool features they unlock:

- **Version control of your metadata with Git.** Never lose your metadata after a batch edit ever again. *Or ever again, period.* Something went wrong? Just `git reset --hard`. Upload it to a remote repo and then nothing can take it away from you.
- **Full Lua scriptability at compile/interface time.** Control the data flow from ancillary files to `album.lock.json` before it hits the interface. Control the logic of how albums are separated by virtual libraries, filtered, grouped, and ordered *inside* the interface. All done in a god-tier scripting language — Lua.
- **Ahead-of-Time compilation guarantees.** Since each album is compiled ahead-of-time you can enforce all cool compile time features AOT programming languages have. Type check your metadata, lint it, standardize its structure, validate it. All can be expressed in Lua as well.
- **Actions.** If every album is a JSON file — then every album is scriptable. An **action** is a Lua function that uses powerful `d.system` dispatcher to run shell commands. To provide data for the system command dispatcher (like CLI arguments) the action's function argument consumes an intermediary Lua table provided by Datamile at runtime. Each action can be called by an `/api/x` endpoint from any current or future interface. Actions allow you to infinitely expand your library management functionality in Unix Philosophy style.

## Examples of Why This Architecture Is Incredible

Here are the few powerful examples of this architecture being used, based on concrete use cases from my actual album collection:

### Fetch Raw Data Once — Consume Forever

When adding an album to your library simply fetch raw response JSONs from the upstream metadata source (Discogs, MusicBrainz, etc), save them, and consume at compile time.

The Goal: I want my albums to always have the `genres` and `styles` tags as arrays of strings from the Discogs Master release group, so I can group albums by these tags in the UI.

The Solution: I find album master release group on Discogs, copy the `discogs.com/master/...` URL, then use a small Discogs API key based program (look into `actions/` for code reference) to fetch a JSON and save it under `{album_directory}/Info/discogs_master.json`. Then I express `genres` and `styles` key compilation logic directly in Lua:

```lua
-- `album` is the media root declared in the config below.
album.tag("genres", function(ctx)
  -- Join the path with the album root from context
  local path = ctx.path .. "/Info/discogs_master.json"
  local discogs = d.fs.read_json(path) -- Read JSON directly
  return discogs.genres -- Return the array! That's it!
end)

album.tag("styles", function(ctx)
  local path = ctx.path .. "/Info/discogs_master.json"
  local discogs = d.fs.read_json(path)
  return discogs.styles -- Same with `styles`!
end)
```

The same can be done with literally any metadata provider that can supply you with the JSON files. And because the `d.fs` registers the path for the backend dependency graph watcher, any change to `Info/discogs_master.json` for *any* album (like the re-fetch or direct edit) triggers its hot-recompilation!

### Use Actions to Find High-Res Album Artwork

After album is compiled and populated with basic metadata, use an action to find its cover artwork. The resource I use constantly is [covers.musichoarders.xyz](https://covers.musichoarders.xyz/). It supports direct URL metadata injection with URI-encoded strings. Here's the simplest Python CLI script you can use:

```python
#!/usr/bin/env python3
import argparse, subprocess, sys, urllib.parse

# Parse CLI arguments
parser = argparse.ArgumentParser(description="Search album covers.")
parser.add_argument("--artist", default="", help="Artist name")
parser.add_argument("--album", default="", help="Album title")
parser.add_argument("--country", default="US", help="Country code")
args = parser.parse_args()

# Build URL with URI-encoded metadata
artist = urllib.parse.quote(args.artist)
album = urllib.parse.quote(args.album)
sources = "amazonmusic,applemusic,deezer,discogs,fanarttv,lastfm,musicbrainz,qobuz,soulseek"
url = f"https://covers.musichoarders.xyz/?theme=dark&sources={sources}&country={args.country}&artist={artist}&album={album}"

# Open URL using standard `xdg-open`
subprocess.Popen(["xdg-open", url], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
```

Save this script as `search-cover.py`, make executable, and provide the action runtime to it:

```lua
d.action("search_cover", {
  run = function(ctx)
    for _, target in ipairs(ctx.targets) do
      local album = target.lock[target.media]

      -- Run `d.system` with your script as CLI
      d.system({
        "/Path/To/Your/search-cover.py",
        "--artist", album.tags.albumartist,
        "--album", album.tags.album,
      }, { detach = true })
    end
  end
})
```

Run it from any album directory with compiled `album.lock.json`:

```bash
datamile x search_cover
```

Or pass the lock file or target explicitly from anywhere (`datamile x` also maps `-` to `_`):

```bash
datamile x search-cover -l /path/to/album/album.lock.json
```

## Interface Showcase

The engine is bundled with the default Web App interface written in fast and reactive Svelte framework. You can run it as standalone headless process with Bun and access it via any browser.

### Home Album Grid

Filter, group, and sort albums by any key imaginable. The grid uses slot based row snapping and 60fps physical smooth scrolling.

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/472b6151-ad39-4458-a408-a2a45c14f177" />

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/c3ebe389-1c40-431a-8509-05118ae92b66" />

### Modal Album Drawer

Album preview, supporting multi-disc issues.

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/0e8471d7-b695-43fb-81e7-fdf58f317359" />

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/603ea8af-99e2-4ef1-88ee-3fbae9591f90" />

### Playing Now & The Queue

Provide any GLSL shader as the background with custom palettes for each album via config and their `theme.toml` manifests.

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/b911f2a9-bf33-446b-a1f1-c5131cd8972f" />

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/57db8e38-9189-4494-99f6-c2f1cf68aa56" />

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/685b24ea-61a1-4a08-b2de-ea0fb0e8961f" />

<img width="1920" height="1080" alt="Image" src="https://github.com/user-attachments/assets/574e7814-7744-4cc8-898f-df8c617a6650" />

## Development Status

> This project is in alpha and moves as fast as I can pour my energy into it. The API and communication endpoints are functional but currently require deep ergonomic redesign to be universal and stable. Expect breaking changes until 1.0.

## Getting Started

**Prerequisites:** 

- Nix
- Bun
- An active MPD instance

This project is in active development. To ensure a reproducible environment it's managed by a Nix Flake. All further setup assumes a Nix prerequisite. You can also setup it all without Nix by having Cargo & Bun in shell — just not reproducibly.

### 1. Set Up The Environment & Build

Clone the repository:

```bash
git clone https://github.com/lewelove/datamile.git
cd datamile
```

Drop into the development shell:

```bash
nix develop
```

Or if you have `direnv` installed:

```bash
direnv allow
```

For default interface to run from cloned developer repo you must install its dependencies and make interface run scripts executable:

```bash
cd interfaces/web-app
bun install
chmod +x run_dev.sh run_prod.sh
```

Build the Rust binary, Web App, and all Actions:

```bash
build
```

The `build` places `datamile` executable at `{repo_path}/target/release/datamile`. Alias this path in your shell of choice to `datamile` for future use.

### 2. Configure It

You create `~/.config/datamile/init.lua` file. The directory holding it is the config root: it is what `require` searches, and what relative `storage.*` paths resolve against. To use a different root, pass `--config` to `server`, `compile`, `interface`, or `update`:

```bash
# A second config next to the one you use daily
datamile compile --config ~/datamile-experiments "/music/Some Album" --pretty
```

`x` and `eval` use the running daemon's committed configuration through its local control socket. Logging uses `-v`, `--silent`, and the info default; configuration files own all other settings.

```lua
-- Since we are using Lua, a truly god-tier config language, for convenience
-- you can define cloned repository path as local string variable
-- (no defaults are shipped: tags, images, and the album id are yours to declare)
local repo_dir = "Path/To/Cloned/Repo/"

datamile.config({ 
  storage = { 
    cache = "~/.cache/datamile",
  }
})

-- A media root declares how one media type is discovered, identified, and
-- compiled. `album` is that root; `track` is one of its nodes.
local album = d.media("album", {
  init = "~/library",
  select = function(dir) return d.fs.roots(dir, "album.toml") end,
  ctx = function(ctx)
    ctx.album = (d.fs.read_toml(ctx.path .. "/album.toml") or {}).album or {}
    ctx.files = d.fs.files(ctx.path, { ext = { "flac", "mp3" }, recursive = true, paths_only = true })
  end,
  id = function(ctx) return ctx.album.albumartist .. " - " .. ctx.album.album end,
  nodes = { "track" },
})

-- Optionally you can define all tags besides standard ones
-- you want to load from TOML manifests and be present in `album.lock.json`

-- [album.lock.json].album.tags level
album.tag( "album_tag_name", function(ctx) return ctx.album.album_tag_name end )

local track = d.node("track", {
  select = function(ctx) return ctx.files end,
  ctx = function(ctx) ctx.audio = d.fs.read_audio(ctx.path) end,
})

-- [album.lock.json].album.nodes.track[].tags level
track.tag( "track_tag_name", function(ctx) return ctx.audio.tags.track_tag_name end )

-- Values that are not flat (nested tables, arrays of tables) go into
-- `objects` instead, and are written to `album.lock.json` as JSON
-- album.object( "album_object_name", function(ctx) ... end )
-- track.object( "track_object_name", function(ctx) ... end )

-- For `datamile interface` command to run you point default interface
-- to the `interfaces/web-app` directory from the previous step
-- and serve its production build
datamile.interface( "default", {
  -- Quite handy!
  run = function(ctx)
    d.system({ "bun", "run", "preview" }, {
      cwd = repo_dir .. "interfaces/web-app/",
      env = { DATAMILE_SERVER_URL = ctx.server.url, DATAMILE_WS_URL = ctx.server.ws_url },
      stdio = "inherit",
    })
  end
})
```

For the config reference check out [my datamile dotfiles](https://github.com/lewelove/dotfiles/tree/main/.config/datamile/new/). The config documentation is coming soon...

### 3. Configure Your Library

You place a folder containing album's audio files in your library root. To make it visible to the compiler you create `album.toml` file in it. In this TOML you have two sections: `[album]` header and multiple of `[[tracks]]` for each audio file. Write all keys in standard `keyname = "Value"` format. The `[album]` header contains metadata *common* across an album (album artist, album title, genre, date, etc.), and each of `[[tracks]]` contains metadata *unique* to each track (track number, disc number, title).

Then you run `datamile update`. It automatically finds all new or changed `album.toml` files and compiles them with the source files into a `album.lock.json` artifacts.

### 4. Run It

Since the interface is decoupled from the backend server, you run them as separate processes:

```bash
# Terminal 1: Start the Rust backend
datamile server
```

```bash
# Terminal 2: Start the default interface (Svelte Web App)
datamile interface
```

## CLI Usage

The `datamile` CLI tool is the central driver for managing your library's state. 

- `datamile compile` — Render a lock and print it without writing it.
- `datamile update` — The core compiler command. Reads your TOML manifests and compiles the `album.lock.json` files. It asks the running daemon through the control socket and falls back to a local pass when no daemon runs.
- `datamile server` — Start the Axum backend server, MPD client, and local control socket.
- `datamile interface` — Run interface defined with `datamile.interface()`.
- `datamile x` — Run a `d.action()` in the CLI process against the daemon's committed configuration and MPD service. Requires a running `datamile server`.
- `datamile eval` — Run one Lua statement chunk in the daemon's committed configuration VM, with `d.mpd` calls sent to the daemon MPD service.

## AI Disclosure & Human Design
This software was developed in part with the assistance of LLMs, which were used as a tool for research and as a code-monkey for Rust syntax implementation. All business logic, architecture, UX — including complete creative vision — were designed and vetted with a great deal of intent and hard work by a human — myself.

## A Note From The Developer
**I am the most active user of this software.** It means I am the test audience. What's good in this fact, is that this software is not a one-off-already-dead thing. What's bad, I need more feedback. I am building it for myself, in hopes that **you** will find it useful too. This project was born from the unstoppable love for album collecting and archival, respect for Unix Philosophy, and genuine lack of anything close to "album-as-a-compiled-data-object" in the world of media players. Since I daily-drive it on my ~1000 album collection — and don't intend to stop any time soon — I catch and fix bugs in real time. In other words, I'll try to maintain Datamile as long as I am using Linux and listening to albums, which is kinda forever. Thank you for reading this README.md and (hopefully) using this software. All feedback is always appreciated. And don't forget, ...I care because you do.

## License
Datamile is free software and I intend it to remain free forever, which is why it is licensed under the [GNU Affero General Public License v3.0](https://www.gnu.org/licenses/agpl-3.0.en.html). Proprietary license exemptions are not offered.
