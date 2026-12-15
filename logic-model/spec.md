# The Logic evaluation model: one read, one run, one contribution

## Problem Statement

A Logic hook reads an **Entity**'s **Lock** through `d.get`, and nothing in the
configuration says what the hook actually reads. Four things follow.

**The engine cannot know what to build.** Every **Reload**, **Reset** and
Daemon start decodes each **Lock** in full into Lua tables, because the
configuration does not say which parts a hook touches. The **Entity index**
keeps a full-lock Lua bytecode chunk for Actions, but it cannot precompile the
values Logic units read until the units declare those reads.

**Media and reads can disagree.** Before this change, a unit declared a
**Media type** and was free to read another type's fields. It got `nil`, and
nothing reported it.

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

Give every Logic unit an explicit set of **reads**. A **Locator** is defined by
`specs/target-definition`: a chain of steps into any table, written as a dotted
string. In configuration, a read is a lock-rooted locator whose first step names
the **Media type**, for example `album.tags.genre`.

- A unit makes **one run per Entity per applicable read**, and the hook receives
  the unwrapped value at that locator's steps.
- Each run's return value is checked strictly against the unit's contract, and
  anything else is an error that names the unit, the locator and the type it
  got.
- Each run contributes on its own. There is no combining, no priority and no
  merge.
- Each **Entity** in the **Entity index** owns its Lua bytecode: one full-lock
  chunk that is always present for Actions, and one chunk per distinct read
  declared for its **Media type**. A run loads its read chunk and calls it to
  get a fresh value for the hook.
- A sort key carries the **Entity**'s identity inside it, so the comparator has
  no tiebreak step and the order is a function of the data alone.

## User Stories

1. As a config author, I want to declare what a Logic unit reads as a locator, so
   that the declaration and the code cannot disagree.
2. As a config author, I want the **Media type** to come from the locator's first
   segment, so that I cannot declare one type and read another.
3. As a config author, I want a typo in a read to fail the config load, so that a
   broken unit never reaches a **Reload**.
4. As a config author, I want a unit with no reads to fail the config load, so
   that nothing applies to the whole library by accident.
5. As a config author, I want the hook to receive the value itself rather than
   the whole **Lock**, so that the body reads as one expression instead of a
   `d.get` call.
6. As a config author, I want several reads on a Filter or Grouper, so that one
   unit can bucket by genre and by style without writing a branch.
7. As a config author, I want each read to be its own run, so that I never have
   to reason about which read won.
8. As a config author, I want `match` to accept only `true`, `false` or `nil`, so
   that a hook returning a string is an error instead of a silent true.
9. As a config author, I want `select` to return a set of bucket names, so that
   one run can contribute several buckets and `false` can mean "not this one".
10. As a config author, I want `sort` to return one key or a homogeneous list of
    keys, so that multi-key sorting needs no extra engine feature.
11. As a config author, I want an Order to take exactly one read per **Media
    type**, so that "one key per **Entity**" is a rule instead of a guess about
    which read wins, and a cross-media Order stays possible.
12. As a config author, I want a fallback chain written inside one hook over a
    parent read, so that `custom_albumartist or albumartist` stays one
    expression.
13. As a config author, I want a hook that reads two distant fields to declare
    the root and keep working, so that the strict rules never block a real unit.
14. As a collector, I want a **Reload** to reuse precompiled read chunks, so
    that editing a **Filter** stays fast as the library grows.
15. As a collector, I want the same sort order after every **Reload** and
    **Reset**, even when two **Entities** have equal keys, so that a list never
    reshuffles on its own.
16. As a collector, I want a keyless **Entity** to stay at the end of an order,
    so that an incomplete **Lock** does not jump to the top.
17. As a collector with more than one **Media type**, I want one unit to cover
    albums and films, so that a shared vocabulary such as genre is declared once.
18. As a collector, I want a multi-read Grouper to place one **Entity** in
    several buckets of the same Grouper, so that "genre or style" is one
    sidebar.
19. As a plugin author, I want the same locator notation in configuration, in
    `d.get`, in `datamile x` and in the docs, so that one spelling works
    everywhere.
20. As a Daemon maintainer, I want one run per **Entity** per read, so that the
    cost of a unit is visible in its declaration.
21. As a Daemon maintainer, I want each **Entity** to own the bytecode for its
    full **Lock** and its reads, so that an unchanged **Entity** costs no decode
    on the next pass.
22. As a Daemon maintainer, I want the comparator to compare finished keys with
    no lookup, so that building an order does not hash ids per comparison.
23. As a Daemon maintainer, I want an error to name the unit, the locator and the
    received type, so that a broken hook is one log line away from its fix.

## Implementation Decisions

### 1. The read

A **Read** is a lock-rooted locator: a locator whose first step is the **Media
type**, followed by steps inside the entity. `specs/target-definition` owns the
locator syntax and the separate pure `expand_locator` function that splits a
lock-rooted locator into `media` and `steps`.

In configuration the field is `reads`. It takes one locator string or a list of
locator strings:

```lua
reads = "album.tags.genre"
reads = { "album.tags.genre", "film.tags.genre" }
```

A read has no id field. Every segment is a step and must resolve against the
schema, so a unit cannot name one **Entity**.

### 2. Selection and runs

A read covers an **Entity** when its first segment equals the **Entity**'s
**Media type**.

A unit makes one run per **Entity** per covering read. The run receives the
value at that read's steps, or `nil` when the **Lock** does not hold it. A unit
with two album reads runs twice for every album; a unit with one album read and
one film read runs once for each **Entity**, because only one read covers it.

### 3. The per-run contract

| Unit | Accepts | One run does | Anything else |
| --- | --- | --- | --- |
| Filter `match` | `true`, `false`, `nil` | `true` adds the **Entity** | error |
| Grouper `select` | `{ [name] = true \| false }`, `nil` | each `true` adds that bucket | error |
| Order `sort` | a string, a number, a boolean, a homogeneous list of scalars, or `nil` | sets the key | error |

`false` and an absent key are the same in a Grouper set, which lets a hook write
`{ [name] = condition }`. An empty list is a valid Order key: it carries no hook
value, so the appended identity is the whole key.

The check happens in the Lua logic layer, next to the call, because that is the
one place that knows the unit name and the locator. The error names all three:

```
filter 'noise' locator 'album.tags.genre': match returned a table, expected true, false or nil
grouper 'genre' locator 'album.tags.styles': select returned a number, expected a table of bucket names
order 'albumartist' locator 'album.tags': sort returned a list with mixed types, expected a homogeneous list of scalars
```

A Lua error inside a hook is separate: it fails that **Entity**, which is logged
and gets an empty evaluation, exactly as today. A wrong return shape is also a
Lua error and fails that **Entity** the same way.

### 4. No merge

There is nothing to merge, because every contribution is applied directly:

- a `true` inserts the uid into the Filter's bitmap, and inserting twice equals
  inserting once;
- a bucket name inserts the uid into that bucket, and the same name from two
  reads inserts once;
- a sort key writes the **Entity**'s key.

### 5. Single-valued units take one read per Media type

An Order produces one position per **Entity**. Two runs for one **Entity** that
each return a key have no independent meaning, so the loader requires exactly
one read per **Media type** an Order covers. The same read rule lets a declared
`default` Order cover several Media types.

This rule scopes reads, not bitmaps. Filter bitmaps, Grouper bucket bitmaps and
Order lists stay in the one universe across all **Media types**. **Media type**
only decides which read chunk applies to an **Entity**.

```
order 'albumartist': an order produces one key per entity, so it takes one read per media type
```

The fallback chain stays expressible by naming a parent and reading inside it:

```lua
datamile.order("albumartist", {
  reads = "album.tags",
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

The appended pair is the **Media type** and the id. It makes the key a complete
identity. Within one **Media type**, the **Media type** part is constant. Across
**Media types**, it sorts before the id, so the order is total without the caller
grouping by type.

`nil` becomes a single `Null` slot, not an empty tuple, so a keyless **Entity**
keeps sorting last. Using an empty tuple for `nil` would mix keyless **Entities**
into the middle because the appended **Media type** would compare against another
**Entity**'s first key. An explicit empty list is different: it means "no hook
key" and is the identity key.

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

### 7. Compiled reads and the full-lock chunk

Each **Entity** in the **Entity index** owns its Lua bytecode. There are two
kinds.

- The full-lock chunk is always present. It returns the whole **Lock** envelope,
  `{ [media] = entity }`. It serves Actions, which may name any schema-valid
  steps, and any later reader that needs the whole **Lock**.
- The read chunks are one per distinct `reads` string declared for the
  **Entity**'s **Media type**. Each chunk returns the value at that read's
  steps, or `nil` when the **Lock** does not hold it.

A chunk is a pure function of the **Lock** text and, for a read chunk, its
locator. It is built where the **Lock** is compiled or scanned, while a VM is
already open. It is immutable bytes, so it is safe to share across worker VMs.
It lives in RAM only: LuaJIT bytecode is tied to the LuaJIT build, the GC64 mode
and the word size, so it is never written to disk.

At run time, the VM loads the chunk for the read and calls it. The call builds a
fresh Lua value, which becomes the hook argument. The hook never receives the
**Lock** tree and never receives the chunk itself. A hook that writes to a table
value cannot poison another run.

A changed **Lock** text replaces the full-lock chunk and every read chunk for
that **Entity**. A **Reload** that changes only a hook body keeps the read set
and reuses every chunk. A **Reload** that changes the read set adds chunks for
new reads, drops chunks for removed reads and keeps the rest.

### 8. Load-time rules

- A unit with no reads is an error. There is no default.
- Every locator must parse, and its steps must resolve against the schema: a
  declared **Media type**, then a real section (`id`, `location`, `tags`,
  `objects`, `images`, or `nodes`), then a declared **Tag**, **Object**,
  **Image** or **Node**, with 1-based indexes where a **Node** list is named.
  `id` and `location` are fixed fields. Below an **Object**, the steps are data
  paths and are not in the schema.
- The media schema exposes the declared **Tag**, **Object** and **Image** names
  so the loader can check them.
- An Order takes exactly one read per **Media type** it covers.
- Duplicate locators inside one unit are an error.

### 9. Configuration and the wire

The locator spelling and the wire target shape follow
`specs/target-definition`. A Logic unit declares lock-rooted locators under
`reads`; it never declares a wire target and never carries an id. A unit with no
reads fails the load.

## Examples of use

The albums below are real **Entities** from one collection, quoted by id. The
films are illustrative **Locks** of a `film` **Media type** with a `tags`
section.

### A Filter that reads one value

```lua
datamile.filter("noise", {
  reads = "album.tags.genre",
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

### A Grouper that contributes from two reads

```lua
datamile.grouper("genre_or_style", {
  reads = { "album.tags.genre", "album.tags.styles" },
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

The second row is the deduplication case: two reads contribute the same bucket
name, and the **Entity** appears in it once.

### An Order with a fallback

```lua
datamile.order("albumartist", {
  reads = "album.tags",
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
  reads = "album.tags",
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

### The unit that reads the root

```lua
datamile.filter("added_this_year_real", {
  reads = "album",
  match = function(a)
    local added = a.tags and a.tags.date_added
    return added and added:sub(1, 4) == os.date("%Y")
      and a.objects and a.objects.info and a.objects.info.virtual == false
  end,
})
```

This reads `tags.date_added` and `objects.info.virtual`. Their only common
parent is the root, so it declares `album` and keeps working. It creates one
full-lock read chunk for this read only. Other album units keep their narrow
read chunks.

### One Grouper across two Media types

```lua
datamile.grouper("genre", {
  reads = { "album.tags.genre", "film.tags.genre" },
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

The bucket caches live in the one universe, keyed by `(grouper, bucket)`. An
album and a film that select the same bucket name land in one bucket set. A
View can mix **Media types**, or target one **Media type** when it wants a
separate sidebar.

## Testing Decisions

- **What makes a good test:** the observable contract at a real seam. A test
  writes a real `init.lua` and real **Lock** JSON, then asserts what a unit
  produced or the exact error text. It never inspects the read chunks, the cache
  shape or the internal key representation, because those can change without
  changing what a user sees.
- **Seam 1, configuration load.** The existing `MediaVm::evaluate_config` tests
  run a real `init.lua` from a temporary directory. They cover: a read locator
  that does not resolve, a unit with no reads, an Order with two reads for one
  **Media type**, a duplicate locator, and the derived **Media types**.
- **Seam 2, one evaluation.** The existing `MediaVm` logic tests run a real
  **Lock** against a real config. They cover: each return contract, a wrong type
  naming the unit and the locator, `nil` for an absent field, a list value, two
  reads contributing twice, a hook that writes to its value without changing the
  next run, and a throwing hook failing one **Entity**.
- **Seam 3, the finished order.** The existing `datamile-logic` tests build an
  index and assert the resolved order. They cover: equal keys ordered by
  `(media_type, id)`, a keyless **Entity** last, an **Entity** whose **Media
  type** is not covered by a named Order sorting last, a tuple key, the same
  order across **Media types**, and the same order after a recompile that
  changes uids.
- **Seam 4, the Daemon.** One `TestServer` test drives `/api/reload` and
  `/api/reset` with a real config and asserts a view and a filter membership.
  This is the highest seam and the slowest, so it carries one scenario, not the
  contract details.
- **No new seams.** Every behaviour above is visible at one of these four, and
  three of them already exist.
- **Prior art:** `crates/datamile-domain/src/lua_tests.rs`,
  `crates/datamile-logic/src/tests.rs`, and the reload tests in
  `crates/datamile-tests`.

## Out of Scope

- The content-addressed result cache: keying a unit's result by its code hash
  and its input value. It needs the read model first, and it needs a decision
  about impure hooks.
- Proving or sandboxing hook purity. One real config reads `os.date("%Y")`, so a
  cached result would freeze the year until the code changed.
- The View API, `POST /api/view` and the sidebar groups. `specs/view-api` owns
  those. The View API returns no computed values for now.
- The bytecode format, its size and its load cost, and the persistent worker VM
  pool.
- The action contract, which `specs/actions` owns, and the locator and target
  shapes, which `specs/target-definition` owns.

## Further Notes

- **This spec owns Logic evaluation only.** The View API is `specs/view-api`,
  the locator and target shapes are `specs/target-definition`, and the action
  contract is `specs/actions`. The earlier `logic` spec was absorbed by those
  three: its `d.set` and its query API live in `specs/view-api`, and its
  bare-**Lock** hook contract is replaced by the read model here.
- **One universe.** Filter bitmaps, Grouper bucket bitmaps, Order key maps and
  Order sorted lists live in one uid space over all **Media types**. A unit that
  covers only some Media types has no bits set for the others. **Media type**
  scopes reads and read chunks only.
- **Read chunks are independent.** One unit that names the root pays one
  full-lock read chunk. It does not widen the read chunks of the other units.
- **A parent read makes `d.get` inside a hook unchecked.** A leaf locator is
  validated against the schema and leaves the hook nothing else to read. A
  parent read lets the hook read anything under it, and a typo there is `nil`
  at runtime. Leaf locators are the form to prefer, and the docs should say so.
- **Hooks must tolerate the shape the **Lock** holds**, not the shape the schema
  suggests. `genre` is a string on 47 albums of one collection and a one-element
  list on 4. A leaf locator exposes that difference directly.
- **The first measurement to take** before read chunks are built: the count of
  unique reads in the real config, the total bytecode size of `unique reads ×
  locks`, the build time, and the load-and-call time per run. Compare that with
  one full-lock chunk and with direct JSON decode.
