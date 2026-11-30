# Issue tracker: None (local specs only)

This repo does not use an external issue tracker (`gh` and remote tracker CLIs are not used here).

## Conventions

Each planned feature under `specs/<feature>/` uses up to three files:

- `specs/<feature>/spec.md` — What & why: problem statement, user stories, design decisions, testing seams, and out-of-scope.
- `specs/<feature>/implement.md` — Technical blueprint: exact files, signatures, schemas, data flows, and edge cases.
- `specs/<feature>/tickets.md` — Ordered, compilable implementation slices (`## #1: [ ] ...`, `## #2: [x] ...`) referencing `implement.md` with per-slice scope, TDD tests, blockers, and acceptance criteria.

## When a skill says "fetch the relevant ticket"

For `<feature> #X` (for example `/implement image #2`):

1. Read `specs/<feature>/tickets.md` and locate `## #X`.
2. Read `specs/<feature>/spec.md` and `specs/<feature>/implement.md` (if present).
3. Verify any `Blocked by:` / `Requires:` dependencies (within the feature or across `specs/`) are marked `[x]` or already landed in code before starting.

If no `<feature>` or `#X` was provided, check `specs/` or ask the user.

## When a skill says "publish to the issue tracker"

Write tickets locally to `specs/<feature>/tickets.md` (and `specs/<feature>/implement.md` when separating technical blueprint details from `spec.md`). Do not create remote issues.

## Implementation & Completion Gate

Every ticket `#X` follows `CODING_STANDARDS.md`:

1. Write failing tests first (TDD) and observe them failing.
2. Implement the slice so the entire workspace compiles with zero warnings.
3. Run `devenv shell -- format`, `devenv shell -- lint`, and `devenv shell -- tests` until all pass.
4. Mark `## #X: [x]` in `specs/<feature>/tickets.md`.

