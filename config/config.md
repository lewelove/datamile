# Configuration

Owns: configuration directory resolution, init.lua evaluation and isolation, the shared declaration name rule, the d.config table and its defaults, and the configuration load order.
Code homes: crates/datamile-domain

A configuration is one directory holding `init.lua`. The file evaluates Lua
that declares the Media types, Logic units, Presets, Actions, and
interfaces, and sets the engine configuration table.

## Configuration directory

The configuration directory is resolved in this order:

1. The `--config <DIR>` flag on a command that selects a configuration
   (`clients/cli.md`).
2. `~/.config/datamile`.

`x` and `eval` do not run this resolution. Their configuration path and
directory come from the control session (`wire/control.md`, `clients/cli.md`).

The `--config <DIR>` source is validated directly. Without the flag the
source is `~/.config/datamile`. The selected directory must exist and contain
`init.lua` as a regular file or a symlink to a regular file. The selected
directory is canonicalized; that canonical path is the configuration
directory, called `<dir>` below. The configuration path is `<dir>/init.lua`;
the final `init.lua` symlink is not resolved.

Failures:

- With `--config <DIR>`: `config directory does not exist: <dir>`, `config
  path must be a directory containing init.lua, got a file: <dir>`, or
  `no init.lua in config directory: <dir>`.
- With the default source: a missing directory, missing `init.lua`, or
  unresolved home fails `could not locate init.lua: pass --config or create
  ~/.config/datamile/init.lua`; a non-directory default path fails `config
  path must be a directory containing init.lua, got a file: <dir>`.
- A canonicalization or read error on the configuration directory or path, or a
  configuration path that is not valid UTF-8, fails naming the path.

### Evaluation environment

`init.lua` runs in an isolated environment:

- `package.path` gains `<dir>/?.lua`, appended after the existing path. So
  `require("helper")` loads `<dir>/helper.lua` and `require("a.b")` loads
  `<dir>/a/b.lua`.
- `loadfile`, `dofile`, and `require` run chunk code in the same isolated
  environment. Forcing `_G` inside a chunk is refused.
- Every file the configuration loads or reads is a configuration
  dependency. Dependency paths are canonical.
- Two globals exist: `datamile` and `d`, the same table. `REGISTRY` is a
  table with named fields for the declarations and holds `config_dir`, the
  configuration directory path.
- While `init.lua` and the chunks it loads run, the execution working
  directory is the canonical configuration directory. A relative `d.fs`
  path in configuration code resolves from it.
- After `init.lua` finishes, its globals are promoted to the configuration
  baseline. Entity hooks see them but do not overwrite them.

A read error reports `Failed to read <path>`; an evaluation error reports
`Failed to execute init.lua` with the Lua error.

### Loading the standard library first

The `d` table is installed before `init.lua` runs; see `config/stdlib.md`.
The domain adds its declaration functions on the same table, then the
media, logic, and compile hooks.

## Declaration name rule

Every declared name in a configuration follows one rule. A name is a
non-empty string matching `[a-z0-9_]+` that contains at least one letter or
underscore, so it is never all digits.

- Non-string or empty: `<kind>: name must be a non-empty string`
- Bad characters: `<kind> '<name>': name must match [a-z0-9_]+`
- All digits: `<kind> '<name>': name must not be all digits`
- Repeat inside one kind: `<kind> '<name>' is declared twice`

`<kind>` is the declaration, for example `d.action`, `d.media`,
`d.filter`, or `d.node`. A Preset identity is a pair `[role, name]`; each
part follows the same rule.

## Declarations

The configuration declares these units:

| Call | Fields | Owner |
| --- | --- | --- |
| `d.config(t)` | See "Engine configuration" | This document |
| `d.media(name, def)` | `init`, `select`, `id`, `ctx`, `nodes`, and `tag`/`info`/`object`/`image` methods | `library/discovery.md`, `library/compile.md` |
| `d.node(name, def)` | `select`, `sort`, `ctx`, `nodes`, and the same methods | `library/discovery.md`, `library/compile.md` |
| `d.interface(name, def)` | `run` required; `label`, `description` optional | This document and `clients/interfaces.md` |
| `d.action(name, def)` | `run` required; any other field fails | `config/actions.md` |
| `d.filter(name, def)` | `reads`, `match` | `engine/logic.md` |
| `d.facet(name, def)` | `reads`, `select`, `values` | `engine/logic.md` |
| `d.order(name, def)` | `reads`, `sort` | `engine/logic.md` |
| `d.preset({role, name}, def)` | Seven fields | `config/presets.md` |

### Interface declaration

`d.interface(name, def)` declares a named interface program:

- `def` is a table and `def.run` is a function.
- `label` defaults to the name; `description` is optional.
- A non-string `label` or `description` fails the declaration decode.
- Extra fields are ignored.

The declaration carries `label` (default the name) and optional
`description`. The declaration is looked up by `datamile interface NAME`;
the context and program contract are in `clients/interfaces.md`.

## Engine configuration

`d.config(t)` stores the engine table. A second call replaces the whole
table. A missing `d.config` call leaves an empty table, so every default
applies. Unknown keys fail at any level: `d.config`, `server`, `storage`,
`mpd`, and `compiler` reject unknown fields and name the offending key.

```lua
d.config({
  storage = { cache = "../cache" },
  server = { host = "127.0.0.1", port = 8000, allowed_origins = { "box.lan" } },
  mpd = { enabled = true, host = "127.0.0.1", port = 6600, music_directory = "/music" },
  compiler = { jobs = 4 },
})
```

### `storage`

| Key | Type | Default | Rule |
| --- | --- | --- | --- |
| `cache` | string | `~/.cache/datamile` | Empty or absent uses the default. Any other value resolves with `resolve_path`. |

`cache` is the cache root: object cache, root state files, image masters
and derivatives. See `library/storage.md`.

### `server`

| Key | Type | Default | Rule |
| --- | --- | --- | --- |
| `host` | string | `127.0.0.1` | Must parse as an IPv4 or IPv6 address. A hostname fails `server.host '<host>' is not an IP address`. |
| `port` | integer 0..65535 | `8000` | A configured `0` resolves to `8000` at use. |
| `allowed_origins` | list of strings | `[]` | Origins allowed by the request guard. |

An `allowed_origins` entry is one of:

- A hostname: ASCII letters, digits, `.`, `-`, `_`.
- An IPv4 or IPv6 address, unbracketed or bracketed for IPv6.
- An address block `addr/prefix`: prefix at most 32 for IPv4 and 128 for
  IPv6.

A bare address means the full-width block. An empty string, a port, spaces,
and an over-wide prefix fail `server.allowed_origins entry '<entry>' is not
a hostname or ip/prefix CIDR`. A hostname entry matches no IP address.
An address block matches addresses of its own family inside the block.
Matching and the guard rule are in `wire/system.md`.

### `mpd`

| Key | Type | Default | Rule |
| --- | --- | --- | --- |
| `enabled` | boolean | `false` | Selects whether the MPD connection runs. |
| `host` | string | `127.0.0.1` | Non-empty hostname of ASCII letters, digits, `-`, or `.`, or an IPv4 or IPv6 address. Port is separate. |
| `port` | integer 0..65535 | `6600` | MPD port. |
| `music_directory` | string | absent | Required, absolute, and canonicalized when MPD is enabled. See `playback/playback.md`. |

### `compiler`

| Key | Type | Default | Rule |
| --- | --- | --- | --- |
| `jobs` | integer | available parallelism | The thread count of compile and evaluation pools. |

`jobs` validates where it enters:

- A value below 1 fails `jobs is <n>, but a pass needs at least 1 of this
  machine's <available> threads`.
- A value above available parallelism fails `jobs is <n>, but this
  machine runs <available> threads at once`.

A pool never uses more threads than work items, with a minimum of one;
see `engine/runtime.md`.

## Load order

A configuration load performs these steps in order. The first failure
stops the load.

1. Compute the configuration directory digest defined in `wire/control.md`.
2. Read `init.lua`; append `<dir>/?.lua` to `package.path`.
3. Evaluate `init.lua` in the isolated environment. Declaration name and
   duplicate errors surface here.
4. Decode the `d.config` table into the engine configuration, rejecting
   unknown keys.
5. Validate `server.host`, `server.allowed_origins`, `mpd.host`,
   `mpd.music_directory`, and `compiler.jobs`. `mpd.host` validates whether
   MPD is enabled or disabled. `mpd.music_directory` validates only when MPD
   is enabled; when disabled it is optional and unused.
6. Set the Lua cache root from `storage.cache`.
7. Read the interface declarations.
8. Read the Action names.
9. Read and validate the Logic units; see `engine/logic.md`.
10. Decode and validate the Presets; see `config/presets.md`.
11. Read the Media manifest: Node lists, unknown Nodes, cycles.
12. Validate Logic reads against the declared Media types.
13. Validate Presets against the declared primitives and Actions.
14. Record the sorted configuration dependency list.
15. Promote `init.lua` globals to the configuration baseline.

A configuration-only load ends after this sequence and skips Media schema
validation and discovery. A discovered load runs the Media schema check and
root discovery after this sequence; see `library/discovery.md`.

## Load failure behavior

Configuration load returns one error chain. The CLI prints
`Error: <chain>` and exits 1. A failed load leaves the previously active
configuration, VM, and Entity index in place; see `engine/runtime.md`.

An empty object table in the standard library decodes as a JSON object,
not an array. The `d.tbl.empty_dict()` marker and the conversion rules
are in `config/stdlib.md`.

## Error identifiers

| Failure | Identifier |
| --- | --- |
| Configuration path | the resolution errors above |
| Server host | `server.host '<host>' is not an IP address` |
| Allowed origins | `server.allowed_origins entry '<entry>' is not a hostname or ip/prefix CIDR` |
| MPD host | `mpd.host '<host>' is not a non-empty hostname or IP address` |
| MPD music directory | `mpd.music_directory` and the offending path |
| Jobs | the `jobs is ...` errors above |
| Declaration name | the four name-rule errors above |
| Interface | `interface '<name>': expected table, got <type>`, `interface '<name>': missing 'run' function`, `Interface '<name>' is not declared in configuration.`, `Interface '<name>' has no run function.` |
| Action | `action '<name>': ...`, `Action '<name>' is not declared in configuration.`, `Action '<name>' has no run function.` |
| Logic | see `engine/logic.md` |
| Preset | see `config/presets.md` |
| Media | see `library/discovery.md` |

## Boundaries

- `config/stdlib.md` owns every `d.*` function that is not a declaration.
- `config/presets.md` owns Preset declarations and validation.
- `config/actions.md` owns Action declaration and execution.
- `engine/logic.md` owns Filter, Facet, and Order declarations.
- `library/discovery.md` owns `d.media` and `d.node` fields and discovery.
- `library/storage.md` owns `resolve_path` and `expand_path`.
- `playback/playback.md` owns MPD configuration use and `d.mpd`.
- `wire/system.md` owns the HTTP guard that consumes `allowed_origins`
  and `server.host`, and the bind of `server.host:server.port`.
- `wire/control.md` owns the configuration digest.
- `engine/runtime.md` owns the VM that evaluates the configuration and the
  reload swap that keeps the previous configuration on failure.
