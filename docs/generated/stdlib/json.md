# `d.json`

Reads and writes JSON text.

```lua
d.json.encode(value)
d.json.decode(text)
```

Both functions convert a Lua table the same way as `d.toml`, so a table means
the same thing in both formats.

## `d.json.encode(value)`

Returns JSON text.

A Lua table becomes a JSON array when its keys are exactly `1..#table`. Any
other table becomes an object. `d.tbl.empty_dict()` is always an empty object.

The call sorts object keys, so the output is stable between runs.

| Lua value | JSON |
| --- | --- |
| `nil` | `null` |
| `true`, `false` | `true`, `false` |
| an integer | a number |
| a finite float | a number |
| a string | a string |
| `{ 1, 2, 3 }` | `[1,2,3]` |
| `{}` | `[]` |
| `d.tbl.empty_dict()` | `{}` |
| `{ b = 1, a = 2 }` | `{"a":2,"b":1}` |

The call raises an error for:

- A non-finite number.
- A function, a userdata, or a thread.
- A table key that is not a string or an integer.

```lua
d.json.encode(42)                              -- "42"
d.json.encode({ 1, 2, 3 })                     -- "[1,2,3]"
d.json.encode({ b = 1, a = 2 })                -- '{"a":2,"b":1}'
d.json.encode(d.tbl.empty_dict())              -- "{}"
d.json.encode(0 / 0)                           -- error
```

## `d.json.decode(text)`

Returns the Lua value for the JSON text.

An empty JSON object becomes a table with the `empty_dict` marker. A decode then
encode therefore keeps `{}` and `[]` apart.

A JSON number becomes a Lua integer when it fits, and a float otherwise. A JSON
`null` becomes `nil`.

Invalid JSON raises an error.

```lua
d.json.decode('{"a":1}').a                       -- 1
d.json.encode(d.json.decode('{"a":{}}'))         -- '{"a":{}}'
d.json.encode(d.json.decode('{"a":[]}'))         -- '{"a":[]}'
d.json.decode("{")                               -- error
```

A JSON `null` inside an array leaves a hole, because Lua cannot hold `nil` as a
list item. Avoid `null` in an array when the value must survive a round-trip.
