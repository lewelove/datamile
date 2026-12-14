# `d.fn`

Helpers for presence tests and value tests.

```lua
d.fn.present(v, msg?)
d.fn.coalesce(...)
d.fn.check(v, kind)
```

## `d.fn.present(v, msg?)`

Returns `v` when it holds a value. A blank value raises an error.

A value is blank when it is `nil`, a string of only whitespace, or an empty
table. `false` and `0` are not blank.

`msg` replaces the default error text.

```lua
d.fn.present("Aphex Twin")               -- "Aphex Twin"
d.fn.present(0)                          -- 0
d.fn.present("")                         -- error: Value must be present and non-empty
d.fn.present(nil, "album needs a title") -- error: album needs a title
```

## `d.fn.coalesce(...)`

Returns the first argument that is not blank. Returns `nil` when every argument
is blank.

```lua
d.fn.coalesce(nil, "", "first") -- "first"
d.fn.coalesce(nil, false, true) -- false
d.fn.coalesce("", {}, nil)      -- nil
```

## `d.fn.check(v, kind)`

Returns `v` when it matches `kind`. Raises an error when it does not.

The call reads `kind` first. An unknown kind is an error even when `v` is `nil`
or `""`.

`nil` and `""` mean "not set". They return `nil` for every valid kind.

| Kind | Accepts |
| --- | --- |
| `"string"` | a string with at least one character |
| `"number"`, `"float"` | a finite number |
| `"integer"` | a finite number with no fraction |
| `"boolean"` | `true` or `false` |
| `"table"` | any table |
| `"list"`, `"array"` | a contiguous 1-based sequence |
| `"dict"`, `"object"` | a table that is not a non-empty list |
| `"datetime"` | an ISO 8601 date or an RFC 3339 timestamp |
| `"path"` | a non-empty string with no NUL byte |
| `"url"` | an RFC 3986 URI with a scheme and an authority |

An empty table passes `"list"`. An empty table passes `"dict"` too, because it
is not a non-empty list. `d.tbl.empty_dict()` passes `"dict"` and fails
`"list"`.

A `"datetime"` value is `YYYY-MM-DD`, or a full timestamp with `T`, `t`, or a
space between the date and the time, an optional fraction, and a required zone.
The call tests the calendar and the clock. `2023-02-29` fails, and so does
`24:00:00`. A second of `60` passes, for a leap second.

A `"url"` value needs a scheme, `://`, and a non-empty host. The scheme starts
with a letter. The one empty-host form is `file:///path`. Whitespace and
control characters fail.

```lua
d.fn.check("Aphex Twin", "string")          -- "Aphex Twin"
d.fn.check(42, "integer")                   -- 42
d.fn.check(2.5, "integer")                  -- error
d.fn.check(0 / 0, "number")                 -- error, NaN
d.fn.check({ 1, 2 }, "list")                -- { 1, 2 }
d.fn.check({ 1, 2 }, "dict")                -- error
d.fn.check("2024-02-29", "datetime")        -- "2024-02-29"
d.fn.check("2024-02-30", "datetime")        -- error
d.fn.check("/music/01.flac", "path")        -- "/music/01.flac"
d.fn.check("https://example.com", "url")    -- "https://example.com"
d.fn.check("example.com", "url")            -- error
d.fn.check(nil, "string")                   -- nil
d.fn.check("", "string")                    -- nil
d.fn.check("value", "bogus")                -- error: unknown kind
```

The error names the value it refused. For example:
`check: expected integer, got number 2.5`.
