# `d.toml`

Reads and writes TOML text.

```lua
d.toml.encode(value)
d.toml.decode(text)
```

Both functions convert a Lua table the same way as `d.json`.

## `d.toml.encode(value)`

Returns TOML text. The output is pretty, so the call writes an array over
several lines.

The top level must be a table. A list or a scalar raises an error, because TOML
has no root array. A plain `{}` is an empty list, so it fails too; use
`d.tbl.empty_dict()` when you want an empty table.

The call sorts object keys and leaves out a `nil` field. `d.tbl.empty_dict()`
becomes an empty table.

A non-finite number is valid TOML. The call writes it as `inf` or `nan`.

The call raises an error for:

- A list or a scalar top level, including a plain `{}`.
- A function, a userdata, or a thread.
- A `null` inside an array. A Lua list cannot hold one, so this case cannot come
  from a pure Lua value.

```lua
d.toml.encode({ b = 1, a = "x" })          -- 'a = "x"\nb = 1\n'
d.toml.encode({ nested = { x = 1 } })      -- '[nested]\nx = 1\n'
d.toml.encode({ a = 1, b = nil })          -- 'a = 1\n'
d.toml.encode(42)                          -- error
d.toml.encode({ 1, 2 })                    -- error
d.toml.encode({})                          -- error; use d.tbl.empty_dict()
d.toml.encode(d.tbl.empty_dict())          -- ''
```

## `d.toml.decode(text)`

Returns the Lua value for the TOML text.

A TOML datetime becomes an ISO 8601 string, because Lua has no datetime type. An
empty table becomes a table with the `empty_dict` marker.

Invalid TOML raises an error.

```lua
d.toml.decode('year = 2024\nwhen = 2024-01-02T03:04:05Z').when
-- "2024-01-02T03:04:05Z"

d.toml.decode("[album") -- error
```
