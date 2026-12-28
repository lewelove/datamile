# `d.media` and `d.node`

```lua
d.media(name, def)
d.node(name, def)
```

The media schema. A Media root declares one media type. A Node declares a
repeated item inside an entity. The schema hooks run during Compile and produce
the Lock.

## Registering a node

```lua
local track = d.node("track", {
    select = function(ctx)
        return d.fs.files(ctx.path, { ext = "flac", paths_only = true })
    end,
    sort = function(ctx)
        return { ctx.info.tracknumber }
    end,
})
track.tag("title", function(ctx) return ctx.location.path end)
track.info("tracknumber", function(ctx) return d.str.leading_int(ctx.location.path) end)
```

A node is registered once and is global. Two roots can list the same node.

`d.node` returns the definition table, so `tag`, `info`, `object`, and
`image` attach to it.

| Field | Type | Meaning |
| --- | --- | --- |
| `select` | function | Required. Returns the node items for one parent. |
| `ctx` | function | Optional. Adds fields to the context of every item. |
| `sort` | function | Optional. Sorts this node's list. Must be a function. |
| `nodes` | list of strings | Optional. Child node names, in output order. |

A node name must match `[a-z0-9_]+` and must contain at least one letter or
underscore. An all-digit name is refused. A second node with the same name
fails the load. A node that no media root lists fails Phase 0.

## Registering a media root

```lua
local album = d.media("album", {
    init = "/music/library",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.albumartist .. " - " .. ctx.tags.album end,
    nodes = { "track", "bonus" },
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
```

`d.media` returns the definition table, so `tag`, `info`, `object`, and
`image` attach to it.

| Field | Type | Meaning |
| --- | --- | --- |
| `init` | string | Required. Non-empty absolute path or `~`/`~/...` path of the directory `select` walks. The engine canonicalizes it. |
| `select` | function | Required. Returns the root entity directories. |
| `id` | function | Required. Returns the entity id. |
| `ctx` | function | Optional. Adds fields to the context. |
| `nodes` | list of strings | Optional. Child node names, in output order. |

The name becomes a path segment under the cache, so it must match `[a-z0-9_]+`
and must contain at least one letter or underscore. A name that does not match
fails the load. A name used twice fails the load.

`init` is an output path: it is absolute after expanding a leading `~` or
`~/...`. A relative path fails the load and names the media type and `init`.
The engine canonicalizes the existing directory.

## The entity methods

Four methods attach hooks to a media root or a node:

```lua
entity.tag(name, fn)
entity.info(name, fn)
entity.object(name, fn)
entity.image(name, fn)
```

A `tag`, `object`, or `image` name must be a non-empty string. An `info` name
must match `[a-z0-9_]+` and contain a lowercase letter or underscore. The hook
must be a function. A bad name or hook fails with the owner, the method, and the name.
A second call for one method and name replaces the earlier hook. One name may
appear in several methods because each method keeps its own map. Every other
field belongs in the definition table.

## Context tables

A hook receives one context table. The engine fills some fields before the hook
runs.

While an Entity compiles, the execution working directory is its canonical
Entity dir. It stays the same for the root Entity and every Node in its tree,
so a relative `d.fs` call resolves from the Entity dir. Output paths returned
by hooks follow the absolute path rules on this page.

### Root Entity context

| Field | Value |
| --- | --- |
| `path` | the canonical entity directory |
| `location` | `{ kind = "dir", path = <entity dir> }` |

The `ctx` hook runs first and can add fields. Then the engine installs the
computed `tags`, `info`, and `objects` maps. The `id` hook can read all three.

### Node context

| Field | Value |
| --- | --- |
| `parent` | the context of the parent media root or node |
| `item` | the table `select` returned for a virtual node, else `nil` |
| `path` | the canonical path of a physical item, else the parent path |
| `location` | the item location, absent for a virtual node |

A location has one of two shapes:

| Kind | Fields |
| --- | --- |
| file | `path`, `mtime`, `byte_size` |
| dir | `path` |

`location.path` is the canonical absolute path. An item outside the entity
directory becomes a watched dependency.

The `ctx` hook runs first and can add fields. Then the engine installs the
computed `tags`, `info`, and `objects` maps. The `sort` hook runs after all
three maps finish, so it can read all three.

## Computed fields

`ctx.tags`, `ctx.info`, and `ctx.objects` are computed field maps. A Node
context also reserves `parent`. A write to a reserved context name fails and
names the owner and the reserved name.

- The `ctx` hook runs before the three maps exist. Reading a map during `ctx`
  returns `nil`.
- A field read runs that field hook on the first read, checks its shape, and
  caches the result, including `nil`. A later read returns the cached value.
  A `nil` result leaves the field out of the Lock and later reads return `nil`.
- Any tag, info, or object hook reads any other field of the same Entity or
  Node, in either declaration order. A Node hook reads parent fields through
  `ctx.parent.tags`, `ctx.parent.info`, and `ctx.parent.objects`.
- A read of a table value returns a fresh copy. Mutating the copy does not
  change the cached value or the Lock.
- Reading an undeclared field fails and names the owner, the map, and the
  field. Writing into a computed map fails.
- One evaluation stack spans all three maps. A cycle fails with
  `cyclic field dependency:` and the full chain of `<map>.<name>` entries, with
  the first field repeated at the end.
- `pairs` over a computed map forces every declared field in that map and
  yields copies of the present values.

The root force order is `ctx`, tags in byte-string name order, info in name
order, `id`, objects in name order, images, then child nodes. The Node force
order is `ctx`, tags, info, objects, `sort`, images, then child nodes. A read
can force a later field early, and an already cached field is skipped. The
first failing unread hook follows this order.

## Hooks

### `select`

The media root `select` runs with the canonical Init directory as its execution
working directory. It receives that canonical Init directory as a string and
must return a list of directory paths.

```lua
select = function(dir) return d.fs.roots(dir, "album.toml") end
```

- Each returned path is an output path: it is absolute after expanding a leading
  `~` or `~/...`. A relative path fails discovery and names the media type,
  `select`, and the raw path.
- A missing or non-directory path fails discovery.
- The engine canonicalizes every returned path and keeps a repeat once.

The node `select` receives the parent context. It can return:

| Return | Meaning |
| --- | --- |
| a table | a list with one item per entry, in list order |
| a string | one physical item at that path |
| `nil` | no items |

A list entry can be a path string or a table. Node `select` runs with the
canonical Entity dir as its execution working directory. A string item is an
output path: it is absolute after expanding a leading `~` or `~/...`, and a
relative item fails the compile naming the Node owner, `select`, and the raw
path. A missing path fails the compile. A table entry is a virtual item and
becomes `ctx.item`.

A virtual item has no location. It exists only in the lock.

### `id`

The hook returns the entity id. The value must not be empty. The engine converts
it to text.

```lua
id = function(ctx) return ctx.tags.albumartist .. " - " .. ctx.tags.album end
```

The id is the identity of the entity inside its media type. The entity index
refuses two entities of one media type that share an id, unless the older
directory no longer exists.

### `tag`

The hook returns one text tag value or `nil`.

| Return | Result |
| --- | --- |
| a non-empty string | one scalar tag |
| a non-empty list of non-empty strings | one list tag |
| `nil` | the tag is left out |

Rules:

- An empty string, an empty list, an empty object, or `null` fails the compile
  with `tag values must not be empty`.
- A number, a boolean, a non-empty object, or a list item that is not a string
  fails the compile with `tag values must be strings or string lists`.
- A one-item list stays a list in the Lock.
- The error names the declaring owner and the `tags.<name>` field.

```lua
album.tag("genre", function(ctx)
    return { "Jazz", "Modal" }
end)
```

### `info`

The hook returns one info value or `nil`.

| Return | Result |
| --- | --- |
| a string, integer, finite float, or boolean | one scalar info value |
| a homogeneous list of scalars | one list info value |
| `nil` | the field is left out |

Rules:

- Integer and float share one number kind, so `{ 1, 2.5 }` is valid. A list
  that mixes numbers, strings, or booleans fails with
  `info lists must be homogeneous`.
- An empty string, an empty list, an empty object, and `null` fail with
  `info values must not be empty`.
- A non-empty object or a nested list fails with
  `nested tables are not info values`.
- A non-finite number fails with `info numbers must be finite`.
- An integer outside signed 64 bits fails with
  `integer info exceeds the i64 range`.

```lua
album.info("year", function(_ctx) return 1992 end)
album.info("labels", function(_ctx) return { "Warp", "Sire" } end)
```

### `object`

The hook returns any value that the shared value conversion accepts. `nil`
leaves the object out.

```lua
album.object("meta", function(_ctx) return { owned = true } end)
```

- The hook result converts through the standard Lua-to-JSON value conversion
  before it is cached. Readers and the Lock see the same tree.
- Empty strings, empty arrays, empty objects, and stored `null` values stay in
  the stored object JSON.
- Object keys sort recursively in byte-string order, so two equal objects
  produce equal bytes.
- A non-finite number fails with `object numbers must be finite` and names the
  owner and field before conversion.
- A value that the conversion cannot encode fails and names the owner and
  field.
- A stored object `null` reads as an absent Lua key, and Lua encoding writes
  only present keys.
- A hook reads another field through the computed maps in "Computed fields".
- A cycle across tag, info, and object fields fails the compile with the full
  field chain.

### `image`

The hook returns one image specification, a list of specifications, or `nil`.

```lua
album.image("main", function(ctx)
    local path = d.fs.joinpath(ctx.path, "cover.png")
    if not d.fs.exists(path) then
        return nil
    end

    return {
        edit = { fit = { "crop", 32, 32 }, filter = "lanczos" },
        sources = { path },
    }
end)
```

| Key | Value |
| --- | --- |
| `sources` | one path or a list of paths |
| `edit` | optional resize |

- Image hooks run with the canonical Entity dir as their execution working
  directory, so a relative `d.fs` call inside the hook resolves from the Entity
  dir.
- A source path is an output path: a non-empty source is absolute after
  expanding a leading `~` or `~/...`. A relative source fails the compile and
  names the owner, the image namespace, and the source path.
- The Lock stores the canonical absolute source path.
- A missing file, a directory, and a file that does not decode are skipped.
- An empty `sources` list emits no entry.
- A namespace with no entry is left out of the lock.
- A source outside the entity directory becomes a watched dependency.

`edit` is a presence switch. Without it, the master is an untouched copy of the
source. With it, the source is resized.

| Key | Value |
| --- | --- |
| `fit` | required: `{ mode, width, height }` |
| `filter` | optional, default `catmullrom` |

A fit mode is `"crop"` or `"inside"`. A dimension must be a whole number from
`1` to `4096`. A filter name is one of `box`, `bilinear`, `catmullrom`,
`gaussian`, `hamming`, `lanczos`, or `mitchell`.

A malformed specification fails the compile and names the image. That covers:

- an empty `edit`,
- an `edit` without `fit`,
- an unknown key inside `edit`,
- an unknown key at the top level,
- `fit` or `filter` at the top level instead of inside `edit`,
- a non-table specification,
- a bad dimension or an unknown fit mode,
- a `sources` value that is not a string or a list of strings.

A resize to the exact source size collapses to an untouched copy. The lock
entry then has no `edit`.

### `sort`

A node `sort` returns one sort value.

```lua
sort = function(ctx) return { ctx.info.tracknumber, ctx.tags.title } end
```

A node sort value can be `nil`, a boolean, a finite number, a string, or a
flat list of those values. A list can hold `nil` holes. A nested table, a map
key, an index below 1, a non-finite number, a function, or a thread fails the
compile and names the node.

The engine sorts a node list when its node declares `sort`. The order is:

1. The sort value, ascending.
2. For equal values, a physical item before a virtual one.
3. For two physical items, the path in natural order.
4. For two virtual items, the order `select` returned.

A `nil` sort value sorts last.

## The engine readers

The engine adds two readers to `d.fs`.

### `d.fs.read_audio(path)`

Returns the tags and the stream facts of one audio file.

```lua
{
    path = "<canonical path>",
    tags = { artist = "Aphex Twin", genre = { "Ambient", "IDM" } },
    physics = {
        file_size = 0,
        mtime = 0,
        duration_ms = 0,
        sample_rate = 0,
        bit_depth = nil,
        channels = 0,
        audio_bitrate = 0,
        overall_bitrate = 0,
        format = "Flac",
    },
}
```

- A tag name is lowercased. Every run of characters outside `a-z` and `0-9`
  becomes one `_`, and the ends are trimmed.
- An empty or whitespace-only tag value is skipped. A key with no remaining
  value is absent.
- One tag value is a non-empty string. A repeated tag with distinct values
  becomes a non-empty list of non-empty strings.
- A missing file, an unreadable file, and a file that is not audio raise an
  error.
- The result is cached per file.

### `d.fs.read_image(path)`

Returns the header of one image.

```lua
{ width = 8, height = 8, format = "png" }
```

- A missing file, a directory, and a file that does not decode return `nil`.
- `format` is the lowercased format name.
- The result is cached per file, and an image render of the same file reuses
  it.

## Phase 0 checks

The engine validates the schema before it touches any directory. A failure
stops the load.

| Check | Error |
| --- | --- |
| the media root name matches `[a-z0-9_]+` and is not all digits | the name must be safe as a path segment |
| the media root name is unique | duplicate media root name |
| `init` is a non-empty string | empty or missing `init` |
| `select` is a function | missing select function |
| `id` is a function | missing id function |
| every listed node is registered | unknown media node |
| a node is listed once | the node is listed twice |
| a node does not contain itself | a node cycle |
| every node has `select` | the node is missing a select function |
| every node `sort` is a function | the sort must be a function |
| every declared node is attached to a media root | the node is not attached to any media root |

## Phase 1 checks

Discovery runs each media root's `select`. A discovery failure stops a load and
names the media type. During a daemon pass, a media root that fails on its own
is reported as a Failed event and skipped, so the rest of the pass continues.

| Check | Error |
| --- | --- |
| `init` is absolute after `~` expansion | names the media type, `init`, and the raw path |
| `init` is an existing directory | names the media type and path |
| each selected path is absolute after `~` expansion | names the media type, `select`, and the raw path |
| a selected path is a directory | the media root selected a non-directory |
| roots of one media type do not nest | the roots cannot nest |

Nesting across media types is allowed. A film entity can hold its soundtrack
album entity.

## The lock

A compile writes `<entity dir>/<media type>.lock.json`. The file holds one key:
the media type. The value has these fields:

| Field | Value |
| --- | --- |
| `id` | the id hook result |
| `location` | `{ kind = "dir", path = <entity dir> }` |
| `tags` | the tag map, sorted by name |
| `info` | the info map, sorted by name |
| `objects` | the object map, sorted by key |
| `images` | one list per image namespace, sorted by name |
| `nodes` | one list per node name |

An empty section is left out. A node holds `location`, `tags`, `info`,
`objects`, `images`, and `nodes`, and leaves out what is empty.

One image entry holds:

| Field | Value |
| --- | --- |
| `address` | the 16-character content address of the master |
| `width`, `height` | the size of the stored master |
| `edit` | `{ fit, filter }`, absent for an untouched copy |
| `source.file` | `{ path, byte_size, mtime }`, with a canonical absolute path |

A node list keeps the order the sort hook decided, or the order `select`
returned when the node has no sort.

## A full example

```lua
local track = d.node("track", {
    select = function(ctx)
        return d.fs.files(ctx.path, { ext = "flac", paths_only = true })
    end,
    sort = function(ctx) return ctx.info.tracknumber end,
})
track.tag("title", function(ctx) return ctx.location.path end)
track.info("tracknumber", function(ctx) return d.str.leading_int(ctx.location.path) end)

local album = d.media("album", {
    init = "/music/library",
    select = function(dir) return d.fs.roots(dir, "album.toml") end,
    id = function(ctx) return ctx.tags.albumartist .. " - " .. ctx.tags.album end,
    nodes = { "track" },
})
album.tag("album", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).album
end)
album.tag("albumartist", function(ctx)
    return d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")).albumartist
end)
album.image("main", function(ctx)
    local path = d.fs.joinpath(ctx.path, "cover.png")
    return d.fs.exists(path) and { sources = path } or nil
end)
```
