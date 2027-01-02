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
wrapper script for a full gate. This keeps a scoped run cheap. While
iterating, scope one check to the touched crate or package.

### Change gate

Before finishing a change:

1. Format the changed code.
2. Run all lint checks together. Do not leave out a language or a guard.
3. Run the scoped tests.
4. Commit the change.
5. Run `devenv shell -- build`.

A finished change leaves a fresh build behind.

### Lints

Run these commands from the repository root:

```sh
devenv shell -- cargo fmt --all --check
devenv shell -- cargo clippy --workspace --all-targets -- --deny warnings
devenv shell -- bun --cwd interfaces/web-app run lint
devenv shell -- bun --cwd interfaces/web-app run format:check
devenv shell -- bun check -p benchmarks/tsconfig.json --no-script
devenv shell -- lint-guards
```

Scoped clippy for one crate:
`devenv shell -- cargo clippy -p <crate> --all-targets -- --deny warnings`.
The web lint script runs svelte-check, eslint, and stylelint. The format check
uses `bun fmt`. The benchmark check uses `bun check`. The `lint-guards` script
owns every custom `rg` rule for this repository and fails with a clear message.

### Format

Run the raw formatters:

```sh
devenv shell -- cargo fmt --all
devenv shell -- bun --cwd interfaces/web-app run format
```

Do not format on every edit loop. The Rust formatter covers the workspace. The
web formatter runs `bun fmt src tests`.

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

### Test layout

Every test file, test helper, and test fixture lives under a directory named
`tests`. This rule lets a tool select all tests with `**/tests/**` and all
production code with `!**/tests/**`.

- Rust unit tests: `src/foo/tests/mod.rs`, declared by `#[cfg(test)] mod tests;`
  in `foo.rs` or `foo/mod.rs`.
- Rust integration tests: `crates/<crate>/tests/<name>.rs`.
- Web tests: `interfaces/web-app/tests/**` mirror `src/**`.
- Python tests: `actions/python/<action>/tests/test_*.py`.
- `crates/datamile-tests/` is the test harness crate. Its whole tree is test
  code.
- A production file holds at most the `#[cfg(test)] mod tests;` declaration.
  Test bodies and fixtures live in the `tests` directory.

### Type check

Run the fast type checks with the CLI:

```sh
devenv shell -- cargo check --workspace
devenv shell -- bun --cwd interfaces/web-app run check
devenv shell -- bun --cwd interfaces/web-app run lint:logic
```

Scoped Rust check for one crate:
`devenv shell -- cargo check -p <crate>`.

### Build

`devenv shell -- build` builds the artifacts and the web app. It runs no
checks.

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

## Specs, notes, and exp

Current code shows what exists. Specs show the chosen move. Notes and
experiments record dated findings and how to rerun a measurement.

Change workflow and spec/ticket rules: `docs/agents/issue-tracker.md`.

`specs/`, `notes/`, and `exp/` are three branches with no shared history with
the code branches. They hold documents and experiment code, never product code.
Each one is a git worktree inside the repo root: the folder on disk is the
branch, and a path in the branch is the same path inside that folder.

The code branch ignores all three folders (see `.gitignore`). Each worktree
keeps the full branch history, and you push it to `origin` like any other
branch.

`exp` is an orphan branch created with `git worktree add --orphan -b exp exp`.
It has no parent commit, so there is nothing to merge. After the first push it
behaves like the other two.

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

Run the same git commands inside any other worktree folder.

### Research harnesses in `exp`

A harness measures the real code, so it depends on the real crates by path and is not a member of the workspace. Two things follow.

- Every harness `Cargo.toml` needs an empty `[workspace]` table. Without it cargo walks up from `exp/` into the repo workspace and refuses to build.
- A harness builds offline, so it needs the workspace `Cargo.lock`. Copy it in rather than committing it; `exp/.gitignore` already ignores `Cargo.lock` and `target/`.

Because the harnesses sit outside the workspace, the lint checks and scoped
tests above do not see them.

### Rules

- Commit a document on the branch that owns its folder. Never commit a document
  or harness to a code branch.
- Do not merge `specs`, `notes`, or `exp` into a code branch.
- Keep the `.gitignore` lines that name `specs/`, `notes/`, and `exp/`. They
  keep the code branch clean.
- Run `git worktree remove <name>` to drop a worktree and keep its branch.
- Put a durable decision in `docs/adr/`, and a change decision in its change
  spec.
- A spec states the problem in the current code, the chosen move, and the
  boundaries. A code or standards fix uses the same spec form.

## Agent skills

### Inline documentation & comments

`/simple-english` is mandatory before writing or editing any inline documentation (`///`, `//!`) or inline code comments.

### Domain docs

Single-context (`GLOSSARY.md` and `docs/adr/` at repo root). See `docs/agents/domain.md`.
