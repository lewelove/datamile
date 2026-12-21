# Tickets: api-x

Flow for `specs/logic-runtime` and `specs/api-x` together:

1. `specs/logic-runtime` #1: Bytecode chunks in the Entity index. No blockers.
2. `specs/logic-runtime` #2: Evaluation from chunks. Blocked by logic-runtime #1.
3. `specs/api-x` #1: The action target contract through domain, server, API, and CLI. Blocked by logic-runtime #1 and #2.
4. `specs/api-x` #2: The web app sends one action target object. Blocked by api-x #1.

Verification is batched. Run the scoped test command once per ticket. Run
`devenv shell -- lint` and `devenv shell -- tests` once after ticket 4, not per
ticket. Do not run `devenv shell -- build` during this flow.

Every ticket follows `CODING_STANDARDS.md` and the values in `AGENTS.md`: one
canonical owner, typed boundary parsing, no `get_*` names, no silent fallbacks,
and delete with the replacement.

## #1: [ ] The action target contract through domain, server, API, and CLI

Scope: An action target is `{ media, id, steps? }`. `media` and `id` are
required non-empty strings. `steps` is optional: omitted means `nil` in
`ctx.targets`, `[]` is an empty list, and `null` is a `400`. Unknown target and
request keys are a `400`. One `run(ctx)` call receives every target in
`ctx.targets`, in request order, with duplicates kept. Each entry is
`{ media, id, steps, lock, value }`. `lock` is the full Lock envelope and is
shared by every target of the same Entity in one request. `value` is
`d.get(lock[media], steps)` and is a reference into the shared lock table.
Omitted `steps` and `steps: []` give the whole Entity object. A non-empty
`steps` gives the value at that path or `nil` when the path does not land.

`POST /api/x` takes `{ name, targets?, options?, execute? }`. `targets` defaults
to an empty list, `options` accepts a list of strings or `null`, and `execute`
defaults to `true`. An unknown action is `404`. When `execute` is `true`, the
resolver loads and calls the Entity's full-lock bytecode chunk once per
distinct `(media, id)`, then runs the action once and answers
`{ "status": "ok" }` or `500` with the action error. When `execute` is `false`,
the resolver returns `{ locks, targets }` from `raw_json` with one lock per
distinct `(media, id)` in first-reference order, duplicate targets in request
order, `lock_index` pointing at the shared lock, and `steps` present only when
the request sent it. This path loads no bytecode and runs no Lua, and every
caller gets the same response with or without browser headers.

The CLI is `datamile x <NAME> [-t LOCATOR ID]... [-l FILE [LOCATOR]]... [--
OPTION...]`. `-t` uses `expand_locator` to split a lock-rooted locator into
`media` and `steps`. `-l` reads the Media type and id from the lock file and
fails before the request when a locator names another Media type. Repeated
flags keep their written order and duplicates. With neither flag, one lock in
the working directory is the target, none runs targetless, and several are
ambiguous. The CLI sends `execute: false`, builds the context targets from the
response, and runs the action once in its own process.

Blocked by: `specs/logic-runtime` #1 and #2

Spec: `specs/api-x/spec.md` sections 2 to 7 and 9, and Testing Decisions seams
1 to 3.

TDD tests (in `datamile-domain`, `datamile-server`, `datamile-tests`, and
`datamile` CLI tests):
- action context covers omitted `steps`, `steps: []`, and non-empty `steps`,
  the value modes, `nil` for a path that does not land, request order,
  duplicates, one shared `lock` reference per Entity, a fresh lock table per
  request, and `options` and `isatty`
- `POST /api/x` covers empty and value targets, `400` for a missing or empty
  media type, missing or empty id, `id: null`, `steps: null`, a malformed steps
  list, and an unknown field, `404` for an unknown action or id, `200` with the
  unwrapped Lock for `steps: []`, `200` with `value = nil` for a path that does
  not land, and `ActionTargets` on `execute: false` with deduplicated locks,
  duplicate targets in order, and shared `lock_index`
- `execute: false` returns the same response with `Origin` or `Sec-Fetch-Site`
  headers as without them
- an empty target list runs once with no targets
- the CLI covers `-t LOCATOR ID`, repeated targets in order and with
  duplicates, `-l` with and without a locator, the working directory fallback,
  `--` options, a path that does not land reaching the action as `nil`, a `-t`
  locator without an id failing, and a failed run exiting non-zero
- the config actions on `~/dotfiles` branch `datamile-presets` still read
  `target.lock[target.media]` and `d.get`, so they need no shape change or they
  are updated with the new shape

Acceptance criteria:
- [ ] every layer uses `{ media, id, steps? }`, and the old target key shape is
  gone
- [ ] one run receives every target in order with duplicates, a shared lock
  table per Entity, and `value = d.get(lock[media], steps)`
- [ ] `execute: true` uses the full-lock bytecode chunk once per distinct
  `(media, id)`, and `execute: false` uses `raw_json` with no Lua or bytecode
- [ ] request and target errors return the specified `400` or `404` statuses,
  and `execute: false` answers every caller the same way
- [ ] the CLI accepts the new flag order and resolves locators with
  `expand_locator`
- [ ] the scoped domain, server, integration, and CLI tests pass

Checks: `devenv shell -- cargo test -p datamile-domain -p datamile-server -p datamile-tests -p datamile` once.

## #2: [ ] The web app sends one action target object

Scope: The web app sends one target object per click with the steps the action
needs. The shape is `{ media, id, steps? }`, and `steps: []` is the default for
an action that works on the whole Entity. The old target key tuple is removed
from the client types.

Blocked by: #1

Spec: `specs/api-x/spec.md` section 8 and Testing Decisions seam 4.

TDD tests (bun tests in `interfaces/web-app`):
- the posted `POST /api/x` body carries `media`, `id`, `steps: []`, and
  `execute: true`
- the action helpers build one target object for one Entity, or no target when
  the id is missing
- the client types no longer name the old target key shape

Acceptance criteria:
- [ ] a click sends one `{ media, id, steps: [] }` target with `execute: true`
- [ ] the client has no old target key type or value
- [ ] the bun tests pass

Checks: `devenv shell -- bash -c 'cd interfaces/web-app && bun run test'` once.
