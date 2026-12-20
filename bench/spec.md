# End-to-End Benchmarking (`datamile` + `hyperfine` + `./benchmarks/`)

## Problem Statement

Datamile lacks a clean, honest way to benchmark real-world performance across different machines (such as a development VM with a read-only library mount versus a bare-metal host with an HDD) using the actual release binary `target/release/datamile`. Synthetic in-process micro-benchmark crates add code bloat and pressure internal libraries to expose test-only public APIs. Meanwhile, the real `datamile` CLI and **Daemon** currently lack two genuinely useful capabilities needed for both normal operation and end-to-end `hyperfine` benchmarking:

1. `datamile compile` runs sequentially with no `-j` / `--jobs` flag, preventing parallel preview **Compile** runs (including on read-only **Init** directories where `datamile update` cannot write **Locks**).
2. `datamile server` has no HTTP endpoint to trigger a full configuration and **Logic units** reload on demand (`reload_config`), making it impossible to measure config-reload and `/ws` `LOGIC_UPDATE` wire latency directly without relying on filesystem watcher debounce delays.

## Solution

Keep all internal library crates (`datamile-domain`, `datamile-logic`, `datamile-stdlib`) unchanged, add the two missing real-world capabilities to `datamile` and `datamile server`, provide `hyperfine` in the development shell, and add a standalone `./benchmarks/` directory containing Fish (`hyperfine`) and Bun TypeScript scripts that exercise `target/release/datamile` end-to-end under steady-state warm OS page caches and warm Datamile caches:

1. **Parallel preview compile (`datamile compile -j <N>`):** Add `-j` / `--jobs` to `datamile compile`, defaulting through the same chain as `datamile update` (`-j`, then `compiler.jobs` from `d.config`, then available parallelism), with deterministic discovery-order output that streams as each **Lock** becomes ready, zero writes to **Entity dirs**, and `-0` to end each **Lock** with a NUL byte for `xargs -0`.
2. **On-demand config reload endpoint (`POST /api/reload`):** Expose `POST /api/reload` on `datamile server` to run the same full config reload, **Discovery**, **Logic units** re-evaluation, **Entity index** cache rebuild, and `/ws` `LOGIC_UPDATE` broadcast path that the **Hot reload** watcher uses.
3. **End-to-end `./benchmarks/` suite:** Add Fish scripts driving `hyperfine` over `target/release/datamile` (`compile` with `-j 1` vs `-j <N>`, `POST /api/reload`, and `POST /api/reset`) with `HOME` scratch cache isolation, plus Bun TypeScript scripts over `/ws` measuring `INIT`, persistent-socket `LOGIC_UPDATE` wire arrival, and `POST /api/view` query latency derived from `INIT` Presets and Logic units.

## User Stories

1. As a Datamile user and developer, I want `datamile compile <PATH>` to default to `compiler.jobs` or maximum available parallelism and accept `-j <N>`, so that previewing a large collection is fast and I can benchmark serial vs. parallel **Compile** throughput on read-only mounts.
2. As a Datamile developer, I want `datamile compile -j <N>` to print **Locks** in the same deterministic discovery order as `-j 1`, so that parallel output remains predictable and diffable.
3. As a Datamile user and developer, I want `POST /api/reload` on `datamile server`, so that I can trigger a full configuration and **Logic units** reload on demand (for example, after editing symlinked files or deploying config updates) without waiting for or depending on filesystem watcher events.
4. As a Datamile developer, I want `POST /api/reload` to share the exact reload path used by the **Hot reload** watcher, so that benchmarking `POST /api/reload` measures genuine production reload latency, **Entity index** rebuilds, and `LOGIC_UPDATE` broadcasting.
5. As a Datamile developer, I want `hyperfine` available directly in the development shell, so that running reproducible CLI and HTTP benchmarks requires no manual tool installation.
6. As a Datamile developer, I want `./benchmarks/` Fish scripts that isolate cache writes into a temporary `HOME` and warm the OS page cache and Datamile cache via `hyperfine --warmup`, so that timed iterations measure realistic steady-state throughput without mutating `~/.cache/datamile` or **Entity dirs**.
7. As a Datamile developer, I want Bun TypeScript scripts in `./benchmarks/` that hold a persistent `/ws` connection and read the declared **Presets** and **Logic units** from `INIT`, so that wire arrival (`LOGIC_UPDATE`) and `POST /api/view` query latencies are measured honestly against any configuration without per-iteration `INIT` overhead.

## Implementation Decisions

- **No Internal Crate Public API Changes:**
  - Leave `datamile-domain`, `datamile-logic`, `datamile-stdlib`, and `devenv` release builds free of benchmark-only crates or public helper functions.
- **Parallel `datamile compile`:**
  - Add `#[arg(long, short = 'j')]` (`jobs: Option<usize>`) to `compile`.
  - Resolve worker count using: explicit `-j`, then `compiler.jobs` from configuration, then `std::thread::available_parallelism()`, clamped to `[1, roots.len()]`.
  - When resolved jobs equal `1`, compile directly on the already-loaded Lua VM without spawning a thread pool.
  - When resolved jobs exceed `1`, spawn a Rayon thread pool where each worker opens one config-only Lua VM, claims root **Entities** via an atomic cursor, and renders preview **Locks** via `preview_root`. Print each rendered **Lock** when every earlier discovery position has printed, so output stays in discovery order and memory holds at most one rendered **Lock** per worker.
  - Add `-0` to end each printed **Lock** with a NUL byte instead of a newline. It composes with `--pretty`, where one **Lock** spans several lines.
  - Treat a closed stdout pipe as a normal stop, so `compile | head -1` exits `0`.
  - Stop the stream at the first failed root, so the command never skips a record in the middle of the output. The command still exits non-zero.
  - Preserve existing `--pretty` and compact output formatting and error propagation (if any root fails to compile, the command fails non-zero).
- **`POST /api/reload` on `datamile server`:**
  - Add `POST /api/reload` alongside `POST /api/reset` and `POST /api/update` in the system router, automatically guarded by the existing `Host`/`Origin` middleware for mutating `/api/` routes.
  - Extract and share the reload + bind-change check helper between the watcher and `POST /api/reload`:
    - Record the current bound host and port, then call `ServerState::reload_config()` (which re-evaluates `init.lua`, runs **Discovery**, re-evaluates all **Logic units** from the read bytecode chunks, rebuilds **Entity index** caches, swaps the allowlist and config snapshot, and broadcasts `LOGIC_UPDATE`).
    - On success, check whether `server.host` or the resolved `server.port` moved; if it changed, log and request clean **Daemon** shutdown (same as watcher reloads) and still return `200 OK` `{ "status": "ok" }`.
    - On reload failure, log the error and return `500` `{ "error": "<message>" }` (keeping the previous configuration active and preserving `reload_error` on `/api/identity`).
- **Environment & `./benchmarks/` Suite:**
  - Add `hyperfine`, `fish`, and `curl` to the development shell packages so `devenv shell` provides the whole suite out of the box. The benchmark scripts use the real cache; only the smoke script isolates state.
  - Fish runner scripts in `./benchmarks/`:
    - Accept optional `--config` (default `~/.config/datamile`) and a required `--path` for `compile`. A config can compute its library root in Lua, so a text scan of `init.lua` would guess wrong.
    - Use `target/release/datamile` and the real `HOME`, so the real `~/.cache/datamile` and `~/.local/share/datamile` stay warm, and run `hyperfine --warmup` for `compile -j 1`, `compile` (default max parallelism), `POST /api/reload`, and `POST /api/reset`.
    - `server.fish` benchmarks a running Daemon at `--url` (default `http://127.0.0.1:8000`) and checks `/api/identity` before the timed runs.
    - Warmup primes the OS page cache and the existing Datamile cache; timed iterations never wipe caches between runs so they represent real steady-state performance.
    - `smoke.fish` uses a temporary fixture and a temporary `HOME`, so the smoke run never touches the real cache.
  - Bun TypeScript scripts in `./benchmarks/`:
    - Connect to `/ws`, time initial `INIT` receipt and JSON parse, then hold a single persistent `/ws` connection to measure:
      - `POST /api/reload` and `POST /api/reset` round-trips from `fetch` until `LOGIC_UPDATE` arrives over `/ws`.
      - `POST /api/view` round-trips built from a received `INIT` **Preset** `set` and `sequence`, with a fallback from the received **Logic units** when no Preset fits. Each request carries `set`, `sequence`, `groupers`, and `branches`.
    - Print min, median, p95, and max timings per operation.

## Testing Decisions

- **What makes a good test:** Verify `datamile compile -j` and `POST /api/reload` at their real CLI and HTTP/WebSocket boundaries against temporary `TempDir` fixtures and live `TestServer` instances, following the existing tests in the CLI and test crates.
- **Proposed Testing Seams:**
  1. **CLI `compile -j` seam:** Run `datamile compile` with `-j 1`, `-j 4`, and default parallelism against a multi-album fixture (including read-only **Entity dirs**); assert exit code `0`, byte-for-byte identical output in discovery order, zero **Locks** written to disk, and non-zero failure when a root fails to compile.
  2. **HTTP/WebSocket `POST /api/reload` seam:** Start `TestServer`, open a `TestSocket` on `/ws`, edit `init.lua` (e.g., adding an **Action** or **Filter**) without relying on the filesystem watcher, call `POST /api/reload`, and verify:
     - `200 OK` `{ "status": "ok" }`, `LOGIC_UPDATE` received on `/ws` carrying the new Logic units and actions, and subsequent requests reflect the reloaded config.
     - An invalid `init.lua` returns `500` `{ "error": ... }`, sets `reload_error` on `/api/identity`, and keeps the previous config serving.
     - A reload changing `server.host` or `server.port` returns `200 OK` and triggers clean server shutdown.
     - Requests failing the `Host`/`Origin` guard return `403`.
  3. **Benchmark scripts smoke seam:** Verify the `./benchmarks/` TypeScript scripts typecheck cleanly and the benchmark Fish/Bun flow succeeds end-to-end against a running server or fixture build.

## Out of Scope

- Creating a separate `datamile-bench` crate or `d.*` standard library micro-benchmarks.
- Adding `--skip-cache` flags or `UpdateRequest.skip_cache` plumbing.
- Benchmarking `datamile update` disk-write passes or running cold OS `drop_caches` / cold Datamile cache wipes between `hyperfine` iterations.
- Adding a path override flag (`init` in `d.media` remains the single source of truth).

## Further Notes

- Passing `--pretty >/dev/null` in the `compile` Fish benchmark bypasses compact-mode JSON re-parsing in the CLI, reflecting true `preview_root` **Compile** throughput.
- If `datamile server` is started against a read-only mount (`/mnt/library`) where existing **Locks** were compiled on another host path (`home`), `scan_locks()` still loads all entities into the **Entity index** so `POST /api/reload` and `POST /api/reset` work, though startup update verification will report read-only errors for mismatched paths.
- Workspace gates (`devenv shell -- lint`, `devenv shell -- tests`, `devenv shell -- build`) apply to all code and documentation changes.
