# The Logic evaluation model: one read, one run, one contribution

## Problem Statement

A Logic hook reads an **Entity**'s **Lock** through `d.get`, and nothing in the
configuration says what the hook actually reads. Two things follow. Every
**Reload**, **Reset** and Daemon start decodes each **Lock** in full into Lua
tables, because the configuration does not say which parts a hook touches. The
**Entity index** can precompile Lua bytecode for Actions, but it cannot
precompile the values Logic units read until the units declare those reads.

**Return shapes are loose.** A `match` returning a string is treated as true, a
`select` returning a number is wrapped into a bucket, and a `sort` returning a
table is accepted only because the conversion happens to handle it. A hook that
returns the wrong shape is not an error, so a broken unit silently misclassifies
**Entities**.

**Sort order depends on insertion.** An order sorts by the hook's key and then
breaks ties by looking the **Entity** id up inside the comparator. The order is
correct but the tiebreak is a second mechanism with its own lookup, and it
applies only because someone remembered to add it.

**Queries have no shared primitive layer.** A View needs one set language and
one sequence over the one universe. Logic units expose Filters, Groupers, and
Orders, and an Order currently produces only a sorted list.

## Solution

Give every Logic unit an explicit set of **reads**. A **Locator** is defined by
`specs/locator`: a chain of steps into any table, written as a dotted string. In
configuration, a read is a lock-rooted locator whose first step names the
**Media type**, for example `album.tags.genre`. Coverage comes from the reads.

- A unit makes **one run per Entity per applicable read**, and the hook receives
  the unwrapped value at that locator's steps.
- Each run's return value is checked strictly against the unit's contract, and
  anything else is an error that names the unit, the locator and the type it
  got.
- Each run contributes on its own. There is no combining, no priority and no
  merge.
- Each read is compiled to Lua bytecode and each run gets a fresh value. The
  chunk storage and the evaluation runtime belong to `specs/logic-runtime`.
- A sort key carries the **Entity**'s identity inside it, so the comparator has
  no tiebreak step and the order is a function of the data alone.
- Logic units expose **set primitives** and **sequence primitives** over one
  universe `U`. An **Order** produces both a set form and a sequence form.

## User Stories

1. As a config author, I want to declare what a Logic unit reads as a locator, so
   that the declaration and the code cannot disagree.
2. As a config author, I want the **Media type** to come from the locator's first
   segment, so that one locator names one scope and one value chain.
3. As a config author, I want a malformed read locator or an undeclared media
   type to fail the configuration load, so that a broken unit never reaches a
   **Reload**.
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
9. As a config author, I want `select` to return a bucket name or a list of
   bucket names, so that one run can contribute several buckets and `nil` means
   no bucket.
10. As a config author, I want `sort` to return zero or more values, each a
    string, a finite number, or `nil`, so that multi-key sorting uses multiple
    Lua return values and missing slots stay `nil`.
11. As a config author, I want an Order to take exactly one read per **Media
    type** it covers, so that "one key per **Entity**" is a rule instead of a
    guess about which read wins.
12. As a config author, I want the `default` Order to cover every declared
    **Media type**, so that the default sequence never silently puts a type at
    the tail.
13. As a config author, I want a fallback chain written inside one hook over a
    parent read, so that `custom_albumartist or albumartist` stays one
    expression.
14. As a config author, I want a hook that reads two distant fields to declare
    the root and keep working, so that the strict rules never block a real unit.
15. As a client developer, I want `INIT` and `LOGIC_UPDATE` to carry the declared
    Filters, Groupers and Orders with their labels, so that a UI can offer them
    without a config file.
16. As a client developer, I want the wire entries to carry label and
    kind-specific metadata, so that the manifest carries one truth per unit.
17. As a client developer, I want a set expression grammar over media types,
    entities, Filters, Grouper keys, Orders, and boolean combinators, so that a
    View can express any selection.
18. As a client developer, I want an Order to provide a set form and a sequence
    form, so that the sorted head is a selection and the full order is a
    sequence.
19. As a client developer, I want trailing and middle `nil` slots preserved by
    multiple return values, so that missing key components keep their place.
20. As a collector, I want the same sort order after every **Reload** and
    **Reset**, even when two **Entities** have equal keys, so that a list never
    reshuffles on its own.
21. As a collector, I want a keyless **Entity** to stay at the end of an order,
    so that an incomplete **Lock** does not jump to the top.
22. As a collector with more than one **Media type**, I want one unit to cover
    albums and films, so that a shared vocabulary such as genre is declared once.
23. As a collector, I want a multi-read Grouper to place one **Entity** in
    several buckets of the same Grouper, so that "genre or style" is one
    sidebar.
24. As a plugin author, I want the same locator notation in configuration, in
    `d.get`, in `datamile x` and in the docs, so that one spelling works
    everywhere.
25. As a Daemon maintainer, I want one run per **Entity** per read, so that the
    cost of a unit is visible in its declaration.
26. As a Daemon maintainer, I want the comparator to compare finished keys with
    no lookup, so that building an order does not hash ids per comparison.
27. As a Daemon maintainer, I want an error to name the unit, the locator and the
    received type, so that a broken hook is one log line away from its fix.
28. As a Daemon maintainer, I want every set leaf to be one bitmap over `U`, so
    that mixed-media selection needs no separate path per type.

## Implementation Decisions

### 1. The read

A **Read** is a lock-rooted locator: a locator whose first step is the **Media
type**, followed by steps inside the entity. `specs/locator` owns the locator
syntax and the separate pure `expand_locator` function that splits a lock-rooted
locator into `media` and `steps`.

In configuration the field is `reads`. It takes one locator string or a list of
locator strings:

```lua
reads = "album.tags.genre"
reads = { "album.tags.genre", "film.tags.genre" }
```

A read has no id field. Every segment is a step. The locator must parse and its
first step must be a declared **Media type**. Steps are not checked against
declared Tags, Objects, Images, or Nodes, so a unit cannot name one **Entity**.

A Logic unit carries no `media` field. Its coverage is the set of **Media
types** that appear as first steps across its reads.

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
| Grouper `select` | a string, a list of strings, or `nil` | each name adds that bucket | error |
| Order `sort` | zero or more values, each a string, a finite number, or `nil` | sets the key tuple | error |

An empty list is the same as `nil` in a Grouper: no bucket. An Order hook
returns Lua values directly. The return count is the tuple length and preserves
trailing `nil` values. Zero values or all-`nil` values mean keyless. Tables,
booleans, `NaN`, and infinities are errors. An empty string is a valid string
value.

The check happens in the Lua logic layer, next to the call, because that is the
one place that knows the unit name and the locator. The error names all three:

```
filter 'noise' locator 'album.tags.genre': match returned a table, expected true, false or nil
grouper 'genre' locator 'album.tags.styles': select returned a number, expected a string, a list of strings or nil
order 'albumartist' locator 'album.tags': sort returned a table, expected strings, finite numbers, or nil
```

A Lua error inside a hook is separate: it fails that **Entity**, which is logged
and gets an empty evaluation. A wrong return shape is also a Lua error and fails
that **Entity** the same way.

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
one read per **Media type** an Order covers.

A declared `default` Order must cover every declared **Media type**, or the load
fails. The default is the order a client gets without asking, so a partial
default would silently put every **Entity** of another **Media type** at the
end.

This rule scopes reads, not bitmaps. Filter bitmaps, Grouper bucket bitmaps and
Order lists live in the one universe `U` across all **Media types**. **Media
type** only decides which read applies to an **Entity**.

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

A sort hook returns zero or more Lua values. Each value is a string, a finite
number, or `nil`. The return count is the hook tuple length. Lua preserves
trailing `nil` values in a multiple return, so the hook tuple keeps every slot.
Tables, booleans, `NaN`, and infinities are errors. An empty string is a valid
string value, and `nil` is the only missing value.

Zero values or all-`nil` values mean keyless. A named Order that does not cover
an **Entity**'s **Media type** also gives that **Entity** no hook key. Keyless
**Entities** form a tail after every keyed tuple, ordered by
`(media_type, id)`.

A keyed tuple has at least one non-null hook slot. The engine keeps the hook
tuple separate from the appended identity and compares them in order:

1. Compare the hook tuples slot by slot.
2. Numbers compare numerically. Strings use natural order (`Track 2` before
   `Track 10`). A number sorts before a string. A string or number sorts before
   `nil`.
3. A shorter tuple that is a prefix of a longer tuple sorts first.
4. When the hook tuples are equal, compare `(media_type, id)` naturally.

The identity is never compared against a hook slot. The appended pair is the
**Media type** and the id. Within one **Media type**, the **Media type** part is
constant. Across **Media types**, it sorts before the id, so the order is total
without the caller grouping by type.

Examples:

```
return "Aphex Twin"
  hook tuple: ("Aphex Twin")
  identity:   ("album", "AFX - 2005 - Hangable Auto Bulb")

return "2005", "Hangable Auto Bulb"
  hook tuple: ("2005", "Hangable Auto Bulb")
  identity:   ("album", "AFX - 2005 - Hangable Auto Bulb")

return "Aphex Twin", nil, "Hangable Auto Bulb"
  hook tuple: ("Aphex Twin", nil, "Hangable Auto Bulb")

return nil
  keyless, ordered in the tail by identity
```

A tuple `("Aphex Twin")` is a prefix of `("Aphex Twin", "1996")` and sorts
first. A tuple `("Aphex Twin", nil)` keeps its second slot, so it sorts after
`("Aphex Twin", "1996")` and before keyless entities.

Because `(Media type, id)` is unique, no two **Entities** produce the same key.
The order is total, so it never depends on insertion order, uid order or the
order a pass happened to recompile **Entities** in.

The comparator compares the finished hook tuple and then the identity. The
identity part can be a precomputed identity rank that encodes `(media_type, id)`
natural order, so the comparator does no id lookup.

### 7. Order set form and sequence form

Every Order produces two forms with the same name.

The **set form** `{ "order": "name" }` contains every keyed **Entity**. A
keyed tuple has at least one non-null hook slot. An **Entity** with zero return
values, an all-`nil` hook tuple, or an uncovered **Media type** is keyless and
outside the set.

The **sequence form** `{ "order": "name" }` contains the full universe `U` in the
Order's sequence, including the keyless tail.

The `default` Order is the identity order over `(Media type, id)`. Its set form
contains every **Entity**. Its sequence form is the identity sequence.

### 8. Set primitives

A set expression is `true`, `false`, or an object with exactly one of these key
sets:

1. `{ "media": "album" }`. All entities of that media type.
2. `{ "media": "album", "id": "X" }`. One entity.
3. `{ "filter": "owned" }`. One Filter bitmap.
4. `{ "grouper": "genre" }`. Entities with any bucket in that Grouper.
5. `{ "grouper": "genre", "key": "Noise" }`. One Grouper key bitmap.
6. `{ "order": "year" }`. The set form of an Order.
7. `{ "and": [...] }`, `{ "or": [...] }`, `{ "not": ... }`.

- An expression object has exactly one form. An unknown key, `{}`, or a wrong
  value type is an error that names the field and its path.
- Every leaf value is one string. A list of values is not a leaf value.
- Unknown Filter, Grouper, Order, and Media type names are errors.
- `and` intersects its child bitmaps. An empty `and` is `U`.
- `or` unions its child bitmaps. An empty `or` is the empty bitmap.
- `not` is the complement inside `U`.
- A known Media type and a known id that is absent from the index selects
  nothing.
- Every leaf is one bitmap over `U`. A unit that covers only some Media types
  has no bits set for the others. `not` of that leaf includes the other
  **Entities**, because they are in `U`.

### 9. Sequence primitive

The only sequence primitive is an Order reference `{ "order": "name" }`. It
walks the full universe in that Order's sequence, including the keyless tail. An
omitted sequence means the `default` Order.

### 10. Runtime boundary

Each read is compiled to Lua bytecode and each run gets a fresh value. The
bytecode chunks, their storage in the **Entity index**, their lifecycle, and the
parallel evaluation path belong to `specs/logic-runtime`.

### 11. Load-time rules

- A unit with no reads is an error.
- Every locator must parse, and its first step must be a declared **Media type**.
- Steps are not checked against declared Tags, Objects, Images, or Nodes. A
  well-formed read whose steps do not land gives `nil` at runtime.
- An Order takes exactly one read per **Media type** it covers.
- A declared `default` Order must cover every declared **Media type**.
- Duplicate locators inside one unit are an error.

### 12. Configuration and the wire

The locator spelling follows `specs/locator`. A Logic unit declares lock-rooted
locators under `reads`; it never declares a wire target and never carries an id.
A unit with no reads fails the load.

Configuration `init.lua` has no once-only side effects. The runtime opens one VM
per worker and runs `init.lua` in each.

### 13. Logic units

`INIT` and `LOGIC_UPDATE` carry `filters`, `groupers` and `orders`, each a flat
map of name to an entry. Every entry carries `label`. A Grouper and an Order also
carry `reverse`. A Grouper also carries `index` and `count`. Only an **Order**
named `default` has special meaning. A **Filter** named `default` is a normal
Filter.

Logic units are Filters, Groupers, and Orders. Configuration declares Filters,
Groupers, and Orders. Presets in `specs/presets` are containers over Logic
Units.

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

The third row is a real trap. Some albums store `genre` as a one-element list,
so `g == "Noise"` is false even when the list holds `Noise`.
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
  select = function(v) return v end,
})
```

| Entity | Run 1: `tags.genre` | Run 2: `tags.styles` | Buckets |
| --- | --- | --- | --- |
| `Boards of Canada - 2005 - The Campfire Headphase` | `"Electronic"` | `{"Post Rock", "Downtempo", "Ambient"}` | Electronic, Post Rock, Downtempo, Ambient |
| `Hijokaidan - 1997 - Ferocity Of Practical Life` | `"Noise"` | `"Noise"` | Noise, once |
| `Aphex Twin - 1996 - Richard D. James Album` | `"Electronic"` | `nil` | Electronic |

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
    return t.date and t.date:sub(1, 4), t.album
  end,
})
```

| Entity | Hook returns | Key |
| --- | --- | --- |
| `Aphex Twin - 1996 - Richard D. James Album` | `"1996", "Richard D. James Album"` | `["1996", "Richard D. James Album", "album", …]` |
| `AFX - 2005 - Hangable Auto Bulb` | `"2005", "Hangable Auto Bulb"` | `["2005", "Hangable Auto Bulb", "album", …]` |
| `Alva Noto - 2006 - For` | `"2006", "For"` | `["2006", "For", "album", …]` |
| `Merzbow - 2009 - Shirasagi: 13 Japanese Birds Pt. 11` | `"2009", "Shirasagi: 13 Japanese Birds Pt. 11"` | `["2009", …, "album", …]` |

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
parent is the root, so it declares `album` and keeps working. It does not widen
the reads of the other units.

### One Grouper across two Media types

```lua
datamile.grouper("genre", {
  reads = { "album.tags.genre", "film.tags.genre" },
  select = function(v) return v end,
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
View can mix **Media types**, or select one **Media type** in its set.

### Order set form and sequence form

```lua
datamile.order("year", {
  reads = "album.tags.date",
  sort = function(date) return date end,
})
```

- `{ "order": "year" }` in a set contains albums with a non-null year key.
- `{ "order": "year" }` as a sequence contains every album, with keyless albums
  at the tail.
- `{ "order": "default" }` in a set contains every entity, and as a sequence it
  is identity order over `(media type, id)`.

## Testing Decisions

- **What makes a good test:** the observable contract at a real seam. A test
  writes a real `init.lua` and real **Lock** JSON, then asserts what a unit
  produced or the exact error text. It never inspects bytecode, the cache shape
  or the internal key representation, because those can change without changing
  what a user sees.
- **Seam 1, configuration load.** The existing `MediaVm::evaluate_config` tests
  run a real `init.lua` from a temporary directory. They cover: a malformed read
  locator, an undeclared media type, a unit with no reads, an Order with two
  reads for one **Media type**, a duplicate locator, a `default` Order that
  covers every declared **Media type**, a `default` Order with partial coverage,
  and the derived **Media types**.
- **Seam 2, one evaluation.** The existing `MediaVm` logic tests run a real
  **Lock** against a real config. They cover: each return contract, a wrong type
  naming the unit and the locator, `nil` for an absent field, a read whose steps
  do not land giving `nil`, a list value, two reads contributing twice, a hook
  that writes to its value without changing the next run, and a throwing hook
  failing one **Entity**.
- **Seam 3, the finished order and primitives.** The existing `datamile-logic`
  tests build an index and assert the resolved order and primitive behaviour.
  They cover: equal keys ordered by `(media_type, id)`, a keyless **Entity**
  last, an **Entity** whose **Media type** is not covered by a named Order
  sorting last, a multi-value tuple key, trailing and middle `nil` slots, an
  empty string as a valid string value, all-`nil` and zero-value keyless tuples,
  table, boolean, `NaN`, and infinity rejection, a prefix shorter tuple sorting
  first, mixed number and string slots, the same order across **Media types**,
  the same order after a recompile that changes uids, the Order set form, the
  Order sequence form, the `default` set containing all entities, every set
  primitive, unknown names, missing id selecting nothing, empty `and`, empty
  `or`, and `not` over `U`.
- **Seam 4, the end-to-end Daemon path.** One `TestServer` test loads a real
  config and asserts a view and a filter membership. It uses the supported
  config load and reload path, not `/api/reload` or `/api/reset`. This is the
  highest seam and the slowest, so it carries one scenario, not the contract
  details.
- **No new seams.** Every behaviour above is visible at one of these four, and
  three of them already exist.
- **Runtime unit tests** live in `specs/logic-runtime`.
- **Prior art:** `crates/datamile-domain/src/lua_tests.rs`,
  `crates/datamile-logic/src/tests.rs`, and the reload tests in
  `crates/datamile-tests`.

## Out of Scope

- The content-addressed result cache: keying a unit's result by its code hash
  and its input value. It needs the read model first, and it needs a decision
  about impure hooks.
- Proving or sandboxing hook purity. One real config reads `os.date("%Y")`, so a
  cached result would freeze the year until the code changed.
- The View request, projection, response, and groups. `specs/api-view` owns
  those.
- Presets and their composition fields. `specs/presets` owns those.
- The bytecode runtime, which `specs/logic-runtime` owns.
- The action contract, which `specs/api-x` owns, and the locator shape, which
  `specs/locator` owns.
- Schema validation of read steps against declared Tags, Objects, Images, or
  Nodes.

## Further Notes

- **This spec owns Logic evaluation and its primitives.** The View API and its
  tree are `specs/api-view`, the locator shape is `specs/locator`, Presets are
  `specs/presets`, and the bytecode runtime is `specs/logic-runtime`.
- **One universe.** Filter bitmaps, Grouper bucket bitmaps, Order sequences and
  Order set forms live in one uid space over all **Media types**. A unit that
  covers only some Media types has no bits set for the others. **Media type**
  scopes reads and read chunks only.
- **A parent read is per unit.** One unit that names the root pays for that read
  alone. It does not widen the reads of the other units.
- **A parent read makes `d.get` inside a hook unchecked.** A leaf locator
  narrows what the hook reads. A parent read lets the hook read anything under
  it, and a typo there is `nil` at runtime. Leaf locators are the form to
  prefer, and the docs must say so.
- **Hooks must tolerate the shape the Lock holds.** A tag can be a scalar on
  some albums and a one-element list on others. A leaf locator exposes that
  difference directly.
- **An Order has two forms.** The set form selects the keyed head, meaning hook
  tuples with at least one non-null slot. The sequence form orders the full
  universe, including the keyless tail. The `default` Order is identity order
  and its set form contains every entity.

## Glossary updates

Apply these to `GLOSSARY.md` when this spec is implemented.

- **Locator**: a chain of steps into any table. A dotted string or a `Steps`
  list.
- **Step**: a key or a 1-based index inside a table.
- **Steps**: a list of steps. May be empty, which is the identity path.
- **Read**: a lock-rooted locator declared in a Logic unit's `reads`. A unit runs
  once per Entity per covering read. Coverage comes from the first step.
- **Logic unit**: a Filter, Grouper, or Order declared in configuration. It
  declares one or more reads and a hook.
- **Filter**: a Logic unit whose hook returns true, false, or nil. True adds the
  Entity.
- **Grouper**: a Logic unit whose hook returns a bucket name, a list of bucket
  names, or nil.
- **Order**: a Logic unit whose hook returns zero or more strings, finite
  numbers, or nil. The return list is the sort key tuple.
- **Set primitive**: one leaf or combinator in a set expression. It produces one
  bitmap over `U`.
- **Sequence primitive**: an Order reference that walks the full universe in
  sequence order.
- **Order set form**: the set primitive form of an Order. It contains keyed
  Entities whose hook tuple has at least one non-null slot.
- **Logic units**: the declared filters, groupers, and orders carried on `INIT`
  and `LOGIC_UPDATE` with labels and kind-specific metadata. Replaces the old
  term "Logic manifest".
- Remove **Library**, **Shelf**, **Cabinet**, and **Logic manifest** from the
  glossary. Configuration declares no Library, Cabinet, or Shelf.
