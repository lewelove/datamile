## #1: [ ] The target is media, optional id, optional steps

**What to build:**
Split the target into `{ media, id?, steps? }` and add the generic **Locator**
type with its pure `expand_locator` function. `media` is required and validated
by the server. `id` is optional and non-empty when present; `null` is rejected.
`steps` is optional and non-empty when present; an empty list is rejected. No
`path` key exists on a target.

A Locator is a generic chain of steps into any table, written as a dotted
string or a step list. `d.get` accepts it on any table. `expand_locator` takes a
lock-rooted locator, takes its first step as `media` and the rest as `steps`,
and checks syntax only. It does not know which media types exist.

An empty target list stays a valid empty set.

**Blocked by:** None.

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `{ "media": "album" }`, `{ "media": "album", "id": "Artist - Album" }`, `{ "media": "album", "steps": ["tags", "genre"] }`, and `{ "media": "album", "id": "Artist - Album", "steps": ["tags", "genre"] }` all round-trip.
- [ ] A missing media type, empty media type, unknown media type, an empty key step, an index of `0`, an index above the limit and a leading zero are rejected.
- [ ] An id that is present but empty is rejected; an absent id is accepted and `"id": null` is rejected.
- [ ] An empty `steps` list is rejected; an absent `steps` is accepted and means the whole entity.
- [ ] An empty target list is accepted and resolves to nothing.
- [ ] `expand_locator` turns `album.tags.genre` into `media = "album"` and `steps = ["tags", "genre"]`, and succeeds for a media type the server does not declare.
- [ ] A Locator read through `d.get` on a non-lock table works without any media type.
- [ ] `GLOSSARY.md` describes **Target**, **Locator** and **Steps**.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #2: [ ] Resolution expands a target into a set

**What to build:**
Resolve a target against the in-memory index. `media` and `id` choose the
entities: an absent `id` means every **Entity** of the **Media type**, a present
id means that **Entity** or `404`. `steps` never filters entities. A step that
does not land gives `value = nil` for that entity; it is not a `400`. A schema
error in `steps` is a `400` before any lookup.

Targets are deduplicated by `(media, id, steps)` in first-reference order, and
each **Lock** is held once per `(media, id)`.

**Blocked by:** `#1`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `-t album` resolves to every album in the index.
- [ ] An id that is not indexed returns `404`; an unknown media type or a schema-invalid steps list returns `400` before any lookup.
- [ ] An entity that lacks the field named by `steps` still produces a target, with `value = nil`.
- [ ] Targets are deduplicated by `(media, id, steps)` in first-reference order; two targets on one entity with different steps both survive; a target a broader one already covers adds nothing.
- [ ] One `run(ctx)` receives every resolved target, in the order the request gave them.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.

---

## #3: [ ] The CLI spells the locator first

**What to build:**
`-t LOCATOR [ID]`, repeatable and interleavable. One value is a lock-rooted
locator, two values are a locator and an id. `-l FILE [LOCATOR]` keeps building
a target from a lock file. A bare id is not expressible. The help text says that
two targets are two `-t` flags, so `-t album film` is not misread.

**Blocked by:** `#1`, `#2`

**Status:** ready-for-agent

**Acceptance criteria:**
- [ ] `-t album` sends `{ "media": "album" }`; `-t album 'AFX - 2005 - Hangable Auto Bulb'` sends `{ "media": "album", "id": "AFX - 2005 - Hangable Auto Bulb" }`.
- [ ] `-t album.tags.genre` sends `{ "media": "album", "steps": ["tags", "genre"] }`.
- [ ] Repeated `-t` sends one target per flag, in order.
- [ ] The CLI does not read the config: a locator whose first segment is not a declared **Media type** is sent, and the server answers `400`.
- [ ] `-l FILE [LOCATOR]` still builds a target from the lock's media type and id.
- [ ] `devenv shell -- lint`, `devenv shell -- tests` and `devenv shell -- build` pass.
