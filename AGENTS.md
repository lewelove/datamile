# AGENTS.md

Coding standards: see `CODING_STANDARDS.md`. All rules in `CODING_STANDARDS.md` are mandatory.

## Programming Values

When trade-offs arise across any language in this repository, optimize for:

1. **Cold-read comprehension over cleverness.** A newcomer opening a file cold should follow the flow top-to-bottom without decoding dense tricks or chasing behavior across layers.
2. **Elegance through subtraction.** Fewer concepts, fewer layers, and less code beat speculative abstractions and flexibility hooks.
3. **One canonical truth over accretion.** A single owner and complete replacement beat parallel code paths, shims, and copy-paste convenience.
4. **Loud correctness over silent resilience.** Validated boundaries and immediate contextual failure beat guessed defaults and hidden recovery.
5. **Deep ownership over thin glue.** Cohesive modules with strict one-way boundaries beat pass-through wrappers and cross-layer shortcuts.
6. **Direct code over boilerplate machinery.** Plain control flow and direct value matching beat manual trait state machines, micro-files, redundant DTOs, and synthetic tests; a cleanup refactor must shrink or simplify production code.

## Tooling

No Rust toolchain in the ambient PATH; always go through devenv. Everything below is a script in `devenv.nix`, run as `devenv shell -- <script>`.

- `devenv shell -- format` — `cargo fmt --all` over the workspace. Arguments pass through, so `devenv shell -- format --check` reports without rewriting.
- `devenv shell -- lint` — the full gate before reporting work done. Seven steps:
  1. `cargo fmt --all --check` — code must already be formatted.
  2. `cargo clippy --workspace --all-targets -- --deny warnings` — `all` and `pedantic` lints (with targeted cast and `implicit_hasher` allows), plus `cognitive_complexity`, `fn_params_excessive_bools`, `unwrap_used`, and `allow_attributes_without_reason` (every `#[allow]` needs `reason = "..."`).
  3. The web app's `bun run lint` (svelte-check, eslint, stylelint) and `bun run format:check` (prettier).
  4. `tsc --noEmit` over `benchmarks/tsconfig.json` for the benchmark scripts.
  5. An `rg` check that rejects any `fn get_*` in `crates/` or `actions/` — name getters after the value (`album_json`, not `get_album_json`).
  6. An `rg` check that rejects `#[allow(clippy::too_many_arguments)]` and `#[allow(clippy::cognitive_complexity)]` anywhere in `crates/` — split the function instead of suppressing the bound.
  7. DAG guards: `datamile-domain` must not depend on `datamile-server`, `datamile-cache` must not depend on `datamile-lock` or `walkdir`, `datamile-logic` must not depend on `mlua` or `datamile-domain`, and the deleted `trait MediaBackend` must not return. Two more guards keep the crate split honest: `datamile-domain` must not depend on `tokio` or mention `LogicEngine`, and `crates/` must have no plain `pub` field typed as `RwLock` or `Mutex` (crate-internal `pub(crate)` fields are allowed).
- `devenv shell -- check` — fast type check: `cargo check --workspace`, then the web app's `bun run check` (svelte-check) and `bun run lint:logic` (eslint).
- `devenv shell -- tests` — `cargo test --workspace`, then `bun run test` (bun unit tests) and `bun run lint` for the web app (svelte-check, eslint, stylelint).
- `devenv shell -- build` — artifacts only: `cargo build --release` for `datamile` and the action binaries, refresh the `actions/` python symlinks, then the web app's `vite build`. It runs no checks; use `lint`, `check` and `tests` for those.

Use `devenv shell -- lint` as the full suite before reporting work done. While iterating, scope clippy to one crate with `devenv shell -- cargo clippy -p <crate> --all-targets -- --deny warnings`, then finish with the full `lint`. If `lint` fails, fix the code. Do not relax the lint.

After all work is finalized (code committed, `lint` and `tests` pass), run
`devenv shell -- build`. This step is mandatory: you use the built binaries and
the built web app, so a finished change must leave a fresh build behind.

## Agent skills

### Inline documentation & comments

`/simple-english` is mandatory before writing or editing any inline documentation (`///`, `//!`) or inline code comments.

### Issue tracker

None configured yet; specs and runbooks live locally in `specs/`. See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.
