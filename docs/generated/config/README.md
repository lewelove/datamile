# Configuration

This directory documents the Lua configuration of Datamile. A configuration is
a directory with one `init.lua`. A Lock is the compiled JSON artifact of one
Entity. A Compile turns one Entity directory into its Lock.

The pages cover the `d.*` calls a configuration makes, the hooks they declare,
and the Lock the engine compiles from them.

Read `../stdlib/` first when you need the helper functions. Read `../crates/`
when you need the Rust side of the same calls.

## The configuration directory

The engine finds the configuration directory from the `--config` command line
option or the home default `~/.config/datamile`. Commands that run Actions or
Lua chunks use the path of the committed daemon configuration instead.
`../cli/` lists the exact order and the error for a missing `init.lua`. The
selected directory is canonicalized.

`init.lua` and every chunk it loads run with the canonical configuration
directory as the execution working directory. Relative `d.fs` paths resolve
from it.

`init.lua` can load helper files with `require`, `dofile`, or `loadfile`. Every
loaded file becomes a dependency of the configuration, so the daemon watches it.

## The load

One load does these steps in order:

1. Read `init.lua` and run it in the isolated environment.
2. Read the declared configuration, interfaces, actions, logic manifest, and
   media schema out of the `REGISTRY` table. Declaration names follow one rule:
   a non-empty string matching `[a-z0-9_]+` that is not all digits.
3. Run Phase 0, the schema check, before any directory is touched.
4. Run Phase 1, discovery, for each media root.
5. Run Phase 2, the compile, for the roots that need it.

A load runs `init.lua` once. The same VM then serves logic evaluation,
discovery, and actions.

### Compile VMs

A compile pass opens one VM per worker. A worker opens its VM when it takes
its first Entity, and that VM evaluates `init.lua` once. A hook therefore runs
against a fresh copy of the configuration globals.

A failed Compile drops its worker's VM, so the next Entity starts on a fresh
configuration. Keep `init.lua` free of side effects that must happen only once.

### `REGISTRY`

`REGISTRY` is a global table inside the script environment. It holds every
declaration:

| Field | Holds |
| --- | --- |
| `config` | the table passed to `d.config` |
| `interfaces` | the declared interfaces |
| `actions` | the declared actions |
| `filters`, `facets`, `orders`, `presets` | the declared logic units and Presets |
| `*_order` | the order each unit was declared in |
| `media_roots`, `media_nodes` | the declared schema |
| `config_dir` | the configuration directory as a string |

A hook can read `REGISTRY.config_dir` to build a path outside the Entity
directory.

### The isolated environment

`init.lua` runs in its own environment, not in the real `_G` of the VM.

- A script reads the globals the configuration wrote and the globals the running
  Entity wrote.
- `require`, `dofile`, and `loadfile` run the loaded chunk in the same
  environment.
- After `init.lua` finishes, its globals become the baseline every later chunk
  reads.
- A global a hook writes is dropped when the next Entity starts. The
  configuration baseline stays.
- `rawset(_G, ...)` bypasses this tracking, so that key survives the reset.

### The compile guard

A Compile cannot read a Lock. While a Compile runs, every `d.fs` reader refuses
a `*.lock.json` path and every directory walk hides Lock files. The guard drops
when the Compile ends, even on an error. A failed Compile also drops its
worker's VM, so the next Entity opens a fresh VM.

### The per-Entity memo

An object read through `d.fs.read_json`, `d.fs.read_toml`, `d.fs.read_audio`, or
`d.fs.read_image` is parsed once per Entity. A second read of the same file in
the same Entity returns the first value. The memo clears when the next Entity
starts, so an edit is visible in the next Compile.

## Execution working directories

Each Lua execution scope sets one canonical absolute execution working
directory. A relative `d.fs` path resolves against it.

| Scope | Execution working directory |
| --- | --- |
| `init.lua` and loaded configuration chunks | canonical configuration directory |
| Media root `select` | canonical Init directory |
| Compile hooks, Node `select`, and Image hooks | canonical Entity dir |
| Logic hooks | canonical configuration directory |
| Daemon Action run | canonical configuration directory |
| Interface run | canonical configuration directory |
| CLI `x` Action run and `eval` chunk | CLI process working directory |

## Incremental compile

Each media root keeps a state file per configuration. The file holds one State
entry per root Entity. A State entry records two facts:

- the nanosecond mtime and size of every file under the Entity directory, plus
  every external file the Compile read,
- the stat of the Lock the last pass wrote or verified.

A root Entity is dirty when one of these is true:

- it has no State entry,
- its State entry has no Lock stat,
- a walked file or an external file changed or vanished,
- the Lock is missing or changed on disk.

A forced pass compiles every root Entity, even a clean one.

A Lock file is an output, so the walk skips it. A Lock never makes an Entity
dirty by itself.

## Hot reload

The daemon watches every configuration dependency, every Init directory, and
every external file a Compile read.

- A change to a configuration dependency reloads the configuration and re-runs
  every logic hook. It does not recompile a Lock. Most configuration edits
  change actions, interfaces, or logic, and none of them change compiled output.
- A change under a media root recompiles the affected root Entity.
- `datamile update --force` recompiles every root Entity, which is what a
  compile-hook edit needs.

A reload that changes `server.host` or `server.port` asks the daemon to stop.
The next start binds the new address. A reload never moves a live socket.

## Pages

| Page | Covers |
| --- | --- |
| [config.md](config.md) | `d.config`: storage, server, MPD, and compiler settings. |
| [media.md](media.md) | `d.media` and `d.node`: the schema and its hooks. |
| [logic.md](logic.md) | `d.filter`, `d.facet`, `d.order`, and `d.preset`. |
| [actions.md](actions.md) | `d.action`: named operations that clients and the CLI run. |
| [mpd.md](mpd.md) | `d.mpd`: playback primitives in the Action VM. |
| [interfaces.md](interfaces.md) | `d.interface`: named client launchers. |

## Terms

The pages use the terms from `GLOSSARY.md` at the repository root. Read that
file first when a term is new to you.

A schema hook runs during Compile. A logic hook runs after a Lock is compiled,
when the Entity index is built or reloaded.
