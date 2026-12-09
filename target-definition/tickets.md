## #1: [ ] The target is a path first, with an optional id

**What to build:**
Change the target type to `{ path, id? }`: the path first, the id optional and
non-empty when present. The first path step is the **Media type**. Update the
wire to a JSON array of one or two elements, `[path]` or `[path, id]`, and keep
the parse and validation rules: non-empty path, a key first step, non-empty key
steps, indexes from `1` to `2^53 - 1`, no leading zeros.

An empty target list stays a valid empty set.

**Blocked by:** None.

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] A one-element target `[["album"]]` round-trips and selects every album.
- [ ] A two-element target `[["album"], "Artist - Album"]` round-trips and selects one album.
- [ ] An empty path, an empty key step, an index of `0`, an index above the limit, a leading zero and a non-key first step are all rejected.
- [ ] An id that is present but empty is rejected; an absent id is accepted.
- [ ] An empty target list is accepted and resolves to nothing.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #2: [ ] Resolution expands a target into a set

**What to build:**
Resolve a target against the in-memory index. No id means every **Entity** of
the **Media type**. An id means that **Entity**, or `404` when it is not
indexed. The path is walked on the stored **Lock** text, and a step that does
not land is a `400` naming the step and the **Entity**. Locks stay deduplicated
by `(Media type, id)` in first-reference order.

**Blocked by:** `#1`, and the decision on how many targets one action call
receives. A bulk target can expand to hundreds of **Entities**, and today's
contract hands all of them to one `run(ctx)`. That choice must be made before
this lands, because it decides whether resolution returns one set or a stream of
batches.

**Status:** blocked

**Acceptance criteria:**
- [ ] `-t album` resolves to every album in the index.
- [ ] An id that is not indexed returns `404`; a path step that does not land returns `400`.
- [ ] An undeclared **Media type** fails before any lookup.
- [ ] Locks are deduplicated by `(Media type, id)` across overlapping targets.
- [ ] The action contract for the resolved set is the one the decision chose.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #3: [ ] The CLI spells the path first

**What to build:**
`-t PATH [ID]`, repeatable and interleavable. One value is a path, two values
are a path and an id. `-l FILE [PATH]` keeps building a target from a lock file.
A bare id is not expressible. The help text says that two targets are two `-t`
flags, so `-t album film` is not misread.

**Blocked by:** `#1`, `#2`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `-t album` sends a one-element target; `-t album 'AFX - 2005 - Hangable Auto Bulb'` sends a two-element target.
- [ ] Repeated `-t` sends one target per flag, in order.
- [ ] A path whose first segment is not a declared **Media type** fails before the request is sent.
- [ ] `-l FILE [PATH]` still builds a two-element target from the lock's media type and id.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
