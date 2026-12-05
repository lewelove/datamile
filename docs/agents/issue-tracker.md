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
2. Run `/code-review` after each ticket.
3. Check `Scope & Acceptance Criteria` in `tickets.md`.
4. Finally mark `## #X: [x]` in `specs/<feature>/tickets.md`.

Run format, check, and scoped tests often; run full green gate only at the very end of the last ticket.

### Review agents

`/code-review` runs the `review-standards` and `review-spec` subagents.

Treat `/code-review` results that hurt (or contradict) natural tickets flow (while you move from one to another) as noise (apply judgment). Pay much closer attention to review findings when finalizing the spec / last ticket.
