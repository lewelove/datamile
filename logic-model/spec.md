# The Logic evaluation model: one target, one run, one contribution

## Problem Statement

A Logic hook reads an **Entity**'s **Lock** through `d.get`, and nothing in the
configuration says what the hook actually reads. Four things follow.

**The engine cannot know what to build.** Every **Reload**, **Reset** and
Daemon start decodes each **Lock** in full into Lua tables, because the
configuration does not say which parts a hook touches. A full-index pass over
one real collection spends most of its decode time building tables no hook
reads.

**Media and reads can disagree.** A unit declares `media = "album"` and is free
to read `book` fields. It gets `nil`, and nothing reports it.

**Return shapes are loose.** A `match` returning a string is treated as true, a
`select` returning a scalar is wrapped into a bucket, and a `sort` returning a
table is accepted only because the conversion happens to handle it. A hook that
returns the wrong shape is not an error, so a broken unit silently misclassifies
**Entities**.

**Sort order depends on insertion.** An order sorts by the hook's key and then
breaks ties by looking the **Entity** id up inside the comparator. The order is
correct but the tiebreak is a second mechanism with its own lookup, and it
applies only because someone remembered to add it.

## Solution

Give every Logic unit an explicit set of **targets**. A target is one path in
the notation the **Daemon** already uses for action targeting and for `d.get`,
and its first segment names the **Media type**.

- A unit makes **one run per Entity per applicable target**, and the hook
  receives the unwrapped value at that path.
- Each run's return value is checked strictly against the unit's contract, and
  anything else is an error that names the unit, the target and the type it got.
- Each run contributes on its own. There is no combining, no priority and no
  merge.
- The engine builds only the union of the declared paths per **Media type**,
  once per **Entity**, and caches that projection by the **Lock** text.
- A sort key carries the **Entity**'s identity inside it, so the comparator has
  no tiebreak step and the order is a function of the data alone.

## User Stories

1. As a config author, I want to declare what a Logic unit reads as a path, so
   that the declaration and the code cannot disagree.
2. As a config author, I want the **Media type** to come from the first segment
   of the target, so that I cannot declare one type and read another.
3. As a config author, I want a typo in a target path to fail the config load,
   so that a broken unit never reaches a **Reload**.
4. As a config author, I want a unit with no targets to fail the config load, so
   that nothing applies to the whole library by accident.
5. As a config author, I want the hook to receive the value itself rather than
   the whole **Lock**, so that the body reads as one expression instead of a
   `d.get` call.
6. As a config author, I want several targets on a Filter, Grouper, Library or
   Shelf match, so that one unit can bucket by genre and by style without
   writing a branch.
7. As a config author, I want each target to be its own run, so that I never
   have to reason about which target won.
8. As a config author, I want `match` to accept only `true`, `false` or `nil`, so
   that a hook returning a string is an error instead of a silent true.
9. As a config author, I want `select` to return a set of bucket names, so that
   one run can contribute several buckets and `false` can mean "not this one".
10. As a config author, I want `sort` to return one key or a homogeneous list of
    keys, so that multi-key sorting needs no extra engine feature.
11. As a config author, I want an Order to take exactly one target, so that "one
    key per **Entity**" is a rule instead of a guess about which target wins.
12. As a config author, I want a fallback chain written inside one hook over a
    parent target, so that `custom_albumartist or albumartist` stays one
    expression.
13. As a config author, I want a Shelf to declare its match targets and its sort
    target separately, so that matching on one field and sorting by another is
    expressible.
14. As a config author, I want a hook that reads two distant fields to declare
    the root and keep working, so that the strict rules never block a real unit.
15. As a collector, I want a **Reload** to decode only the parts my units read,
    so that editing a **Filter** stays fast as the library grows.
16. As a collector, I want the same sort order after every **Reload** and
    **Reset**, even when two **Entities** have equal keys, so that a shelf never
    reshuffles on its own.
17. As a collector, I want a keyless **Entity** to stay at the end of an order,
    so that an incomplete **Lock** does not jump to the top.
18. As a collector with more than one **Media type**, I want one unit to cover
    albums and films, so that a shared vocabulary such as genre is declared once.
19. As a collector, I want a multi-target Grouper to place one **Entity** in
    several buckets of the same Grouper, so that "genre or style" is one
    sidebar.
20. As a plugin author, I want the same target notation in configuration, in
    `d.get`, in `datamile x` and on the wire, so that one path spelling works
    everywhere.
21. As a CLI user, I want `-t album` to mean every album and `-t album <id>` to
    mean one, so that I state the **Media type** instead of letting the resolver
    search for it.
22. As a CLI user, I want a request with no target to fail, so that a write
    action never runs over the library by accident.
23. As a Daemon maintainer, I want one run per **Entity** per target, so that
    the cost of a unit is visible in its declaration.
24. As a Daemon maintainer, I want the projection cached by **Lock** text, so
    that an unchanged **Entity** costs no decode on the next pass.
25. As a Daemon maintainer, I want the comparator to compare finished keys with
    no lookup, so that building an order does not hash ids per comparison.
26. As a Daemon maintainer, I want an error to name the unit, the target and the
    received type, so that a broken hook is one log line away from its fix.

## Implementation Decisions

### 1. The target

A target is one path. A path is a dot-separated string whose first segment is a
**Media type** and whose later segments are sections, names and 1-based indexes:

```
album
album.tags.genre
album.nodes.track.1.location.mtime
film.tags.director
```

The same path type already serves `d.get`, action targeting and the wire. No
new notation is introduced.

In configuration a target is a string, or a list of strings:

```lua
targets = "album.tags.genre"
targets = { "album.tags.genre", "film.tags.genre" }
```

In a CLI or API request a target is a path plus an optional id. The id narrows
the set to one **Entity**. Configuration never carries an id: a unit that
applies to one **Entity** is a bug, and the loader rejects the field.

### 2. Selection and runs

A target covers an **Entity** when its first segment equals the **Entity**'s
**Media type**, and, when an id is present, the id matches.

A unit makes one run per **Entity** per covering target. The run receives the
value at `path[1..]`, or `nil` when the **Lock** does not hold it. A unit with
two album targets runs twice for every album; a unit with one album target and
one film target runs once for each **Entity**, because only one target covers it.

### 3. The per-run contract

| Unit | Accepts | One run does | Anything else |
| --- | --- | --- | --- |
| Filter `match` | `true`, `false`, `nil` | `true` adds the **Entity** | error |
| Library `match` | `true`, `false`, `nil` | `true` adds the **Entity** | error |
| Shelf `match` | `true`, `false`, `nil` | `true` adds the **Entity** | error |
| Grouper `select` | `{ [name] = true \| false }`, `nil` | each `true` adds that bucket | error |
| Order `sort` | a string, a number, a homogeneous list, `nil` | sets the key | error |
| Shelf `sort` | same as Order | sets the key | error |

`false` and an absent key are the same in a Grouper set, which lets a hook write
`{ [name] = condition }`.

The check happens in the Lua logic layer, next to the call, because that is the
one place that knows the unit name and the target. The error names all three:

```
filter 'noise' target 'album.tags.genre': match returned a table, expected true, false or nil
grouper 'genre' target 'album.tags.styles': select returned a number, expected a table of bucket names
order 'albumartist' target 'album.tags': sort returned a list with mixed types, expected all strings or all numbers
```

A Lua error inside a hook is separate: it fails that **Entity**, which is logged
and gets an empty evaluation, exactly as today.

### 4. No merge

There is nothing to merge, because every contribution is applied directly:

- a `true` inserts the uid into the Filter's bitmap, and inserting twice equals
  inserting once;
- a bucket name inserts the uid into that bucket, and the same name from two
  targets inserts once;
- a sort key writes the **Entity**'s key.

### 5. Single-valued units take exactly one target

An Order, and a Shelf's `sort`, produce one position per **Entity**. Two runs
that each return a key have no independent meaning, so the loader requires
exactly one target for them and says why:

```
order 'albumartist': an order produces one key per entity, so it takes exactly one target
```

The fallback chain stays expressible by naming a parent and reading inside it:

```lua
datamile.order("albumartist", {
  targets = "album.tags",
  sort = function(t) return t.custom_albumartist or t.albumartist end,
})
```

### 6. The sort key carries its own identity

Whatever a sort hook returns becomes a tuple, and the engine appends the
**Entity**'s identity to it:

```
hook returns "Aphex Twin"
  → ["Aphex Twin", "album", "AFX - 2005 - Hangable Auto Bulb"]

hook returns { "2005", "Hangable Auto Bulb" }
  → ["2005", "Hangable Auto Bulb", "album", "AFX - 2005 - Hangable Auto Bulb"]

hook returns nil
  → [Null, "album", "Alba Noto - 2006 - For"]
```

The appended pair is the **Media type** and the id. The **Media type** is
constant inside one order and never decides anything; it is there so the key is
a complete identity rather than something that works only because the caller
grouped by type.

`nil` becomes a single `Null` slot, not an empty tuple, so a keyless **Entity**
keeps sorting last. An empty tuple would start comparing the **Media type**
against another **Entity**'s first key and interleave keyless **Entities** into
the middle.

Keys compare element by element. Strings use natural order (`Track 2` before
`Track 10`), numbers compare numerically, values of different kinds compare by
kind rank (bool, number, string, tuple, `Null`), and a shorter tuple that is a
prefix sorts first.

Because `(Media type, id)` is unique, no two **Entities** produce the same
tuple. The order is total, so it never depends on insertion order, uid order or
the order a pass happened to recompile **Entities** in.

The tiebreak step disappears: the comparator no longer looks an id up, and the
natural-order string compare that ran per comparison is replaced by comparing
the tuple.

### 7. Projection

The engine builds one projection per **Entity**: one JSON walk that builds the
union of every target path that any unit declares for that **Entity**'s **Media
type**, and nothing else. Each run reads its value from that projection, so two
targets cost one walk, not two.

The projection is a pure function of the **Lock** text and the path set, so it
is cached by `(Lock text, Media type, sorted path set)` and reused across
passes. A **Reload** that changes only a hook body keeps the path set and reuses
the projection; a **Reload** that changes a target path rebuilds it.

### 8. Load-time rules

- A unit with no targets is an error. There is no default, for Logic or for
  actions.
- Every path must parse, and must resolve against the schema: a declared
  **Media type**, then a real section, then a declared **Tag**, **Object** or
  **Node**, with 1-based indexes where a **Node** list is named.
- An Order, and a Shelf's `sort`, takes exactly one target.
- A Shelf declares `targets` for its `match`. When it also has a `sort`, it
  declares `sort_targets`; a Shelf with one target uses it for both hooks,
  because that is unambiguous.
- Duplicate paths inside one unit are an error.

### 9. The CLI and the wire

`-t PATH [ID]`, repeatable. `-t album` is every album; `-t album 'Artist -
Album'` is one. A bare id is not expressible, because a target always names its
**Media type** first. A request with no target is an error, and the message
explains that a Logic unit without targets applies to nothing because it cannot
be declared at all.

The wire carries the same pair, so a client and a config spell a path the same
way.

## Examples of use

The albums below are real **Entities** from one collection, quoted by id. The
films are illustrative **Locks** of a `film` **Media type** with a `tags`
section.

### A Filter that reads one value

```lua
datamile.filter("noise", {
  targets = "album.tags.genre",
  match = function(g) return g == "Noise" end,
})
```

| Entity | Value | Run returns | In the Filter |
| --- | --- | --- | --- |
| `Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11` | `"Noise"` | `true` | yes |
| `Alva Noto - 2006 - For` | `"Ambient"` | `false` | no |
| `Aphex Twin - 1996 - Richard D. James Album` | `{"Electronic"}` | `false` | no |

The third row is a real trap. Four albums in this collection store `genre` as a
one-element list, so `g == "Noise"` is false even when the list holds `Noise`.
The hook must handle both shapes:

```lua
match = function(g)
  if type(g) == "table" then
    for _, name in ipairs(g) do
      if name == "Noise" then return true end
    end
    return false
  end
  return g == "Noise"
end
```

### A Grouper that contributes from two targets

```lua
datamile.grouper("genre_or_style", {
  targets = { "album.tags.genre", "album.tags.styles" },
  select = function(v)
    if type(v) == "table" then
      local set = {}
      for _, name in ipairs(v) do set[name] = true end
      return set
    end
    return v and { [v] = true } or nil
  end,
})
```

| Entity | Run 1: `tags.genre` | Run 2: `tags.styles` | Buckets |
| --- | --- | --- | --- |
| `Boards of Canada - 2005 - The Campfire Headphase` | `{ Electronic = true }` | `{ ["Post Rock"] = true, Downtempo = true, Ambient = true }` | Electronic, Post Rock, Downtempo, Ambient |
| `Hijokaidan - 1997 - Ferocity Of Practical Life` | `{ Noise = true }` | `{ Noise = true }` | Noise, once |
| `Aphex Twin - 1996 - Richard D. James Album` | `{ Electronic = true }` | `nil` | Electronic |

The second row is the deduplication case: two targets contribute the same
bucket name, and the **Entity** appears in it once.

### An Order with a fallback

```lua
datamile.order("albumartist", {
  targets = "album.tags",
  sort = function(t) return t.custom_albumartist or t.albumartist end,
})
```

| Entity | Hook returns | Key |
| --- | --- | --- |
| `AFX - 2005 - Hangable Auto Bulb` | `"Aphex Twin"` | `["Aphex Twin", "album", "AFX - 2005 - Hangable Auto Bulb"]` |
| `Aphex Twin - 1996 - Richard D. James Album` | `"Aphex Twin"` | `["Aphex Twin", "album", "Aphex Twin - 1996 - Richard D. James Album"]` |
| `Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11` | `"Merzbow"` | `["Merzbow", "album", "Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11"]` |

The first two tie on `"Aphex Twin"`, so the appended id decides: `AFX …` before
`Aphex Twin …`, because `F` sorts before `p` in natural order. The order is the
same after any **Reload** or **Reset**, even though a recompile changes the
internal uid of both **Entities**.

### An Order with a tuple

```lua
datamile.order("year_then_album", {
  targets = "album.tags",
  sort = function(t)
    return { t.date and t.date:sub(1, 4) or "", t.album or "" }
  end,
})
```

| Entity | Hook returns | Key |
| --- | --- | --- |
| `Aphex Twin - 1996 - Richard D. James Album` | `{ "1996", "Richard D. James Album" }` | `["1996", "Richard D. James Album", "album", …]` |
| `AFX - 2005 - Hangable Auto Bulb` | `{ "2005", "Hangable Auto Bulb" }` | `["2005", "Hangable Auto Bulb", "album", …]` |
| `Alva Noto - 2006 - For` | `{ "2006", "For" }` | `["2006", "For", "album", …]` |
| `Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11` | `{ "2009", "Shirasagi: 13 Japanese Birds Pt. 11" }` | `["2009", …, "album", …]` |

Result order: 1996, 2005, 2006, 2009. The `1996-11` date becomes `1996` through
`sub(1, 4)`, which is why a real date with a month still sorts by year.

### A Shelf with a different sort target

```lua
datamile.shelf("noise_by_addition", {
  targets = { "album.tags.genre", "album.tags.styles" },
  sort_targets = "album.tags.date_added",
  match = function(v) return v ~= nil end,
  sort = function(added) return added end,
})
```

`match` runs twice per album, once for genre and once for styles. `sort` runs
once, on the addition date. Two fields, because one target cannot serve both
hooks.

### The unit that forces a full decode

```lua
datamile.shelf("added_this_year_real", {
  targets = "album",
  sort_targets = "album.tags.date_added",
  match = function(a)
    local added = a.tags and a.tags.date_added
    return added and added:sub(1, 4) == os.date("%Y")
      and a.objects and a.objects.info and a.objects.info.virtual == false
  end,
  sort = function(added) return added end,
})
```

This shelf reads `tags.date_added` and `objects.info.virtual`. Their only common
parent is the root, so it declares `album` and keeps working. It also makes the
album projection the whole **Entity**: the projection is the union of every
target for a **Media type**, so one root target removes the saving for every
album unit. Narrowing the units is therefore all-or-nothing per **Media type**.

### One Grouper across two Media types

```lua
datamile.grouper("genre", {
  targets = { "album.tags.genre", "film.tags.genre" },
  select = function(v)
    return v and { [v] = true } or nil
  end,
})
```

| Entity | Media type | Value | Bucket |
| --- | --- | --- | --- |
| `Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11` | album | `"Noise"` | Noise |
| `Stalker` | film | `"Drama"` | Drama |
| `In the Mood for Love` | film | `"Romance"` | Romance |
| `Blade Runner` | film | `"Science Fiction"` | Science Fiction |

The bucket caches live per **Media type**, so an album bucket and a film bucket
with the same name stay two separate bucket sets. A view names one **Media
type**, so it never mixes them.

## Testing Decisions

- **What makes a good test:** the observable contract at a real seam. A test
  writes a real `init.lua` and real **Lock** JSON, then asserts what a unit
  produced or the exact error text. It never inspects the projection, the cache
  shape or the internal key representation, because those can change without
  changing what a user sees.
- **Seam 1, configuration load.** The existing `MediaVm::evaluate_config` tests
  run a real `init.lua` from a temporary directory. They cover: a target path
  that does not resolve, a unit with no targets, an Order with two targets, a
  duplicate path, and the derived **Media types**.
- **Seam 2, one evaluation.** The existing `MediaVm` logic tests run a real
  **Lock** against a real config. They cover: each return contract, a wrong type
  naming the unit and the target, `nil` for an absent path, a list value, two
  targets contributing twice, and a throwing hook failing one **Entity**.
- **Seam 3, the finished order.** The existing `datamile-logic` tests build an
  index and assert the resolved order. They cover: equal keys ordered by id,
  a keyless **Entity** last, a tuple key, and the same order after a recompile
  that changes uids.
- **Seam 4, the Daemon.** One `TestServer` test drives `/api/reload` and
  `/api/reset` with a real config and asserts a view and a shelf. This is the
  highest seam and the slowest, so it carries one scenario, not the contract
  details.
- **No new seams.** Every behaviour above is visible at one of these four, and
  three of them already exist.
- **Prior art:** `crates/datamile-domain/src/lua_tests.rs`,
  `crates/datamile-logic/src/tests.rs`, and the reload tests in
  `crates/datamile-tests`.

## Out of Scope

- The content-addressed result cache: keying a unit's result by its code hash
  and its input value. It needs the target model first, and it needs a decision
  about impure hooks.
- Proving or sandboxing hook purity. One real config reads `os.date("%Y")`, so a
  cached result would freeze the year until the code changed.
- The query and API redesign in the existing `logic` spec: bare-lock `(ctx)`,
  `POST /api/view`, formatters, and removing `Library` and `Cabinet` from
  configuration.
- The decode constant factors and the persistent worker VM pool.
- Bulk action execution: how many targets one action call receives. Still open.

## Further Notes

- **The existing `logic` spec conflicts with this one on hook input.** It
  describes every hook receiving the bare **Lock** with no unwrapping; this spec
  gives the hook the value at its target. Both cannot be true. This spec is the
  later decision for Logic input, and the earlier spec still owns the query and
  API side.
- **Projection saving is all-or-nothing per Media type**, because the union is
  as broad as the coarsest target. One unit that names the root makes every unit
  of that type pay a full decode.
- **A parent target makes `d.get` inside a hook unchecked.** A leaf target is
  validated against the schema and leaves the hook nothing else to read. A
  parent target lets the hook read anything under it, and a typo there is `nil`
  at runtime. Leaf targets are the form to prefer, and the docs should say so.
- **Hooks must tolerate the shape the **Lock** holds**, not the shape the schema
  suggests. `genre` is a string on 47 albums of one collection and a one-element
  list on 4. A leaf target exposes that difference directly.
- **The first measurement to take** before the projection is built: for every
  unit, the share of a **Lock** its target covers, and how many units would have
  to name the root. That number decides whether the projection is worth the
  configuration migration.
