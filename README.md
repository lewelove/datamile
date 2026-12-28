# Design

This folder states the technical requirements for the whole codebase: the
crates, `interfaces/`, and `actions/`. A design document is a build target. An
implementer builds its part from the document alone and makes no product
decision of its own. A reviewer reads the code and the document and says
"matches" or "does not match".

Design states the target system in the present tense. Code that differs from a
design document is unfinished relative to the target.

## How design relates to the other documents

| Location | Holds | Answers |
| --- | --- | --- |
| `design/` | The target system | What must be true |
| `docs/generated/` | Reading material for a user | How to use it |
| `docs/adr/` | Numbered decisions | Why we chose this |
| `specs/` | One domain move from today's code to design | What moves now |
| `notes/`, `exp/` | Dated findings and measurements | What we measured |

A design document never mentions a build status, a plan, a retired name, or a
former shape. A target the code lacks reads exactly like any other requirement.
A spec names the movement from today's code to the design.

## Document shape

Every design document has this shape:

```
# Title

Owns: one line naming the subject of this document.
Code homes: <path>, <path>

<body>

## Boundaries
```

- The header block comes first, directly under the title.
- `Owns:` is one line. It names what this document owns.
- `Code homes:` lists the paths this document targets. One path, or more on
  one line separated by commas.
- The body holds sections in any order.
- `## Boundaries` is the last section. It names the documents that own the
  adjacent parts, and what this document owns.
- Every path inside a design document is relative to `design/`, for example
  `engine/view.md`.

## Rules

1. **One owner per fact.** The document that defines a shape owns it. Every
   other document names the path and links to the owner.
2. **Present tense, target state.** Write "the server sends", not "the server
   will send". Write the target as a fact. A requirement holds for the target
   system whether or not the code has it yet.
3. **Positive statements.** State what the thing is: purpose, shape, inputs,
   outputs, invariants, and behavior. A prohibition is allowed where it
   constrains behavior at a boundary, for example "a hook cannot change the
   value another run receives". State the positive rule next to it wherever one
   exists. Never name a retired route, a former field, or a build status.
4. **Exact contracts.** Pin every contract from "What is a contract" byte for
   byte: wire frames and messages, route paths, status codes and error body
   keys, snapshot keys, file formats on disk (Lock, instance file, cache
   layout), configuration DSL names and fields, CLI commands and flags, Lua API
   names with argument and return shapes.
5. **Exact rules.** Pin these exactly, independent of code shape: order, dedup,
   tie-breaks, validation conditions, which error fires first, failure
   behavior, atomicity, state ownership, precedence, and missing-data rules.
6. **Implementation shape is an owner seam.** Design names the module layout
   inside a crate (which module owns what), the names of types and functions
   that cross a module seam or that a lint or DAG guard sees, the dependency
   direction between crates and modules, and any data structure choice that
   determines observable behavior. For example, a digest function called by two
   crates has one name in design. Field names of a record that crosses a
   boundary belong to its contract. Local flow, algorithms, helper names, and
   line-level code stay out; see "Out of design".
7. **Measured numbers go elsewhere.** A constant that a caller observes or
   that guards behavior is a requirement, such as the 16 open View cap or the
   `2^53 - 1` index limit. A measured cost (timing, size, gate constant from a
   run) lives in `exp/` or `notes/` with a date. Design states the rule that
   consumes the measurement.
8. **Errors.** Fix the status, the JSON keys of the body, and which identifier
   the message names, such as the field path, the Media type, or both Targets.
   The message prose is free. Tests assert the status and the named
   identifiers.
9. **Examples are required.** Every abstract rule carries a concrete example.
   JSON wire bodies and Lua declaration or configuration snippets show the
   contract shape. Rust appears as type and function signatures only, never as
   function bodies.
10. **Rationale stays small.** One short "because" sentence is allowed inline
    where a rule would otherwise look arbitrary. A trade-off study goes to an
    ADR, and the document names it. A document does not argue its rules at
    length.
11. **Changed-fact debt is in scope.** Debt that a changed fact names or
    touches is part of the change and blocks the session until the change
    fixes that debt.

## What is a contract

Design states a fact when another process, client, config author, Lua author, or
an independent implementation that does not share the owner code must produce,
parse, or rely on it.

- Accepted values, grammar, validation conditions, and the error identifier
  that fires are contract when a config or Lua author can supply the value.
- A value computed by both sides through one shared owner states the owner,
  inputs, and observable equality in design; its algorithm or encoding stays in
  code.
- Caller-visible completion, failure, and close behavior are contract. Internal
  drain order, retry loops, and task choreography stay in code or spec.

## Out of design

These belong to the spec or code:

- local algorithms, loop order, state-machine mechanics, retry and drain steps;
- helper names, private fields, internal type layouts;
- test harnesses, fixtures, and run counts;
- error message prose when only the identifier is contract;
- migration steps, rejected alternatives, accepted trade-offs, and out-of-scope
  items;
- pre-existing design debt that no changed fact names or depends on.

Design states what must be true for a caller or reviewer. Code names, local
flow, and test mechanics live where they are implemented.

## Changing design

- Only a design change edits `design/`. The change is a commit on the `design`
  branch.
- A design session is a range of commits on `design/` since the last design
  commit a spec covered. `/to-spec` reads the total diff of that range. Commit
  as you work; the range is read as a whole, not one commit at a time.
- A design session ends at a commit pinned by the user after design review.
  `/to-spec` uses that pinned range. If implementation changes a target fact,
  reopen design, re-pin it, and close review before continuing.
- Replace a changed rule in place. Do not write history, a "previously" note,
  or a retired name. Delete the old line. The deleted line is the record that
  the target removed that rule; `/to-spec` reads it as a removal order.
- Update every document that states the same fact or links to the changed
  section in the same session. The session ends with no stale mention in
  `design/`.
- When implementation shows that the design is unclear, contradictory, or
  impractical, stop and discuss the conflict with the user. Do not edit design
  to match the implementation.
- A gap row in the map below names a code home with no owner document yet. A gap
  is closed by writing the document. A topic whose target is not decided does
  not belong here and gets no row.

## Code-home map

Every code home in the repository has one row. The owner column lists the
documents whose `Code homes:` line names that home. `gap` marks a code home
with no owner document yet. `none` marks a code home with no behavior of its
own.

| Code home | Owner documents |
| --- | --- |
| `crates/datamile` | `clients/cli.md`, `clients/interfaces.md`, `config/actions.md`, `wire/control.md` |
| `crates/datamile-cache` | `library/storage.md` |
| `crates/datamile-domain` | `model/locator.md`, `model/locations.md`, `library/discovery.md`, `library/compile.md`, `library/images.md`, `engine/logic.md`, `engine/runtime.md`, `engine/update.md`, `config/actions.md`, `config/config.md`, `playback/playback.md`, `wire/control.md` |
| `crates/datamile-fs` | `library/storage.md` |
| `crates/datamile-images` | `library/images.md` |
| `crates/datamile-lock` | `model/lock.md`, `model/locator.md`, `model/locations.md` |
| `crates/datamile-logic` | `engine/logic.md`, `engine/runtime.md`, `engine/view.md`, `model/locations.md`, `config/presets.md` |
| `crates/datamile-mpd` | `playback/playback.md`, `playback/mpd.md` |
| `crates/datamile-server` | `wire/http.md`, `wire/ws.md`, `wire/system.md`, `wire/control.md`, `engine/view.md`, `engine/update.md`, `engine/runtime.md`, `model/locations.md`, `library/images.md`, `config/actions.md`, `config/presets.md`, `playback/playback.md`, `playback/mpd.md` |
| `crates/datamile-stdlib` | `config/stdlib.md` |
| `crates/datamile-tests` | none |
| `interfaces/web-app` | `clients/web-app/view.md`, `clients/web-app/ui.md`, `clients/interfaces.md` |
| `actions/python` | `actions/programs.md` |
| `actions/rust` | `actions/programs.md` |
| `actions/rust/libactions` | `actions/programs.md` |
