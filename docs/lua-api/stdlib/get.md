# `d.get`

Reads a nested value from one table.

```lua
d.get(tbl, ...)
```

Each argument after `tbl` is one key or one dot-separated path.

A path segment that looks like a whole number indexes the array part first. When
that slot is empty, the segment reads the string key instead.

The call returns `nil` when any of these is true:

- `tbl` is not a table.
- The call has no path argument.
- A step is missing.

`false`, `0` and `""` are real values. They come back unchanged.

```lua
local album = {
  metadata = {
    title = "Selected Ambient Works",
    tracks = { { title = "Xtal" }, { title = "Tha" } },
  },
  disabled = false,
}

d.get(album, "metadata.title")             -- "Selected Ambient Works"
d.get(album, "metadata", "title")          -- "Selected Ambient Works"
d.get(album, "metadata.tracks", 2, "title") -- "Tha"
d.get(album, "metadata.tracks.1.title")    -- "Xtal"
d.get(album, "metadata.missing")           -- nil
d.get(album)                               -- nil
d.get(nil, "metadata")                     -- nil
d.get(album, "disabled")                   -- false
```

A numeric path segment prefers the array slot. With
`{ [1] = "array", ["1"] = "string" }`, the path `"outer.1"` returns `"array"`.
The separate argument `"1"` returns `"string"`.
