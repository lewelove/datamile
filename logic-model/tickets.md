## #1: [ ] A sort key carries its own identity

**What to build:**
Every sort result becomes a tuple, and the engine appends the **Entity**'s
**Media type** and id to it. `nil` becomes a single `Null` slot, so a keyless
**Entity** stays last. The comparator compares finished tuples only: the
per-comparison id lookup and the natural-order id compare are deleted.

An Order and a Shelf sort keep taking one target for now; this ticket changes
only the key, not how a unit declares what it reads.

**Blocked by:** None. This is independent of the target model and is worth
landing first, because it removes the tiebreak step and makes the order a
function of the data alone.

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] Two entities with equal hook keys are ordered by id, in natural order.
- [ ] An entity whose hook returns `nil` sorts last.
- [ ] A tuple key sorts element by element, then by the appended identity.
- [ ] The order is identical after a recompile that changes the internal uids.
- [ ] No comparator path looks an id up or calls a natural-order compare on it.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #2: [ ] Targets replace `media`, and the loader checks them

**What to build:**
Every Logic unit declares `targets`: a path string or a list of path strings.
The first segment is the **Media type**, so `media` goes away and the manifest
derives its **Media types** from the targets. A Shelf declares `sort_targets`
when it also has a `sort`, and a one-target Shelf uses that target for both
hooks.

The loader rejects: no targets, a path that does not parse, a path that does not
resolve against the schema, an Order or Shelf `sort` with more than one target,
and duplicate paths in one unit. Each message names the unit and the path.

Evaluation still decodes the whole **Lock** at this point; the hook receives the
value at its target, but nothing is projected yet.

**Blocked by:** `#1`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A unit with no targets fails the load, naming the unit.
- [ ] A path with an unknown media type, section, tag, object or node fails the load, naming the path.
- [ ] An Order with two targets fails the load, and the message says an order produces one key per entity.
- [ ] A Shelf with several match targets and a `sort` without `sort_targets` fails the load.
- [ ] The manifest's **Media types** for a unit are the first segments of its targets.
- [ ] The hook receives the value at its target, and `nil` when the **Lock** does not hold it.
- [ ] `GLOSSARY.md` matches the code for every term this ticket changes.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #3: [ ] Strict return contracts and one run per target

**What to build:**
Each run's return value is checked against the unit's contract, in the Lua logic
layer, and a wrong shape is an error naming the unit, the target and the type it
received.

- `match`: `true`, `false` or `nil`.
- `select`: a table of string keys with boolean values, or `nil`.
- `sort`: a string, a number, a homogeneous list of them, or `nil`.

Each run contributes on its own: a `true` inserts the uid, a bucket name inserts
the uid into that bucket, a key writes the entity's key. No combining.

**Blocked by:** `#2`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `match` returning a string, number or table is an error naming the unit and the target.
- [ ] `select` returning a scalar is an error; a set with `false` values contributes nothing for those names.
- [ ] `sort` returning a mixed list is an error; a list of strings and a list of numbers both sort.
- [ ] Two targets on a Filter both run, and either `true` adds the entity.
- [ ] Two targets on a Grouper contribute to the same bucket once, not twice.
- [ ] A throwing hook fails that entity alone and is logged.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #4: [ ] Projection: build only the declared paths

**What to build:**
Decode each **Lock** into the union of every target path declared for its
**Media type**, in one JSON walk, and nothing else. Each run reads its value from
that projection. Cache the projection by `(Lock text, Media type, sorted path
set)` so a pass that changes only a hook body reuses it.

A **Media type** whose units include one root target keeps a full decode, and
that is correct, not a bug.

**Blocked by:** `#3`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A **Lock** is walked once per entity per pass, whatever the number of targets.
- [ ] An entity whose **Lock** text and path set are unchanged costs no decode on the next pass.
- [ ] A changed path set rebuilds the projection; a changed hook body does not.
- [ ] A media type with a root target still evaluates every unit correctly.
- [ ] The benchmark report beside this spec records the before and after pass times.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #5: [ ] A request target is a path plus an optional id

**What to build:**
The CLI and the wire carry `{ path, id? }`. `-t PATH [ID]`, repeatable:
`-t album` is every album, `-t album 'Artist - Album'` is one. A request with no
target is an error. A bare id is not expressible, because a target always names
its **Media type** first.

**Blocked by:** `#2`, and a decision on how many targets one action call
receives. Bulk targets change the action contract from one `ctx` to one call per
target or a batch, and that choice must be made before this ticket starts.

**Status:** blocked

**Acceptance criteria:**
- [ ] `-t album` resolves to every album of that media type.
- [ ] `-t album 'Artist - Album'` resolves to that one entity.
- [ ] A request with no target fails with a message that says a target is required.
- [ ] A path whose first segment is not a declared media type fails before anything runs.
- [ ] The action contract for a bulk target set is the one the decision chose.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
