# `d.get`

Reads one nested value from one table.

```lua
d.get(target, path?)
```

`path` is one of three things:

- `nil`, which returns `target` itself,
- a dot string such as `"metadata.tracks.1.title"`,
- a list of keys and 1-based indexes, such as `{ "metadata", "tracks", 1 }`.

The call checks `path` before it reads `target`. A bad path raises an error even
when `target` is `nil`. The error starts with `d.get:`.

## Dot strings

A dot string splits on `.`. A segment of digits is a 1-based index. Any other
segment is a key. A hyphen stays part of the key, so `"release-group.id"` reads
a MusicBrainz document as written.

These paths fail:

- an empty string,
- a leading dot, a trailing dot, or two dots in a row: `""`, `".a"`, `"a."`,
  `"a..b"`,
- an index of zero or an index with a leading zero: `"a.0"`, `"a.01"`.

## Lists

A list must be a contiguous sequence that starts at 1. Each step is a non-empty
string or a whole number from 1 to `2^53 - 1`. `{}` is valid and returns
`target`.

A list step reads one key as written. A number reads the array key and a string
reads the string key. The call never tries the other key. With
`{ [1] = "array", ["1"] = "string" }`, the list `{ 1 }` returns `"array"` and
the list `{ "1" }` returns `"string"`.

## Missing steps

A valid path that does not resolve returns `nil`. A valid path on a target that
is not a table also returns `nil`. `false`, `0`, and `""` are real values and
come back unchanged.

```lua
local album = {
  metadata = {
    title = "Selected Ambient Works",
    tracks = { { title = "Xtal" }, { title = "Tha" } },
  },
  disabled = false,
}

d.get(album, "metadata.title")                       -- "Selected Ambient Works"
d.get(album, { "metadata", "tracks", 2, "title" })   -- "Tha"
d.get(album, "metadata.tracks.1.title")              -- "Xtal"
d.get(album, "metadata.missing")                     -- nil
d.get(album)                                         -- the album table
d.get(nil, "metadata")                               -- nil
d.get(album, "disabled")                             -- false
```

The call takes at most two arguments. A third argument fails.
