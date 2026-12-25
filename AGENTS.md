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

No Rust, Bun, or Node tool is in the ambient PATH. Run every command through
`devenv shell -- <command>`. Use the CLI commands directly instead of one
wrapper script for a full gate. This keeps a scoped run cheap.

### Lints

Keep lints aggregated. Run all lint checks together at the end of a change and
before the final build. Do not leave out a language or a guard. While
iterating, scope one check to the touched crate or package.

Run these commands from the repository root:

```sh
devenv shell -- cargo fmt --all --check
devenv shell -- cargo clippy --workspace --all-targets -- --deny warnings
devenv shell -- bun --cwd interfaces/web-app run lint
devenv shell -- bun --cwd interfaces/web-app run format:check
devenv shell -- bun check -p benchmarks/tsconfig.json --no-script
devenv shell -- lint-guards
```

While iterating, scope clippy with
`devenv shell -- cargo clippy -p <crate> --all-targets -- --deny warnings`.
The web lint script runs svelte-check, eslint, and stylelint. The format check
uses `bun fmt`. The benchmark check uses `bun check`. The `lint-guards` script
owns every custom `rg` rule for this repository and fails with a clear message.

### Format

Format at the end of a change, after all code edits and before the final build.
Run the raw formatters:

```sh
devenv shell -- cargo fmt --all
devenv shell -- bun --cwd interfaces/web-app run format
```

Do not format on every edit loop. After formatting, run the lint checks above.
The Rust formatter covers the workspace. The web formatter runs
`bun fmt src tests`.

### Tests

Keep tests scoped to the domain you changed. Do not run the whole test suite by
default.

- Rust crate: `devenv shell -- cargo test -p <crate>`
- Rust integration test: `devenv shell -- cargo test -p datamile-tests --test <name>`
- Web app file: `devenv shell -- bun --cwd interfaces/web-app test tests/path/to/file.test.ts`
- Web app group: `devenv shell -- bun --cwd interfaces/web-app test tests/library`
- Web app suite: `devenv shell -- bun --cwd interfaces/web-app run test`
- Web app client rune suite: `devenv shell -- bun --cwd interfaces/web-app run test:client`
- Python action: from the changed action directory, run
  `devenv shell -- python3 -m unittest discover -p 'test_*.py'`

### Type check

Run the fast type checks with the CLI:

```sh
devenv shell -- cargo check --workspace
devenv shell -- bun --cwd interfaces/web-app run check
devenv shell -- bun --cwd interfaces/web-app run lint:logic
```

While iterating, scope the Rust check with
`devenv shell -- cargo check -p <crate>`.

### Build

`devenv shell -- build` builds the artifacts and the web app. It runs no
checks. After all work is finalized, code is committed, and the lint checks
and scoped tests pass, run `devenv shell -- build`. This step is mandatory: a
finished change must leave a fresh build behind.

### Tooling decisions

- Bun 1.5.0 is installed through the inline `bun` override in `devenv.nix`.
- Web formatting uses `bun fmt` over `src` and `tests`.
- Benchmark type checks use `bun check`.
- Custom repository lint guards live in the `lint-guards` devenv script.
- Web tests live under `interfaces/web-app/tests` and mirror `src`. Shared
  fixtures and state resets live under `tests/support`.
- Web tests use the Svelte SSR preload in `tests/preload.ts`, configured in
  `bunfig.toml`.
- Type checks run as direct CLI commands. The build script remains the one
  artifact builder.
- Keep Vite, `@sveltejs/vite-plugin-svelte`, ESLint, stylelint, svelte-check,
  and `typescript`. Bun 1.5 has no production-ready replacement for Svelte
  build, HMR, lint, and component type checks.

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

Because the harnesses sit outside the workspace, the lint checks and scoped tests above do not see them. A research folder records how it was run, so a reader can reproduce the numbers without guessing the command.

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
