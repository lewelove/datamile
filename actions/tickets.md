## #1: [ ] Every resolved target reaches `run(ctx)`, in the order given

**What to build:**
Keep the one-run contract and prove it. A request's targets expand in place, in
the order they appear, and a bulk target expands in index order. The resolved
list reaches `ctx.targets` in that order, and `ActionTargets` returns the same
order with locks deduplicated by `(Media type, id)`.

An empty target list still runs the action once with no targets. A raised error
fails the whole request.

The target shape itself comes from `specs/target-definition`; this ticket is
about the order and the run count.

**Blocked by:** `specs/target-definition` ticket #1, which changes the target
shape that these targets are built from.

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `-t album -t film` reaches `ctx.targets` as every album, then every film.
- [ ] `-t album '<id>' -t album` reaches `ctx.targets` as that album, then the rest of the albums.
- [ ] Targets deduplicate by `(media, id, steps)`; two value targets on one entity with different steps both survive, and a target a broader one covers adds no second entry.
- [ ] An entity whose lock holds nothing at the target's `steps` still reaches `ctx.targets`, with `value = nil`.
- [ ] `run(ctx)` is called exactly once per request, whatever the target count.
- [ ] An empty target list calls `run(ctx)` once with `ctx.targets = {}`.
- [ ] A raised error fails the request and nothing is reported as success.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #2: [ ] The web app sends the new target shape

**What to build:**
Update the action payload to `{ "media": "album", "id": "<id>" }` and keep
`execute: true`. The `api.test.ts` body assertion follows the shape.

**Blocked by:** `specs/target-definition` ticket #1

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A click posts one target as `{ "media": "album", "id": "<id>" }` with `execute: true`.
- [ ] `bun run test` and `bun run lint` pass in the web app.

---

## #3: [ ] An action name is exact, with no dash rewrite

**What to build:**
Remove the `-` to `_` rewrite in the CLI, so a name with a dash fails as an
unknown action instead of silently reaching a different one. The declaration
rule already accepts only `[a-z0-9_]+`.

**Blocked by:** None.

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `datamile x open-terminal` fails with an unknown action, not `open_terminal`.
- [ ] The CLI sends the name exactly as typed.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
