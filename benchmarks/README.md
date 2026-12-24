# Benchmarks

`bench` is the one entry point. It is a Bun script that spawns `hyperfine` for
the command benchmarks and drives `/ws` directly for the wire benchmarks.

Build the release binary first:

```fish
devenv shell -- build
```

Then run `bench` from the development shell:

```fish
devenv shell -- bench --help
```

The `bench` command is also on the path inside `devenv shell`, so this works
after `devenv shell`:

```fish
bench --help
```

## Suites

| Suite | What it measures |
| --- | --- |
| `compile` | `compile -j 1` against the default pool. |
| `server` | `POST /api/reload` and `POST /api/reset` through `curl`. |
| `ws` | `INIT`, `SESSIONS`, the query round-trips, and reload/reset to `CONFIG_UPDATE` on one socket. |

Name one suite per run. The `compile` suite needs `--path`. `server` and `ws`
need a running Daemon.

## Options

| Option | Meaning |
| --- | --- |
| `--config <dir>` | Configuration directory for compile. Default: `~/.config/datamile`. |
| `--path <path>` | Media root or Entity dir for compile. |
| `--jobs <N>` | Add one explicit compile worker count next to `-j 1` and the default. |
| `--url <url>` | Daemon URL for server and ws. Default: `http://127.0.0.1:8000`. |
| `--host <name>` | `Host` header for the guard when the URL uses another address. |
| `--runs <N>` | Timed runs per command. Default: `10`. |
| `--warmup <N>` | Warmup runs per command. Default: `3`. |

## Examples

Compile the real library with the real cache:

```fish
devenv shell -- bench compile --path ~/library
```

Compile and add an explicit four-worker run:

```fish
devenv shell -- bench compile --path ~/library --jobs 4
```

Measure the HTTP routes on a running Daemon:

```fish
devenv shell -- bench server --url http://127.0.0.1:8000
```

Measure the `/ws` path on the same Daemon:

```fish
devenv shell -- bench ws --url http://127.0.0.1:8000
```

Reach the Daemon through another address and keep the guard happy:

```fish
devenv shell -- bench server \
  --url http://10.0.2.2:8000 \
  --host 127.0.0.1:8000
```

## Compile

`compile` loads the real configuration and uses the real cache. The commands
pass `--pretty >/dev/null`, so the timing measures the compile, not the compact
JSON re-serialization.

## Server and WebSocket

Start the Daemon first, with the real configuration and the real cache:

```fish
target/release/datamile --config ~/.config/datamile server
```

Then run the server and `/ws` suites in a second terminal. The server suite
checks `/api/identity` before the timed runs. The `/ws` suite holds one socket,
reads the init snapshot from `INIT` and waits for the matching `SESSIONS` frame,
then sends the first Preset's predicate, sequence, and split to `POST /api/view`.
It has no library-specific names.

The `/ws` reload and reset timers stop when `CONFIG_UPDATE` arrives. The server
timers stop when `curl` exits. The server broadcasts before it sends the HTTP
response, so the `/ws` numbers can be lower.

## Warm cache

`hyperfine --warmup` runs the command before the timed runs. The first warmup
run reads from disk and fills the page cache. Later warmup and timed runs read
from the page cache and the warm Datamile cache. The suite never wipes the
cache between runs.

## VM and bare metal

Use the same commands on the VM and on the bare-metal host. Compare only runs
with the same library, the same configuration, and the same `--runs` and
`--warmup`.

- The VM reads a forwarded library over the network. The home host does the
  disk work, so the VM CPU stays low.
- The bare-metal host reads a local disk. The first run is cold, and later
  runs are warm. If the library is larger than RAM, later runs still hit the
  disk.
- Use a small subtree for CPU scaling, and the full library for I/O
  throughput.
- Run the suite more than once and compare the medians. A single run tells you
  little.
