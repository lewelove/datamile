# Compile

Owns: compile context and computed fields, Entity compile hook order, node selection and sorting, dependency recording, dirty state and state files, chunk creation request, and compile failure behavior.
Code homes: crates/datamile-domain

Compile turns one discovered Entity root into a Lock, its bytecode
chunks, and its external dependency list. A write-mode compile also
writes the Lock. A preview compile returns the same value and writes
nothing.

## Compile context

Every Entity and Node compile uses one `ctx` table. An error that names an
owner uses `d.media '<name>'` for an Entity and `d.node '<name>'` for a
Node. A field is named as `<map>.<name>`.

`ctx.tags`, `ctx.info`, and `ctx.objects` are reserved names on every
context. A Node context also reserves `parent` and holds it from the start,
set to the context of the parent Entity or Node. The `ctx` hook runs first.
A write to a reserved name fails and names the owner and the reserved name.
The three computed maps are absent while the `ctx` hook runs.

While an Entity compiles, the execution working directory is its canonical
Entity root directory. It stays the same for the root Entity and every Node
in its tree. A relative `d.fs` path resolves from the Entity root. Output
paths returned by hooks still follow `model/locations.md`.

```lua
local track = d.node("track", {
  select = function(ctx)
    return d.fs.files(".", { ext = "flac", paths_only = true })
  end,
})
track.tag("note", function(_ctx)
  return d.fs.read("notes.txt") -- reads <Entity root>/notes.txt
end)
```

After the `ctx` hook, the engine installs the three computed maps. Reading
a field name runs that field hook on first read. The result is checked
against the shape rules in `model/lock.md`, then cached, including `nil`.
Each hook runs at most once per Entity or Node. A later read returns the
cached value. A `nil` hook result leaves that field absent from the Lock,
and a later read returns `nil` from the cache.

- Any hook can read any tag, info, or object field of the same context.
  Declaration order has no meaning. A Node hook reads parent fields with
  `ctx.parent.tags`, `ctx.parent.info`, and `ctx.parent.objects`. Parent
  maps finish before child nodes build.
- A read of a table value returns a fresh copy. A hook can mutate its copy
  without changing the cached value or the Lock. Scalars and strings need
  no copy.
- Reading an undeclared name fails and names the owner, the map, and the
  name.
- Fields enter only through `tag`, `info`, and `object`.
- One evaluation stack spans all three maps. A read of a field already on
  the stack fails with `cyclic field dependency:` and names the full chain
  of `<map>.<name>` entries, with the first field repeated at the end.
- `pairs` over a computed map forces every declared field in the map and
  yields copies of the values that are present.

A tag hook result is `nil` or a value in the Tags shape. An info hook result
is `nil` or a value in the Info shape. An object hook result is `nil` or a
Lua value. Shape validation runs before value conversion. A non-finite
number in an info or object hook result fails with the shape error in
`model/lock.md` and names the owner and field. The Lua value then converts
through `config/stdlib.md` to its JSON tree, which is cached before any
read, so a reader and the Lock see the same tree. A hook result outside its
shape or a conversion failure fails the compile when its hook runs and
names the owner and the field.

## Entity compile

The Entity root directory is canonicalized. The compile then runs in one
fresh Lua environment with an empty per-Entity read memo, an empty
dependency set, and the compile guard active. The compile guard refuses
Lock file reads as defined in `model/lock.md`.

The force steps run in this order. A read pulls a later field or object
early. A step skips a field whose value is already cached. Each force step
visits names in byte string order.

1. `ctx` starts as `{ path = <root>, location = <dir location> }`. The
   root `ctx` hook, when declared, runs first.
2. Tags force in name order.
3. Info forces in name order.
4. The `id` hook runs with `ctx` and must return a non-empty, non-nil
   value. The result converts with `tostring`. A failure to produce one
   fails `root id function returned an empty or nil value`. `id` can read
   any tag, info, or object field.
5. Objects force in name order.
6. Images run through `def.image(name, fn)` hooks; their specs follow
   `library/images.md`.
7. Child nodes build from `def.nodes`, in list order.

The force order decides which error reports first when several unread
hooks fail. It does not limit what a hook can read.

Two compiles never share a Lua value. A hook that mutates a table it
received sees only its own copy.

## Node compile

For each Node in `def.nodes`, the compile calls `child.select(ctx)`:

- A table result is a list: its array entries are the items, in order.
  A single non-nil non-table value is one item. `nil` produces no node.
- A string item is a path that is absolute after expanding a leading `~`
  or `~/...`. A relative item fails and names the node owner, `select`,
  and the raw path. The absolute path canonicalizes and records the
  canonical location. An absolute path that does not exist fails `node
  select returned a missing path: <raw>`.
- A table item becomes a virtual node. The table is `ctx.item`, and the
  node inherits the parent path.
- Any other type fails `node select returned <type>, expected a path or a
  table`.

Each node item builds its own `ctx` with these starting fields: `parent`
set to the parent context, `path` set to the canonical item path (the same
value as `location.path`) for a physical item or the parent context path
for a virtual item, `location` for a physical item, and `item` for a
virtual item. Parent `ctx`
fields stay on `parent` and are not copied onto the node `ctx`. The force
steps run in this order. A read can pull a later field early, and a cached
field is skipped.

1. The node `ctx` hook, when declared.
2. Tags force in name order.
3. Info forces in name order.
4. Objects force in name order.
5. The `sort` hook, when declared.
6. Images run.
7. Child nodes build in `def.nodes` order.

A Node location carries `kind: "file"` for a file, with `byte_size` and
`mtime` in whole seconds, and `kind: "dir"` for a directory with no size
or time. A path outside the Entity root records an external dependency.

### Node sort

When the Node definition declares `sort`, the hook receives the node `ctx`
and runs after the node's tags, info, and objects, once per node item. Its
result is the sort key of that item.

- Each node list that carries sort keys sorts by key, then by location
  tie, then by select index.
- A location tie orders physical locations by natural path order, and a
  physical location sorts before a virtual node.
- A list whose items lack a sort key keeps select order.
- Sorting rewrites node list order; it does not renumber anything.

Sort key comparison orders by type first: boolean, then number, then
string, then tuple, then `null`. Numbers compare numerically across
integers and floats, strings in natural string order, and tuples slot by
slot with a shorter prefix first. A key may be a scalar or a list of
scalars; a null key sorts last.

## Dependencies

Every file read through `d.fs` during a compile is a dependency. A file
inside the Entity root is internal and tracked by its directory walk. A
file outside the Entity root is external:

- `d.fs` reads record the resolved absolute path: canonical for an
  existing file, and the resolved path with its canonical existing prefix
  for a missing file.
- Node locations outside the root that are files record their canonical
  path.
- Image sources outside the root record their canonical path.

The Entity's dependency list is the sorted set of external resolved
absolute paths. Duplicates collapse.

## Lock and chunks

The typed Lock serializes with `model/lock.md`. The compile then builds
the Entity chunks from the Lock bytes, as described in `engine/runtime.md`:
one full-lock chunk and one read chunk per read locator that covers the
Media type. Chunk building runs for a write compile, a preview compile,
and a lock scan.

## Dirty tracking

Compile state lives in one state file per `(config path hash, cache root,
media type, init path hash)`:

```
<cache_root>/configs/<config-hash>/roots/<media_type>/<init-hash>/state.json
```

The file holds a map from canonical Entity root directory to the state
entry for that root. The state is pretty JSON with sorted keys. A missing
state file is an empty state. A corrupt state file fails the state load.

A state entry holds `files` and `lock_stat`:

- `files` maps every path under the Entity root, plus every external
  dependency path, to `FileStat { mtime, size }`. `mtime` is nanoseconds
  since the Unix epoch. A path that vanished is absent.
- `lock_stat` is the `FileStat` of the Entity's Lock file as read after
  the last compile.

A discovered root is dirty when any of these holds:

1. No state entry exists for the root.
2. `lock_stat` is absent.
3. The set of files under the root, or any of their stamps, differs from
   `files`. A count difference is a difference.
4. An external dependency stamp differs or the file is gone.
5. The Lock file on disk is missing or its stamp differs from `lock_stat`.

File walks follow symlinks, include regular files only, and skip
`.lock.json` files. A missing external file during the walk is dropped
from the set; any other metadata failure fails the walk.

A state entry is written only when its content changes. The write is
atomic, and one write covers all entries of a Media type. The Update pass
writes the state entry after it accepts the pass; `engine/update.md` owns the
commit rule.

## Self-writes

Every Lock write uses the declared write path in `library/storage.md`. A
daemon Lock write records the target path and its temp path in the process
self-write set, so the watcher drops those paths and the Lock write does
not start another pass. Compile state files live under the cache root that
the watcher ignores by path ownership. The full write contract is in
`library/storage.md`.

## Ingest

After a compile, the result enters the Entity index:

- The Entity root becomes a location owner with empty steps. Each node
  location becomes a location owner with steps `nodes.<name>.<1-based
  index>` down to that node. Canonicalization, owner uniqueness, and owner
  lookup belong to `model/locations.md`.
- Image entries become image lookups keyed by Image address, plus the
  `(namespace, address)` pairs stored on the record.
- An index upsert parses the Lock from its stored bytes. A Lock whose
  media type key does not match the Entity is treated as absent; any
  other parse error reports the parse error.

## Failure behavior

- A compile failure is per Entity root. The error names the failing hook
  or field, and the remaining roots in the same pass keep compiling.
- A failed Lua environment is dropped; the next Entity gets a fresh one.
- Compile errors leave no partial Lock: the Lock is written only after the
  full Entity builds and serializes.
- Image sources that are missing or not images are skipped; other image
  failures fail the Entity compile. The exact split is in
  `library/images.md`.
- A preview compile writes no Lock and no state entry. It still renders
  images, so a cached master may be written before a later hook fails.

## Boundaries

- `library/discovery.md` owns the Entity root list, `select` at root
  level, and the `id`/`select` presence checks.
- `model/lock.md` owns the Lock fields, value rules, and write contract.
- `model/locations.md` owns path admission, owner uniqueness, and canonical paths.
- `library/images.md` owns the image hook result shape, master rendering,
  and address rule.
- `library/storage.md` owns `FileStat` and `FileStamp`, path expansion and
  resolution, atomic writes, and the object cache.
- `engine/runtime.md` owns the chunk handles and their evaluation.
- `engine/update.md` owns when a pass runs, which roots it compiles, how the
  pass publishes the new index, and when the pass commits state entries.
