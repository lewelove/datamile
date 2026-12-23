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

## Design, specs, notes, and exp

Work is split by time.

Code branches are the present. They hold the codebase as it exists now, including its tests, `GLOSSARY.md`, user docs, and ADRs.

`design/` is the target model of the whole codebase. It holds the maintained plaintext model we intend to build, detailed enough for an agent to work from. It records the target state for every part of the repository, including the crates, `interfaces/`, and `actions/`. Only a design change edits it. A design document states what the thing is: its purpose, shape, fields, inputs, outputs, invariants, and behavior. It does not define the thing by what it lacks or what it replaced. It cross-references another document where a related concept is defined. `design/README.md` owns the document index and the coverage gap list.

`specs/` holds one folder per change with `spec.md`. The user picks one spec and runs `/to-tickets`. `tickets/` is a local Git-ignored folder holding that work set. Tickets stay until the change has landed and passed review. The spec stays as the review reference until the user asks to remove it. Specs describe actual differences between two concrete shapes, so they may name current fields, shapes, routes, and behavior that the change adds, changes, or removes.

`notes/` and `exp/` hold findings and measurements. They are records tied to the date and the code they were written against.

The gap between the code and `design/` is an actual difference, not stateful negation. The current code states what exists today. The design states the target shape. A spec states the concrete changes in that gap for its scope: additions, changes, and removals. A field that is absent from the design does not by itself order a change. The spec and tickets name the removal inside their scope.

A change lands when the code reaches the design for its scope. The spec stays as the review reference until the user asks to remove its `specs/<change>/` folder from the branch tip. Git history keeps it. A design document is not disposable. Edit it when the user agrees the target changes.

Code and design must agree when a change lands. Design is the target model, so it cannot be out of date with the code. Code that differs from design is unfinished relative to the target. When implementation shows that the design is unclear, contradictory, or impractical, stop and discuss the conflict with the user. Do not edit `design/` to match the implementation.

The work flow is discussion, then `design/`, then `specs/`, then `tickets/`, then code. The discussion settles the target. Commit the design change on the `design` branch before writing or updating any spec. The spec states the concrete change from the current code to that design. The user picks one spec and runs `/to-tickets` to write the local ticket set. Code changes follow the ticket workflow in `docs/agents/issue-tracker.md`. `GLOSSARY.md`, the user docs, and the ADRs move in the landing commit.

`design/`, `specs/`, `notes/`, and `exp/` are four branches with no shared history with the code branches. They hold documents and experiment code, never product code. Each one is checked out as a git worktree (a second working directory that git links to the same repository) inside the repo root. The folder on disk is the branch.

The code branch ignores all four folders (see `.gitignore`). A commit on a code branch never includes a document or a harness. Each worktree keeps the full branch history, and you push it to `origin` like any other branch.

The branch root maps to the folder. A path in the branch is the same path inside the worktree folder.

`design` and `exp` are orphan branches. `design` was created with `git worktree add --orphan -b design design`, and `exp` with the same command. Neither has a parent commit, so there is nothing to merge. After the first push each behaves like the other two.

### Set up the worktrees on a fresh clone

1. Clone the repo and go to its root.
2. Run `git fetch origin`.
3. Run `git worktree add --track -b design design origin/design`.
4. Run `git worktree add --track -b specs specs origin/specs`.
5. Run `git worktree add --track -b notes notes origin/notes`.
6. Run `git worktree add --track -b exp exp origin/exp`.
7. Run `git worktree list` and make sure that five entries appear.

Steps 3 to 6 need the folder to be absent. If a plain copy of the files is already there, delete the folder first. Without `--track -b`, git leaves the worktree on a detached HEAD and you cannot commit to the branch.

### Work in a worktree

`git status` in the repo root does not show these folders. Run git inside the folder that owns the branch:

```fish
cd design
git add path/to/file.md
git commit -m "docs(design): ..."
git push origin design
```

`cd specs` works the same way with the `specs` branch, and so do `cd notes` and `cd exp`.

### Research harnesses in `exp`

A harness measures the real code, so it depends on the real crates by path and is not a member of the workspace. Two things follow.

- Every harness `Cargo.toml` needs an empty `[workspace]` table. Without it cargo walks up from `exp/` into the repo workspace and refuses to build.
- A harness builds offline, so it needs the workspace `Cargo.lock`. Copy it in rather than committing it; `exp/.gitignore` already ignores `Cargo.lock` and `target/`.

Because the harnesses sit outside the workspace, `devenv shell -- lint` and `devenv shell -- tests` do not see them. A research folder records how it was run, so a reader can reproduce the numbers without guessing the command.

### Rules

- Commit a document on the branch that owns its folder. Do not copy it into a code branch.
- Do not merge `design`, `specs`, `notes`, or `exp` into a code branch. They share no history with it, so a merge moves the whole document history into the code branch.
- Keep the `.gitignore` lines that name `design/`, `specs/`, `notes/`, `exp/`, and `spec.md`. They keep the code branch clean.
- Run `git worktree remove design` to drop a worktree and keep its branch. The same works for `specs`, `notes`, and `exp`.
- A finding is not a spec. `exp` records what was measured and what it suggests. A durable design decision belongs in `design/` or `docs/adr/`. A change decision belongs in its change spec.

## Agent skills

### Inline documentation & comments

`/simple-english` is mandatory before writing or editing any inline documentation (`///`, `//!`) or inline code comments.

### Issue tracker

None configured yet; change specs and tickets live locally in `specs/<change>/`. See `docs/agents/issue-tracker.md` for the file layout and flow, and `Design, specs, notes, and exp` above for the git setup.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.
