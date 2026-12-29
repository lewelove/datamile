# Issue tracker: local change specs and tickets

This repo does not use an external issue tracker (`gh` and remote tracker CLIs
are not used here). Change contracts live on the `specs` branch. Working tickets
are local files under `tickets/`. See `AGENTS.md` for the branch and worktree
setup and the `Change gate`.

## Layers

- `design/` on the design branch holds the target model of the whole codebase,
  including the crates, `interfaces/`, and `actions/`. Documents are grouped by
  area, for example `design/clients/web-app/view.md`. It has no status, no ticket
  links, and no current-code snapshots. Only a design change edits it.
- Code branches are the present: the codebase, its tests, `GLOSSARY.md`, user
  docs, and ADRs as they exist now.
- `specs/<change>.md` is the path from the present to the target for one
  domain. It records the design range it covers, states the problem in the code
  that exists now, and gives the chosen move toward the design,
  change-specific decisions, test seams, and out of scope. It points at the
  design sections it moves instead of copying the model. A spec is not limited
  to a design range change. A code or standards fix that needs no design
  decision carries `design range: none`, states the problem in the current
  code, and gives the chosen move without a design edit.
- `tickets/` is a local Git-ignored folder holding the `/to-tickets` work set
  for one or more selected specs: one file per vertical slice, numbered from
  `01` in dependency order.

The spec stays on the `specs` branch as the review reference until the user asks
to remove it; Git history keeps it after removal. Local ticket files are deleted
only after the change has landed and passed review. Do not create an
`implement.md`; the detailed agent-implementable model lives in `design/`.

## The flow and the skills

The normal flow moves in one direction:

1. Current code is the starting point.
2. A design session edits the target under `design/`.
3. The user pins a design head after design review.
4. `/to-spec` writes `specs/<change>.md` for that pinned range.
5. The user selects one or more specs.
6. `/to-tickets` writes local tickets for the selected specs. Several specs
   can share one ticket set when their changes have dependencies.
7. `/implement` lands code commits on a code branch, and `/code-review`
   checks them.
8. Landed code becomes the new starting point.

Design is the target. A spec states the move from present code to the pinned
design or from present code to an already settled design and standards target.
Tickets drive code changes and review. A spec with `design range: none` covers
a problem in current code that needs no design decision and no design edit.

- Modeling the future: update the target design document under `design/` for
  the target state. Edit the design worktree directly.
- Design review (`.pi/skills/design-review/SKILL.md`) checks the pinned design
  range for contradictions, missing contracts, stale names, and debt that a
  changed fact names or touches. Blockers return to design. Notes feed the
  spec or code. After a blocker fix, a closure review checks the closed
  blockers and the fix diff only.
- `/to-spec` synthesizes a design range and the codebase in its present state
  into `specs/<change>.md`. It does not interview. The pinned range runs from
  the last design commit a spec covered to the pinned head. The spec records
  that range as `design range: <base>..<head>`, is written once against the
  present state, may name target terms the glossary lacks, and maps them to the
  current terms. Every addition, change, and removal in the range belongs to a
  spec. When a range yields more than one spec, they share the range and each
  covers its own domain.
- `/to-spec` also writes a spec with `design range: none` when the change
  repairs code against the existing design, ADRs, or `CODING_STANDARDS.md` and
  needs no design decision. That spec describes the problem in the code that
  exists now and the chosen move. It needs no design edit and no pinned design
  range. Standards-only specs can sit beside specs that cover a design range.
- A rule deleted by the design diff orders a removal inside the spec's scope. A
  value the design never stated does not order a change.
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
- `/code-review` checks the diff against the selected spec or specs, the
  design, and the coding standards. It does not read local tickets. Run it after each ticket.
  The final review checks the whole change before landing.
- The review caller checks every smell-turned-blocker claim before acting on it. A smell
  blocker must include the concrete fix and proof that the fix reduces production lines.
  The caller reads the hunk and checks that proof itself. If the proof is false or missing,
  the caller treats the smell as a note and does not change code for it. Documented
  standard violations still block directly. Reviewers report only findings they can defend
  from the diff, and an uncertain smell is a note.

When implementation shows that the design is unclear, contradictory, or
impractical, stop and discuss the conflict with the user. Do not edit `design/`
to match the code. After the user decides, update `design/` on the design branch
before any spec change, then update the spec. When the target changes, return to
design, pin the new head, and update the spec after the design change. Code
updates follow the ticket flow. Code must not silently diverge from `design/`.

## When a skill says "fetch the relevant ticket"

For `tickets/<NN>-<slug>.md`:

1. Read the selected `specs/<change>.md` or specs and the `design/` sections
   they reference.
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
