# `d.tbl`

Helpers for key-value maps. The data comes first in every call.

```lua
d.tbl.extend(behavior, ...)
d.tbl.deep_extend(behavior, ...)
d.tbl.contains(tbl, value, opts?)
d.tbl.filter(tbl, fn)
d.tbl.map(tbl, fn)
d.tbl.keys(tbl)
d.tbl.values(tbl)
d.tbl.count(tbl)
d.tbl.isempty(tbl)
d.tbl.islist(v)
d.tbl.empty_dict()
d.tbl.invert(tbl)
d.tbl.copy(tbl)
d.tbl.deepcopy(tbl, noref?)
d.tbl.deep_equal(a, b)
d.tbl.spairs(tbl)
```

## Merging

### `d.tbl.extend(behavior, ...)`

Returns a new table with every source merged in. The sources stay unchanged.

`behavior` is a mode name or a function.

| Mode | Rule |
| --- | --- |
| `"force"` | A later value wins. |
| `"keep"` | The first value wins. |
| `"error"` | A duplicate key raises an error. |

A function has the form `function(key, old, new)` and returns the merged value.

The call skips a `nil` source. Any other non-table source raises an error, and
so does an unknown mode name. A call with no source returns an empty table.

```lua
d.tbl.extend("force", { a = 1 }, { a = 2, b = 3 }) -- { a = 2, b = 3 }
d.tbl.extend("keep", { a = 1 }, { a = 2 })         -- { a = 1 }
d.tbl.extend("error", { a = 1 }, { a = 2 })        -- error
d.tbl.extend(function(_, old, new) return (old or 0) + new end, { a = 1 }, { a = 2 }) -- { a = 3 }
```

### `d.tbl.deep_extend(behavior, ...)`

The same as `d.tbl.extend`, but two maps merge at every depth. `{}` counts as a
map here, so a source map merges into an empty target map.

A list is a value. It replaces the target list and is never joined.

```lua
d.tbl.deep_extend("force",
  { album = { title = "x", tags = { "a" } } },
  { album = { year = 2024, tags = { "b" } } })
-- { album = { title = "x", year = 2024, tags = { "b" } } }
```

## Lookup

### `d.tbl.contains(tbl, value, opts?)`

Returns `true` when `value` occurs in the map. It compares with `==` over every
value.

A non-table returns `false`.

| Option | Default | Effect |
| --- | --- | --- |
| `predicate` | `false` | Treat `value` as `function(v)` and return `true` for the first match. |

An unknown option key, a non-boolean `predicate`, a `predicate` request with a
non-function `value`, or an `opts` that is not a table raises an error.

```lua
d.tbl.contains({ genre = "ambient" }, "ambient") -- true
d.tbl.contains({ 10, 20, 30 }, function(v) return v > 25 end, { predicate = true }) -- true
d.tbl.contains("not a table", "x")               -- false
```

## Transforms

A non-table, or a `fn` that is not a function, raises an error.

### `d.tbl.filter(tbl, fn)`

Returns a new map with the entries that `fn(value, key)` accepts. The keys stay
as they are.

```lua
d.tbl.filter({ a = 1, b = 2, c = 3 }, function(v) return v % 2 == 1 end)
-- { a = 1, c = 3 }
```

### `d.tbl.map(tbl, fn)`

Returns a new map with `fn(value, key)` in every entry. The keys stay as they
are. A `nil` result drops that entry.

```lua
d.tbl.map({ a = 1, b = 2 }, function(v, k) return k .. "=" .. v end)
-- { a = "a=1", b = "b=2" }
d.tbl.map({ a = "keep", b = "drop" }, function(v) if v == "drop" then return nil end return v end)
-- { a = "keep" }
```

## Inspection

`d.tbl.keys`, `d.tbl.values`, and `d.tbl.count` raise an error for a non-table.

### `d.tbl.keys(tbl)` and `d.tbl.values(tbl)`

Return the keys or the values as a new list. The order is the `pairs` order of
the map, so use `d.tbl.spairs` when the order matters.

### `d.tbl.count(tbl)`

Returns the number of entries.

### `d.tbl.isempty(tbl)`

Returns `true` for an empty table. A non-table returns `false`.

### `d.tbl.islist(v)`

Returns `true` when `v` is a contiguous 1-based sequence. `{}` is a list, a map
is not, a table with a hole is not, and `d.tbl.empty_dict()` is not.

### `d.tbl.empty_dict()`

Returns a new table that marks itself as an empty map. `d.json.encode` and
`d.toml.encode` write it as `{}`. A plain `{}` is a list, so `d.json.encode`
writes it as `[]`.

Writing a key into the marked table clears the marker.

```lua
d.json.encode({})              -- "[]"
d.json.encode(d.tbl.empty_dict()) -- "{}"
```

## Copying and comparing

### `d.tbl.invert(tbl)`

Returns a new map of the form `{ [value] = key }`. The source stays unchanged.

Two keys with the same value raise an error, because the result can hold only
one of them.

```lua
d.tbl.invert({ a = 1, b = 2 }) -- { [1] = "a", [2] = "b" }
d.tbl.invert({ a = 1, b = 1 }) -- error
```

### `d.tbl.copy(tbl)`

Returns a shallow copy. The copy gets the metatable of the source, when the
source has one. A non-table raises an error.

### `d.tbl.deepcopy(tbl, noref?)`

Returns a deep copy. The call preserves a cycle in the source, so
`copy.self == copy` still holds.

`noref = true` turns off cycle tracking. Use it only when the input is a tree,
because a cycle then recurses without end.

A primitive comes back unchanged. A userdata or a thread raises an error.

### `d.tbl.deep_equal(a, b)`

Returns `true` when the two values have the same keys and the same nested values.
Primitives compare with `==`. A cycle in both values is safe.

## Ordered iteration

### `d.tbl.spairs(tbl)`

Returns an iterator that visits the entries in a fixed key order:

1. Numbers, ascending.
2. Strings, ascending.
3. Booleans, `false` before `true`.

A key of any other type raises an error, because its order is not stable
between runs.

```lua
for key, value in d.tbl.spairs({ b = 1, [10] = 2, a = 3, [2] = 4 }) do
  print(key, value) -- 2, 10, "a", "b"
end
```
