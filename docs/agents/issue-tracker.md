# Issue tracker: local change specs and tickets

This repo does not use an external issue tracker (`gh` and remote tracker CLIs
are not used here). Change contracts live on the `specs` branch. Working tickets
are local files under `tickets/`. See `AGENTS.md` for the branch and worktree
setup and the `Change gate`.

## Layers

- Code branches are the present: the codebase, its tests, `GLOSSARY.md`, user
  docs, and ADRs as they exist now.
- `specs/<change>.md` is the contract for one change. It states the problem in
  the code that exists now, the chosen move, change-specific decisions, test
  seams, and out of scope. It is written once against the present state and
  may name terms the glossary lacks, mapped to the current terms.
- `tickets/` is a local Git-ignored folder holding the `/to-tickets` work set
  for one or more selected specs: one file per vertical slice, numbered from
  `01` in dependency order.

The spec stays on the `specs` branch as the review reference until the user asks
to remove it; Git history keeps it after removal. Local ticket files are deleted
only after the change has landed and passed review. Do not create an
`implement.md`.

## The flow and the skills

The normal flow moves in one direction:

1. Current code is the starting point.
2. `/to-spec` writes `specs/<change>.md` for the chosen change.
3. The user selects one or more specs.
4. `/to-tickets` writes local tickets for the selected specs. Several specs
   can share one ticket set when their changes have dependencies.
5. `/implement` lands code commits on a code branch, and `/code-review`
   checks them.
6. Landed code becomes the new starting point.

Tickets drive code changes and review.

- `/to-spec` synthesizes the current conversation and the codebase in its
  present state into `specs/<change>.md`. It does not interview. The spec is
  written once against the present code and may name terms the glossary lacks,
  mapped to the current terms. When one change yields more than one spec, each
  covers its own domain.
- `/to-tickets`: the user selects one or more specs under `specs/` and runs
  the skill. The skill quizzes the user, then writes one local file per
  vertical slice in dependency order: `tickets/01-<slug>.md` through
  `tickets/<NN>-<slug>.md`. Tickets for several selected specs can be written
  together in one dependency order. Reading the code is required. Use the
  `/to-tickets` local template.
- `/implement` works one ready ticket on a code branch in a fresh context.
  Every ticket follows `CODING_STANDARDS.md`, writes failing tests first, and
  closes with `/code-review`. `/implement-spec` may work the full ticket
  frontier when requested.
- `/code-review` checks the diff against the selected spec or specs and the
  coding standards. It does not read local tickets. Run it after each ticket.
  The final review checks the whole change before landing.
- The review caller checks every smell-turned-blocker claim before acting on it. A smell
  blocker must include the concrete fix and proof that the fix reduces production lines.
  The caller reads the hunk and checks that proof itself. If the proof is false or missing,
  the caller treats the smell as a note and does not change code for it. Documented
  standard violations still block directly. Reviewers report only findings they can defend
  from the diff, and an uncertain smell is a note.

When implementation shows that the spec is unclear, contradictory, or
impractical, stop and discuss the conflict with the user. After the user
decides, update the spec before the next code change. Code updates follow the
ticket flow. Code must not silently diverge from the selected spec.

## When a skill says "fetch the relevant ticket"

For `tickets/<NN>-<slug>.md`:

1. Read the selected `specs/<change>.md` or specs.
2. Read the local ticket file.
3. Check that every `Blocked by:` dependency is done before starting.

`Blocked by:` names local ticket numbers or titles. Ticket numbers belong to one
work set only.

## When a skill says "publish to the issue tracker"

`/to-spec` writes `specs/<change>.md` on the `specs` branch. `/to-tickets`
writes local ticket files under `tickets/`, which is ignored by Git. Do not
create remote issues, ticket branches, or ticket worktrees.

## Ticket shape

Use the `/to-tickets` local template: `# <NN>: <title>`, `What to build`,
`Blocked by`, `Status`, and acceptance checkboxes. Avoid file paths and code
snippets. Mark done in the local file only. No ticket changes are committed.

## Implementation and landing gate

Every ticket follows `CODING_STANDARDS.md` and the values in `AGENTS.md`:

1. Write failing tests first and observe them failing.
2. Run `/code-review` after the ticket.
3. Mark the local ticket done after its acceptance criteria pass.
4. Follow the `AGENTS.md` `Change gate`. Run all its lint checks between
   tickets. Run scoped checks often while you work.

Treat `/code-review` findings that contradict the natural ticket flow as noise
while moving between tickets. Weigh them fully when finalizing the spec and the
last ticket.

Code commits describe the real change and never cite ticket numbers. The
landing commit on the code branch updates `GLOSSARY.md` for any changed term,
the user docs, and the ADRs. Delete local ticket files only after the change has
landed and passed review. Remove `specs/<change>.md` on the `specs` branch only
when the user asks.
