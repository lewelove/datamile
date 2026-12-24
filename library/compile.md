# Compile

Owns: Entity compile hook order, node selection and sorting, dependency recording, dirty state and state files, chunk creation request, and compile failure behavior.
Code homes: crates/datamile-domain

Compile turns one discovered Entity root into a Lock, its bytecode
chunks, and its external dependency list. A write-mode compile also
writes the Lock and updates the Entity state entry. A preview compile
returns the same value and writes nothing.

## Entity compile

The Entity root directory is canonicalized. The compile then runs in one
fresh Lua environment with an empty per-Entity read memo, an empty
dependency set, and the compile guard active. The compile guard refuses
Lock file reads as defined in `model/lock.md`.

Hooks run in this order. A hook that returns `nil` contributes nothing.

1. `ctx` starts as `{ path = <root>, location = <dir location> }`. The
   root `ctx` hook, when declared, runs first.
2. Root tags build from `def.tags`. Each declared tag hook runs once with
   the entity `ctx`. Tag names and values follow `model/lock.md`.
3. The `id` hook runs with `ctx` and must return a non-empty, non-nil
   value. The result converts with `tostring`. A failure to produce one
   fails `root id function returned an empty or nil value`.
4. Root objects materialize from `def.objects`. An object hook runs lazily
   on first read of its name, including a read inside a tag, `id`, or
   another object hook, and its result is remembered for the compile. A
   hook that reads itself or a cycle fails `cyclic object dependency on
   '<name>'`.
5. Root images run through `def.image(name, fn)` hooks; their specs follow
   `library/images.md`.
6. Child nodes build from `def.nodes`, in list order.

Two compiles never share a Lua value. A hook that mutates a table it
received sees only its own copy.

A non-finite float in any tag value fails the compile before the Lock is
written. This keeps tags from silently turning into `null`.

## Node compile

For each Node in `def.nodes`, the compile calls `child.select(ctx)`:

- A table result is a list: its array entries are the items, in order.
  A single non-nil non-table value is one item. `nil` produces no node.
- A string item is a path. It resolves against the Entity root and
  records the canonical location. A path that does not exist fails `node
  select returned a missing path: <raw>`.
- A table item becomes a virtual node. The table is `ctx.item`, and the
  node inherits the parent path.
- Any other type fails `node select returned <type>, expected a path or a
  table`.

Each node item builds `ctx` from the parent, then runs `ctx`, tags,
objects, images, and child nodes in the same way as the Entity root.

A Node location carries `kind: "file"` for a file, with `byte_size` and
`mtime` in whole seconds, and `kind: "dir"` for a directory with no size
or time. A path outside the Entity root records an external dependency.

### Node sort

When the Node definition declares `sort`, the hook runs after the node's
tags and objects, once per node item, and its result is the sort key of
that item.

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

- `d.fs` reads record the canonical path.
- Node locations outside the root that are files record their canonical
  path.
- Image sources outside the root record their canonical path.

The Entity's dependency list is the sorted set of external canonical
paths. Duplicates collapse.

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
atomic, and one write covers all entries of a Media type.

## Self-writes

Every Lock write uses the declared write path in `library/storage.md`. A
daemon Lock write records the target path and its temp path in the process
self-write set, so the watcher drops those paths and the Lock write does
not start another pass. Cache and state files live under the cache and
state roots that the watcher ignores by path ownership. The full write
contract is in `library/storage.md`.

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
- `model/lock.md` owns the Lock fields, normalization, and write contract.
- `model/locations.md` owns owner uniqueness and canonical paths.
- `library/images.md` owns the image hook result shape, master rendering,
  and address rule.
- `library/storage.md` owns `FileStat` and `FileStamp`, path expansion and
  resolution, atomic writes, and the object cache.
- `engine/runtime.md` owns the chunk handles and their evaluation.
- `engine/update.md` owns when a pass runs, which roots it compiles, and
  how the pass publishes the new index.
