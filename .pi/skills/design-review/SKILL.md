---
name: design-review
description: Review design changes for contradictions, missing decisions, external contract gaps, and owner/seam gaps. Use before `/to-spec` after design edits.
---

# Design review

Owns design review. Content boundaries live in `design/README.md`; spec and
ticket flow lives in `docs/agents/issue-tracker.md`.

## Inputs

- The total range diff on `design/` from the base commit to the head commit.
- The current text of every changed design document.
- Directly referenced design documents.
- The base commit, supplied by the user.

Extract the total range diff into a file under `/tmp` before review starts,
for example `/tmp/design-range.diff`. Keep that file as the shared input for
every reviewer. Do not paste a different diff into each reviewer prompt.

Design text is the decision record. Do not pass the codebase as a required
review input. Current code can differ from the target design, so a reviewer
does not use it to decide a finding.

## Rules

- Report findings in the changed documents, their direct references, and any
  design document that names a changed or deleted identifier.
- Every review uses the total range diff from the fixed base commit to the
  current head. All commits since the base are read as one diff. Never scope a
  review to the latest commit or to a subset of the range commits.
- Use `design/README.md` for the contract definition, what stays out of design,
  and implementation seam names. Do not restate those boundaries here.
- A blocker must meet one test:
  - two changed or directly referenced documents contradict, or one changed
    document contradicts itself;
  - a deleted rule has no replacement and no other changed rule covers its
    behavior;
  - a retired or deleted name still appears in a design document;
  - documented caller-visible behavior is unclear or missing;
  - two reasonable external callers or independent implementations would
    disagree on an observable result;
  - an owner or seam is missing, including a new type, function, module, or
    crate dependency that crosses a seam and has no name in design.

Forbidden findings:

- local algorithms, helper names, and test harnesses;
- error message prose;
- a row without `file:line` or a concrete fix.

## Reviewers

Spawn `explorer` subagents in parallel to gather data. Start all three at once.
Split them by review focus. Give each explorer the base commit, the extracted
range diff file path, the current text of the changed documents, directly
referenced documents, and one review focus:

- consistency and ownership: contradictions, conflicting decisions, missing or
  duplicate owners and seams, broken references;
- external contracts: wire, config, CLI, Lua, and file formats, validation,
  caller-visible ordering, and error identifiers;
- diff completeness and references: deleted rules, stale names across
  `design/`, and limits in other documents that depend on changed sections.

Each explorer returns candidate findings. You assess the gathered data,
deduplicate findings across explorers, and apply judgment to decide which
findings are real blockers. Present the real blockers to the user. Notes are not
blockers, but they may provide useful data for `/to-spec`. Assess them
separately.

## Output

Classes:

- **blocker**: meets one blocker test in Rules.
- **spec-note**: belongs in the change spec, trade-offs, or test seams.
- **code-note**: belongs in implementation or tickets.

Split the real blockers into two groups. Present both groups even when one is
empty.

### Which I can close with no decisions

Use this group for blockers that have one correct fix from the design rules
and the user's stated requirement. Do not add a concrete example. Present each
blocker as a numbered item in this shape:

| Finding | Why is it a real blocker |
| --- | --- |
| file:line and added, changed, or deleted. For a deleted rule, quote the deleted text from the range diff and name the file. | the blocker test from Rules that it meets. |

Fix: the one concrete change that closes it.

### Which require a decision from you

Use this group for blockers where more than one fix is reasonable and the
choice changes observable behavior, contracts, or ownership. Present each
blocker as a numbered item in this shape:

| Finding | Why it is a real blocker |
| --- | --- |
| file:line and added, changed, or deleted. For a deleted rule, quote the deleted text from the range diff and name the file. | the blocker test from Rules that it meets. |

Options:

- Option A - <short name>:
  Code example: <concrete wire, CLI, config, or type example>.
  Behavior example: <what the caller or user sees>.
- Option B - <short name>:
  Code example: <concrete wire, CLI, config, or type example>.
  Behavior example: <what the caller or user sees>.

Recommendation: <option> because <short reason>.

Do not edit the design to close a decision blocker until the user picks an
option. Wait for the user's choice.

Report spec notes and code notes separately. They are not blockers.

Blockers return to design edits. Spec and code notes go to the spec or tickets.
A review round ends when its findings are classified. After a blocker fix, run
one closure review that checks the closed blockers against the total range diff
only. Do not start a new audit of unchanged text. The design is ready for
`/to-spec` when no blocker remains and every deleted line in the range is either
replaced by a target rule or recorded as an intended removal. Design edits may
be reviewed again while the design is changing. Freezing the design for
`/to-spec` is the user's decision.
