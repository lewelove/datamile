# `d.config`

```lua
d.config({
    storage = { cache = "~/.cache/datamile" },
    server = { host = "127.0.0.1", port = 8000, allowed_origins = {} },
    mpd = { enabled = true, host = "127.0.0.1", port = 6600, music_directory = "/music" },
    compiler = { jobs = nil },
})
```

One table holds every setting. The table is closed: a key the engine does not
declare fails the load and names the key, so a typo never goes unread.

A second `d.config` call replaces the whole table. An empty configuration, or no
call at all, uses every default.

The configuration directory is canonicalized. `init.lua` runs with that
directory as its execution working directory, so relative `d.fs` paths in
configuration code resolve from it.

## `storage`

| Key | Default | Meaning |
| --- | --- | --- |
| `cache` | `~/.cache/datamile` | Parsed objects, image masters, and state files. |

Resolution rules for the path:

- An empty string takes the default, with `~` expanded.
- A leading `~` expands to the home directory.
- An absolute path stays as written.
- A relative path resolves against the configuration directory. The engine
  first tries `<config_dir>/<path>`. If that is missing, it tries
  `<config_dir>/<sub>/<path>` for the first subdirectory that holds the path.

A storage change takes effect at the next configuration load. It does not move a
file that is already on disk.

## `server`

| Key | Default | Meaning |
| --- | --- | --- |
| `host` | `127.0.0.1` | The address the daemon binds. |
| `port` | `8000` | The port the daemon binds. |
| `allowed_origins` | empty | Extra hosts and address ranges allowed to reach the daemon. |

### `server.host`

The value must parse as an IP address. A hostname, an empty string, or an
address with a port fails the load.

A wildcard bind is not a destination. A client that reads the configuration
dials loopback instead: `127.0.0.1` or `[::1]`.

### `server.port`

`0` means "use 8000". The daemon binds the resolved port and reports it, and
every client uses the resolved port too.

### `server.allowed_origins`

A list of strings. Each entry is one of these forms:

| Entry | Matches |
| --- | --- |
| `"music.example"` | one request host name |
| `"10.0.0.5"` | one IPv4 address |
| `"192.168.0.0/16"` | an IPv4 range |
| `"[::1]"` | one IPv6 address |
| `"fd00::/8"` | an IPv6 range |

The entries extend a built-in allowlist. Without any entry, the daemon still
accepts:

- loopback addresses and the name `localhost`,
- the `192.168.0.0/16` range,
- the address in `server.host`.

A malformed entry fails the load and names the entry. A port never belongs in
an entry, because the request guard strips request ports before it compares.

A reload replaces the allowlist in place. A new entry applies to the next
request.

## `mpd`

| Key | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | Start the MPD service for the daemon. |
| `host` | `127.0.0.1` | The MPD host. |
| `port` | `6600` | The MPD port. |
| `music_directory` | none | MPD's own music directory. Required and absolute when `enabled` is `true`. |

When `enabled` is `true`, `music_directory` is required and must be an absolute
directory path. The engine canonicalizes it. A missing or relative value fails
the configuration load and names `mpd.music_directory`.

Rust subtracts `music_directory` from an absolute Location path before it sends
an MPD URI. On read, Rust joins an MPD URI with `music_directory` to build an
absolute path. See [mpd.md](mpd.md).

`MPD_HOST` and `MPD_PORT` override the configuration at load time. An empty
host and a port that does not parse are ignored.

With `enabled = false`, the MPD service is disabled. `d.mpd.session()`
returns `{ "state": "disabled" }`, and the `SESSIONS` frame carries the same
lifecycle object. Every other `d.mpd` call fails with an error that names the
function and MPD as disabled.

## `compiler`

| Key | Default | Meaning |
| --- | --- | --- |
| `jobs` | none | Number of compile workers. |

`jobs = nil` means the available parallelism. `jobs = 0` or a value above the
available parallelism fails the configuration load.

A pass never starts more workers than it has roots to compile.

## Errors

Every error below fails the whole configuration load:

| Cause | Example message |
| --- | --- |
| an unknown key | the message names the key |
| a host that is not an address | the message names `server.host` and the value |
| a malformed allowlist entry | the message names `allowed_origins` and the entry |
| a value of the wrong type | the message names the key |

The configuration keeps no partial state. A failed load leaves the previous
configuration running.

## A complete example

```lua
d.config({
    storage = { cache = "../cache" },
    server = { host = "127.0.0.1", port = 8000 },
    mpd = { enabled = true, music_directory = "/music" },
    compiler = { jobs = 4 },
})
```

A path in `storage` resolves against the directory that holds `init.lua`. A
configuration can therefore travel with its own cache.
`mpd.music_directory` is an absolute path to the directory that MPD serves.
