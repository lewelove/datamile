## #1: [ ] The View query in the engine

**What to build:**
One query that takes candidates, predicates and an order, and returns the ordered
targets. Candidates are the whole index or the given entity-level targets,
deduplicated by `(Media type, id)` in first-reference order. Predicates are
**Filter** names and pinned **Grouper** buckets, intersected as bitmaps. An
unknown **Filter**, **Grouper**, **Order**, a **Grouper** without a `key`, a
`filter` with a `key`, and a target path deeper than the media type are all
rejected with the field named.

The built-in `default` order is the identity order, and a declared **Order**
named `default` replaces it. The same for a declared **Filter** named `default`,
which must cover every declared **Media type** or fail the load.

**Blocked by:** `specs/target-definition` tickets #1 and #2, which give the
target shape and the resolution this query consumes.

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A View with no inputs returns every indexed **Entity** in identity order.
- [ ] Filters and pinned buckets intersect, and a predicate that does not cover a **Media type** contributes no entities for it.
- [ ] An unknown name is rejected and the message names the field.
- [ ] A declared `default` **Order** and `default` **Filter** replace the built-in behaviour.
- [ ] A target path deeper than the media type is rejected.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #2: [ ] Groups as positions, chained

**What to build:**
When `groupers` is requested, return `groups` as an ordered array of
`{ key, indices, groups? }`, where `indices` are 0-based, ascending positions in
the returned `targets`. Compute them by walking the ordered result once and
reading each **Entity**'s bucket names per **Grouper**. Omit empty groups. Keep
the **Grouper**'s own bucket order. Chained names nest in the requested order, and
every level's positions point at the top-level list.

**Blocked by:** `#1`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A single **Grouper** returns groups whose indices select the right targets and whose count is `indices.length`.
- [ ] An **Entity** in two buckets of one **Grouper** appears in both groups.
- [ ] Empty groups are omitted.
- [ ] `groupers = ["decade", "year"]` nests two levels, and every level's indices point at the top-level `targets`.
- [ ] The group order follows the **Grouper**, not the View order.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #3: [ ] Formatters, and `d.set`

**What to build:**
`d.formatter(name, { label?, format })`. `format(ctx)` receives the Action
context with `isatty` false and the View's ordered targets, and returns a string,
a number, a boolean or `nil`. Anything else, or a raised error, fails the request
with `500` naming the Formatter, and is logged. Several Formatters run over one
lock conversion. A Formatter declares no targets.

Also add `d.set(value)`: a scalar becomes `{ [value] = true }`, a list becomes
one entry per item, and `nil` or an empty value becomes `{}`.

**Blocked by:** `#1`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A Formatter returns a scalar and it appears under its name in `formatters`.
- [ ] A Formatter returning `nil` appears as `null`; an unrequested Formatter does not appear.
- [ ] A Formatter returning a table, or raising, fails the request with `500` naming it.
- [ ] Two Formatters in one request both run over the same ordered targets.
- [ ] `d.set` handles a string, a list, `nil` and an empty list.
- [ ] `GLOSSARY.md` gains **Formatter** and **Predicate** entries in this commit.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #4: [ ] `POST /api/view` replaces three WebSocket requests

**What to build:**
Add `POST /api/view` with the request and response in the spec. Remove
`VIEW_REQUEST`, `VIEW_DATA`, `GROUP_REQUEST`, `GROUP_RESULT`, `SHELF_REQUEST` and
`SHELF_DATA`. The manifest on `INIT` and `LOGIC_UPDATE` carries `filters`,
`groupers`, `orders` and `formatters`, and no longer carries `libraries`,
`cabinets` or precomputed shelf lists.

**Blocked by:** `#1`, `#2`, `#3`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] One request returns the list, the groups and the formatter values together.
- [ ] The sidebar from `groups` matches the returned `targets` by construction.
- [ ] The six WebSocket message types are gone and nothing references them.
- [ ] The manifest lists filters, groupers, orders and formatters, and no libraries, cabinets or shelves.
- [ ] `GLOSSARY.md` describes **View** as it now behaves, in this commit.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #5: [ ] Library, Cabinet and Shelf leave the configuration

**What to build:**
Remove `datamile.library`, `datamile.cabinet` and `datamile.shelf`, their
manifest fields, and every code path that resolves them. A **Shelf** was a
**Filter** and an **Order**, so a config that used one declares both and a client
preset pairs them.

**Blocked by:** `#4`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] The three declaration functions are gone and a config that calls one fails the load.
- [ ] The manifest no longer carries `libraries`, `cabinets` or `shelves`.
- [ ] A view that used a shelf is expressible as a filter plus an order.
- [ ] `GLOSSARY.md` drops **Library**, **Cabinet** and **Shelf**, in this commit.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
