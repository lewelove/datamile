## #1: [ ] A sort key carries its own identity

**What to build:**
Every sort result becomes a tuple, and the engine appends the **Entity**'s
**Media type** and id to it. `nil` becomes a single `Null` slot, so a keyless
**Entity** stays last. The comparator compares finished tuples only: the
per-comparison id lookup and the natural-order id compare are deleted.

An Order keeps taking one read for now; this ticket changes only the key, not
how a unit declares what it reads.

**Blocked by:** None. This is independent of the read model and is worth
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

## #2: [ ] Reads replace `media`, and the loader checks them

**What to build:**
Every Logic unit declares `reads`: a lock-rooted locator or a list of locators.
The locator's first segment is the **Media type**, so a separate `media` field
goes away and the manifest derives its **Media types** from the reads. The
loader validates every locator with the pure `expand_locator`, then checks the
media type and steps against the schema. An Order takes exactly one read.

The loader rejects: no reads, a locator that does not parse, a locator whose
media type or steps do not resolve against the schema, an Order with more than
one read, and duplicate locators in one unit. Each message names the unit and
the locator.

Evaluation still decodes the whole **Lock** at this point; the hook receives the
value at its read, but nothing is projected yet.

**Blocked by:** `#1`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A unit with no reads fails the load, naming the unit.
- [ ] A locator with an unknown media type, section, tag, object or node fails the load, naming the locator.
- [ ] An Order with two reads fails the load, and the message says an order produces one key per entity.
- [ ] The manifest's **Media types** for a unit are the first segments of its reads.
- [ ] The hook receives the value at its read, and `nil` when the **Lock** does not hold it.
- [ ] `GLOSSARY.md` matches the code for every term this ticket changes.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #3: [ ] Strict return contracts and one run per read

**What to build:**
Each run's return value is checked against the unit's contract, in the Lua logic
layer, and a wrong shape is an error naming the unit, the locator and the type it
received.

- `match`: `true`, `false` or `nil`.
- `select`: a table of string keys with boolean values, or `nil`.
- `sort`: a string, a number, a homogeneous list of them, or `nil`.

Each run contributes on its own: a `true` inserts the uid, a bucket name inserts
the uid into that bucket, a key writes the entity's key. No combining.

**Blocked by:** `#2`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `match` returning a string, number or table is an error naming the unit and the locator.
- [ ] `select` returning a scalar is an error; a set with `false` values contributes nothing for those names.
- [ ] `sort` returning a mixed list is an error; a list of strings and a list of numbers both sort.
- [ ] Two reads on a Filter both run, and either `true` adds the entity.
- [ ] Two reads on a Grouper contribute to the same bucket once, not twice.
- [ ] A throwing hook fails that entity alone and is logged.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #4: [ ] Projection: build only the declared locators

**What to build:**
Decode each **Lock** into the union of every locator declared for its **Media
type**, in one JSON walk, and nothing else. Each run reads its value from that
projection. Cache the projection by `(Lock text, Media type, sorted locator set)`
so a pass that changes only a hook body reuses it.

A **Media type** whose units include one read at the root keeps a full decode,
and that is correct, not a bug.

**Blocked by:** `#3`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A **Lock** is walked once per entity per pass, whatever the number of reads.
- [ ] An entity whose **Lock** text and locator set are unchanged costs no decode on the next pass.
- [ ] A changed locator set rebuilds the projection; a changed hook body does not.
- [ ] A media type with a root read still evaluates every unit correctly.
- [ ] The benchmark report beside this spec records the before and after pass times.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
