# Issue tracker: local change specs and tickets

This repo does not use an external issue tracker (`gh` and remote tracker CLIs
are not used here). Change contracts live on the `specs` branch. Working tickets
are local files under `tickets/`. See `AGENTS.md` for the workflow mental model
and the worktree setup.

## Layers

- `design/` on the design branch holds the target model of the whole codebase,
  including the crates, `interfaces/`, and `actions/`. Documents are grouped by
  area, for example `design/clients/web-app/view.md`. It has no status, no ticket
  links, and no current-code snapshots. Only a design change edits it.
- Code branches are the present: the codebase, its tests, `GLOSSARY.md`, user
  docs, and ADRs as they exist now.
- `specs/<change>/spec.md` is the path from the present to the target for one
  change: the problem in the code that exists now, the chosen move toward the
  design, change-specific decisions, test seams, and out of scope. It points at
  the design sections it moves instead of copying the model.
- `tickets/` is a local Git-ignored folder holding the `/to-tickets` work set
  for one picked spec: one file per vertical slice, numbered from `01` in
  dependency order.

The spec stays on the `specs` branch as the review reference until the user asks
to remove it. Local ticket files are deleted only after the change has landed
and passed review. Do not create an `implement.md`; the detailed
agent-implementable model lives in `design/`.

## The flow and the skills

The flow is discussion, then design, then spec, then tickets, then code. The
discussion settles the target. A design change commits on the `design` branch
before any spec describes it. The spec states the concrete path from the
present code to that design. `/to-tickets` turns the picked spec into a local
ticket set. Tickets drive code changes and review.

- Modeling the future: update the target design document under `design/` for
  the target state. Edit the design worktree directly.
- `/to-spec` turns the conversation, the design, and the current code into
  `specs/<change>/spec.md`. The spec is written once against the present state.
  It may name target terms the glossary does not have yet, and maps them to the
  current terms.
- `/to-tickets`: the user picks one spec under `specs/` and runs the skill. The
  skill quizzes the user, then writes one local file per vertical slice in
  dependency order: `tickets/01-<slug>.md` through `tickets/<NN>-<slug>.md`.
  Reading the code is required. Use the `/to-tickets` local template.
- `/implement-spec` works the ticket frontier on a code branch. Every ticket
  follows `CODING_STANDARDS.md` and writes failing tests first.
- `/code-review` checks the diff against the picked spec, the design, and the
  coding standards. It does not read local tickets. Run it after each ticket.
  The final review checks the whole change before landing.

When implementation shows that the design is unclear, contradictory, or
impractical, stop and discuss the conflict with the user. Do not edit `design/`
to match the code. After the user decides, update `design/` on the design branch
before any spec change, then update the spec. Code updates follow the ticket
flow. Code must not silently diverge from `design/`.

## When a skill says "fetch the relevant ticket"

For `tickets/<NN>-<slug>.md`:

1. Read the picked `specs/<change>/spec.md` and the `design/` sections it
   references.
2. Read the local ticket file.
3. Check that every `Blocked by:` dependency is done before starting.

`Blocked by:` names local ticket numbers or titles. Ticket numbers belong to one
work set only.

## When a skill says "publish to the issue tracker"

`/to-spec` writes `specs/<change>/spec.md` on the `specs` branch. `/to-tickets`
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
4. Run format, check, and scoped tests while iterating. After the last ticket,
   run the aggregated lint checks and the scoped tests from `AGENTS.md`, not per
   ticket, then `devenv shell -- build`.

Treat `/code-review` findings that contradict the natural ticket flow as noise
while moving between tickets. Weigh them fully when finalizing the spec and the
last ticket.

Code commits describe the real change and never cite ticket numbers. The
landing commit on the code branch updates `GLOSSARY.md` for any changed term,
the user docs, and the ADRs. Delete local ticket files only after the change has
landed and passed review. Remove `specs/<change>/` on the `specs` branch only
when the user asks.
