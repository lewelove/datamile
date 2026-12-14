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
- `devenv shell -- build` — artifacts only: `cargo build --release` for `datamile` and the action binaries, refresh the `actions/` python symlinks, then the web app's `vite build`. It runs no checks; use `lint`, `check`, and `tests` for those.

Use `devenv shell -- lint` as the full suite before reporting work done. While iterating, scope clippy to one crate with `devenv shell -- cargo clippy -p <crate> --all-targets -- --deny warnings`, then finish with the full `lint`. If `lint` fails, fix the code. Do not relax the lint.

After all work is finalized (code committed, `lint` and `tests` pass), run
`devenv shell -- build`. This step is mandatory: you use the built binaries and
the built web app, so a finished change must leave a fresh build behind.

## Specs, notes, and exp branches

`specs/`, `notes/`, and `exp/` are three branches with no shared history with the code branches. They hold documents and experiment code, never product code. Each one is checked out as a git worktree (a second working directory that git links to the same repository) inside the repo root. The folder on disk is the branch.

The code branch ignores all three folders (see `.gitignore`). A commit on a code branch never includes a document or a harness. Each worktree keeps the full branch history, and you push it to `origin` like any other branch.

The branch root maps to the folder. A path in the branch is the same path inside the worktree folder.

`exp` is an **orphan** branch: it was created with `git worktree add --orphan -b exp exp`, so it has no parent commit and nothing to merge. After the first push it behaves like the other two.

### Set up the worktrees on a fresh clone

1. Clone the repo and go to its root.
2. Run `git fetch origin`.
3. Run `git worktree add --track -b specs specs origin/specs`.
4. Run `git worktree add --track -b notes notes origin/notes`.
5. Run `git worktree add --track -b exp exp origin/exp`.
6. Run `git worktree list` and make sure that four entries appear.

Steps 3 to 5 need the folder to be absent. If a plain copy of the files is already there, delete the folder first. Without `--track -b`, git leaves the worktree on a detached HEAD and you cannot commit to the branch.

### Work in a worktree

`git status` in the repo root does not show these folders. Run git inside the folder that owns the branch:

```fish
cd specs
git add path/to/file.md
git commit -m "docs(specs): ..."
git push origin specs
```

`cd notes` works the same way with the `notes` branch, and `cd exp` with the `exp` branch.

### Research harnesses in `exp`

A harness measures the real code, so it depends on the real crates by path and is not a member of the workspace. Two things follow.

- Every harness `Cargo.toml` needs an empty `[workspace]` table. Without it cargo walks up from `exp/` into the repo workspace and refuses to build.
- A harness builds offline, so it needs the workspace `Cargo.lock`. Copy it in rather than committing it; `exp/.gitignore` already ignores `Cargo.lock` and `target/`.

Because the harnesses sit outside the workspace, `devenv shell -- lint` and `devenv shell -- tests` do not see them. A research folder records how it was run, so a reader can reproduce the numbers without guessing the command.

### Rules

- Commit a document on the branch that owns its folder. Do not copy it into a code branch.
- Do not merge `specs`, `notes`, or `exp` into a code branch. They share no history with it, so a merge moves the whole document history into the code branch.
- Keep the `.gitignore` lines that name `specs/`, `notes/`, `exp/`, and `spec.md`. They keep the code branch clean.
- Run `git worktree remove specs` to drop a worktree and keep its branch. The same works for `notes` and `exp`.
- A finding is not a spec. `exp` records what was measured and what it suggests; a decision belongs in `specs` or in `docs/adr/`.

## Agent skills

### Inline documentation & comments

`/simple-english` is mandatory before writing or editing any inline documentation (`///`, `//!`) or inline code comments.

### Issue tracker

None configured yet; specs and runbooks live locally in `specs/`. See `docs/agents/issue-tracker.md` for the file layout, and `Specs and notes branches` above for the git setup.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.
