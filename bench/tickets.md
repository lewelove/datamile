# End-to-End Benchmarking (`datamile` + `hyperfine` + `./benchmarks/`) Tickets

## #1: [x] Add `-j` / `--jobs` parallel execution to `datamile compile`

**What to build:** Add `-j` / `--jobs <N>` to `datamile compile`, resolving worker count from explicit `-j`, then `compiler.jobs`, then available parallelism (clamped to `[1, roots.len()]`). When resolved jobs equal `1`, compile directly on the already-loaded Lua VM; when `> 1`, run a Rayon worker pool where each worker opens one config-only Lua VM and compiles via `preview_root`. Print each rendered **Lock** as soon as every earlier discovery position has printed, so output stays in discovery order while memory holds at most one rendered **Lock** per worker. Add `-0` to end each **Lock** with a NUL byte for `xargs -0`, treat a closed stdout pipe as a normal stop, and stop the stream at the first failed root. Keep `compile` read-only with respect to **Entity dirs** and update the CLI documentation for `compile`.

**Blocked by:** None (can start immediately)

**TDD tests:**
- CLI integration test running `datamile compile <dir> -j 1`, `-j 4`, and default parallelism against a multi-album fixture with read-only **Entity dirs**: all exit `0`, emit identical output in discovery order, and write zero **Locks** to disk.
- CLI integration test verifying `datamile compile <dir> -j 2` exits non-zero when one **Entity** fails to compile, reporting the failure clearly.
- CLI integration test verifying `-0` emits one NUL-terminated record per **Lock**, including with `--pretty`.
- CLI integration test verifying a **Lock** prints before a later root finishes compiling, on both `-j 1` and `-j 2`.
- CLI integration test verifying a reader that closes the pipe after one **Lock** still gets exit `0` and no error output.

**Acceptance criteria:**
- [x] `datamile compile --help` exposes `-j, --jobs <JOBS>`, defaulting through `compiler.jobs` then available parallelism.
- [x] Single-worker (`-j 1`) and multi-worker (`-j N`) runs produce byte-for-byte identical output in discovery order.
- [x] Works against read-only **Entity dirs** and writes no **Locks** or **State entries**.
- [x] Zero new `pub` APIs added to `datamile-domain` or other library crates.
- [x] `datamile compile --help` exposes `-0`, and `--pretty` works with `-0`.
- [x] Each **Lock** prints before the whole run ends, and a closed stdout pipe exits `0`.
- [x] CLI documentation for `compile` updated, and `devenv shell -- lint` and scoped tests pass.

---

## #2: [x] Add `POST /api/reload` endpoint to `datamile server`

**What to build:** Add `POST /api/reload` to `datamile-server`'s system API, sharing the reload and bind-change shutdown logic with the **Hot reload** watcher. Calling `POST /api/reload` triggers `reload_config()` (re-reading `init.lua`, running **Discovery**, re-evaluating all **Logic manifest** hooks over stored **Locks**, rebuilding **Entity index** caches, swapping config/allowlist, and broadcasting `LOGIC_UPDATE` over `/ws`). Return `200` `{ "status": "ok" }` on success (requesting clean shutdown if the bound host/port changed), or `500` `{ "error": ... }` on reload failure while preserving the previous configuration and reporting `reload_error` on `/api/identity`. Update the web API documentation for system routes.

**Blocked by:** None (can start immediately)

**TDD tests:**
- Integration test against `TestServer` with an open `/ws` `TestSocket`: edit `init.lua` to add a new **Action** and **Filter**, send `POST /api/reload`, and verify `200 OK`, `LOGIC_UPDATE` arrival on `/ws` with the updated manifest and actions, and updated behaviour on subsequent requests.
- Integration test verifying an invalid `init.lua` causes `POST /api/reload` to return `500`, populates `reload_error` in `GET /api/identity`, and leaves the previous configuration running.
- Integration test verifying a reload that changes `server.host` or `server.port` returns `200 OK` and shuts down cleanly, and that untrusted `Host`/`Origin` headers return `403`.

**Acceptance criteria:**
- [x] `POST /api/reload` runs the exact same reload pipeline as the **Hot reload** watcher without waiting for filesystem events or debounce.
- [x] Protected by the existing `Host`/`Origin` guard and documented in the web system API docs.
- [x] Success broadcasts `LOGIC_UPDATE` before responding `200 OK`; errors return `500` and preserve the previous active config.
- [x] `devenv shell -- lint` and scoped tests pass.

---

## #3: [x] Provision `hyperfine` in dev shell and create `./benchmarks/` suite

**What to build:** Add `hyperfine` to the `devenv` shell packages, then create the `./benchmarks/` suite containing:
- Fish runner script(s) using `hyperfine` over `target/release/datamile` with an isolated temporary `HOME` (cleaned up on exit) and `--warmup` to warm OS page caches and the scratch Datamile cache once before timed runs:
  - `compile`: serial (`-j 1`) vs. parallel (`compile` default / `-j <N>`) with `--pretty >/dev/null`.
  - `server`: HTTP `POST /api/reload` and `POST /api/reset` via `curl` against a running `datamile server`.
- Bun TypeScript client script(s) connecting to `/ws`:
  - Measuring initial `INIT` delivery and JSON parse latency.
  - Holding one persistent `/ws` socket to measure end-to-end `POST /api/reload` -> `LOGIC_UPDATE` and `POST /api/reset` -> `LOGIC_UPDATE` wire arrival, plus `VIEW_REQUEST`, `GROUP_REQUEST`, and `SHELF_REQUEST` round-trips dynamically derived from `INIT`'s manifest, reporting min, median, p95, and max timings.
- A brief `./benchmarks/README.md` documenting how to run the suite on both the VM and bare-metal host.

**Blocked by:** #1: Add `-j` / `--jobs` parallel execution to `datamile compile`, #2: Add `POST /api/reload` endpoint to `datamile server`

**TDD tests:**
- Verify `./benchmarks/` TypeScript scripts pass type checking (`bun` / `tsc --noEmit` or strict check) and Fish scripts pass `fish -n` syntax checks if `fish` is available.
- Smoke-run the compile and server/WS benchmarks against a temporary fixture config and `target/release/datamile` binary after running `devenv shell -- build`.
- Run full project gates: `devenv shell -- lint`, `devenv shell -- tests`, and `devenv shell -- build`.

**Acceptance criteria:**
- [x] `hyperfine` is available inside `devenv shell`.
- [x] `./benchmarks/` contains working Fish (`hyperfine`) and Bun TypeScript (`/ws`) scripts with no hardcoded personal library paths or library-specific manifest names, using the real warm cache. The smoke script uses a temporary fixture.
- [x] Warmup primes the OS page cache and the existing Datamile cache without wiping caches between timed iterations.
- [x] `devenv shell -- lint`, `devenv shell -- tests`, and `devenv shell -- build` all pass cleanly.
