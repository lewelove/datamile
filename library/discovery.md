# Discovery

Owns: Media root and Node schema validation, the `init` directory rule, `select` candidate collection, candidate dedup and nesting rules.
Code homes: crates/datamile-domain

Discovery turns the declared Media roots into the directories that contain
Entities. Configuration load runs it once; a Reload runs it again.

## Media and Node declarations

A configuration declares Media types and Nodes with `d.media(name, def)`
and `d.node(name, def)`. The declaration names follow the shared name
rule in `config/config.md`: a non-empty string matching `[a-z0-9_]+` that
is not all digits, unique within its kind.

A Media root definition is a table. These fields carry a fixed meaning:

| Field | Type | Rule |
| --- | --- | --- |
| `init` | string | Required, non-empty. Absolute path, or a `~` or `~/...` path, of the directory the root scans. |
| `select` | function | Required. Takes the `init` path, returns the Entity root directories. |
| `id` | function | Required. Takes the entity `ctx`, returns the Entity id. |
| `ctx` | function | Optional. Takes and mutates the entity `ctx` before computed fields and `id`. |
| `tags`, `info`, `objects`, `images` | tables | Hooks attached with `tag`, `info`, `object`, and `image` methods. |
| `nodes` | list | Literal registered Node names, in output order. |

A Node definition has the same fields, with `select` required, `sort`
optional, and `init` and `id` unused. `sort`, when present, must be a
function.

The `tag`, `info`, and `object` methods take a name and a function. A `tag`
or `object` name is a non-empty string. An `info` name matches `[a-z0-9_]+`
and is not all digits (the character rule from `config/config.md`). A name
may repeat across methods, and each map keeps its own hook. A bad name or
hook fails and names the owner (`d.media '<name>'` or `d.node '<name>'`),
the method, and the name. A second call for the same method and name
replaces the earlier hook. The `image` method and its namespace rules are in
`library/images.md`.

```lua
d.media("album", {
  init = "~/library",
  select = function(dir) return d.fs.roots(dir, "album.toml") end,
  id = function(ctx) return ctx.tags.album end,
})

d.node("track", {
  select = function(ctx) return d.fs.files(ctx.path, { ext = { "flac" } }) end,
  sort = function(ctx) return ctx.info.tracknumber end,
})
```

The definition table carries no unknown-field rejection. Only the fields
above have meaning.

### Node lists

`def.nodes` is a list of literal Node names:

- Every entry is a non-empty string that names a declared Node. An
  unknown name fails `{owner}: unknown node '{name}'`.
- A non-string entry fails `{owner}: nodes must list literal node names`.
- A name may appear once in one list. A repeat fails `{owner}: node '{name}'
  is listed twice`.
- Node references are acyclic. A cycle fails `d.node cycle at '{name}'`.
- Every declared Node belongs to at least one Media root's node tree. An
  unattached Node fails `d.node '{name}' is not attached to any d.media`.

`{owner}` is `d.media '<name>'` or `d.node '<name>'`.

## Schema check

Configuration evaluation runs a schema check before any directory scan.
The check fails the load with the field named:

1. Each Media root name already passed the shared name rule at
   declaration, and is declared once: `d.media '<name>' is declared twice`.
2. `init` is a non-empty string: `d.media '<name>' has an empty or missing
   'init' path`.
3. `select` and `id` are functions: `d.media '<name>' is missing a select
   function`, `d.media '<name>' is missing an id function`.
4. Every root and Node in the tree has a valid name, a function `select`,
   and an optional `sort` that is a function. A bad node field fails with
   the media type, the dotted node path, and for `sort` the received type.
5. The rules in "Node lists" hold.

## Root discovery

For every Media root, in declaration order:

1. Expand a leading `~` or `~/...` in `init`, require an absolute path,
   and canonicalize it. A relative value fails `d.media '<name>' init must
   be an absolute path: <init>`. A value that is not an existing directory
   fails `d.media '<name>' init is not a directory: <init>`.
2. Call `select(canonical_init)` in Lua. It returns a list of paths. A
   non-list return fails `select must return a list of paths`. While
   `select` runs, the execution working directory is `canonical_init`; a
   relative `d.fs` path inside `select` resolves from it.
3. Admit each returned path: expand a leading `~` or `~/...`, require an
   absolute path, and canonicalize it. A relative path fails and names
   `d.media '<media_type>'`, `select`, and the raw path. A path that
   vanished fails `selected root vanished: <raw>`. A path that is not a
   directory fails `d.media '<media_type>' selected a non-directory:
   <path>`.
4. Drop repeats, keeping the first occurrence.

A failure for one Media type is kept per Media type and does not stop the
scan of the other Media types. Configuration load fails with the first
failure in declaration order: `d.media '<media_type>' discovery failed:
<error>`.

After the scan, no two discovered roots of the same Media type nest:

- Roots sort by `(media_type, dir)`.
- Two roots of the same Media type where one directory contains the other
  fail `root entities of media type '<media_type>' may not nest: <child>
  is inside <parent>`.
- Roots of different Media types may share a directory or nest freely.

## Watched directories

The init directories are the watch roots of the daemon. Every declared
Media root contributes its resolved `init` directory, even when `select`
returned no Entity root. The set is deduplicated and sorted.

## Boundaries

- `config/config.md` owns the declaration name rule and `d.media`/`d.node`
  call shapes.
- `library/compile.md` owns the compile of each discovered Entity root and
  the identity hook `id`.
- `library/compile.md` owns `select` use at node level.
- `library/images.md` owns the `image` method and image namespace rules.
- `model/locations.md` owns Entity root uniqueness within one Media type.
- `wire/system.md` owns the watcher that watches these directories.
