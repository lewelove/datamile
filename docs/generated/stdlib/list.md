# `d.list`

Helpers for contiguous 1-based sequences. The data comes first in every call.

```lua
d.list.extend(dst, src, start?, finish?)
d.list.slice(list, start?, finish?)
d.list.contains(list, value)
d.list.filter(list, fn)
d.list.map(list, fn)
d.list.flatten(list)
d.list.unique(list, key?)
d.list.sum(list, fn?)
```

A list is a table whose keys are exactly `1..#list`. A table with a hole, a map,
or a non-table raises an error. Use `d.tbl` for maps.

A function argument must be a function. `d.list.unique` also accepts a field
name.

## `d.list.extend(dst, src, start?, finish?)`

Appends a range of `src` to `dst` and returns `dst`. The call changes `dst`.

`start` defaults to `1` and `finish` defaults to `#src`. A `false` bound
behaves like an omitted bound because the Lua `or` default applies first. A
present non-integer bound raises an error. `start` must be inside `1..#src`,
and `finish` must be inside `start..#src`.

An empty `src` adds nothing. A `start` or a `finish` on an empty `src` raises an
error.

```lua
d.list.extend({ 1 }, { 2, 3 })          -- { 1, 2, 3 }
d.list.extend({ 0 }, { 1, 2, 3, 4 }, 2, 3) -- { 0, 2, 3 }
```

## `d.list.slice(list, start?, finish?)`

Returns a new list with the requested range. The source stays unchanged. The
bounds follow the same rules as `d.list.extend`.

```lua
d.list.slice({ 1, 2, 3, 4 }, 2, 3) -- { 2, 3 }
d.list.slice({ 1, 2, 3 })          -- { 1, 2, 3 }
```

## `d.list.contains(list, value)`

Returns `true` when `value` occurs in `list`. It compares with `==`.

```lua
d.list.contains({ "rock", "pop" }, "pop") -- true
d.list.contains({ true, false }, false)   -- true
```

## `d.list.filter(list, fn)`

Returns a new list with the items that `fn(item, index)` accepts. The order stays
the same.

```lua
d.list.filter({ 1, 2, 3, 4 }, function(v) return v % 2 == 0 end) -- { 2, 4 }
d.list.filter({ "a", "b", "c" }, function(_, i) return i == 1 end) -- { "a" }
```

## `d.list.map(list, fn)`

Returns a new list with `fn(item, index)` in every slot. The order stays the
same.

A `nil` result raises an error, so the result can never have a hole.

```lua
d.list.map({ 1, 2, 3 }, function(v) return v * 2 end) -- { 2, 4, 6 }
d.list.map({ 1, 2 }, function(v) return nil end)      -- error
```

## `d.list.flatten(list)`

Returns a new list with every nested list unrolled, at any depth. A table that is
not a list is a value and stays as it is.

```lua
d.list.flatten({ 1, { 2, { 3, 4 } }, 5 }) -- { 1, 2, 3, 4, 5 }
d.list.flatten({ 1, {}, 2 })              -- { 1, 2 }
d.list.flatten({ 1, { a = 2 } })          -- { 1, { a = 2 } }
```

## `d.list.unique(list, key?)`

Returns a new list with the first item for every distinct key. The source stays
unchanged.

`key` is a function that reads the key of one item, or a field name. It defaults
to the item itself. An item whose key is `nil` is always kept. A field name on
an item that is not a table reads `nil`, so that item is kept too.

```lua
d.list.unique({ 1, 2, 1, 3 }) -- { 1, 2, 3 }
d.list.unique({ { id = 1 }, { id = 2 }, { id = 1 } }, "id") -- { { id = 1 }, { id = 2 } }
```

## `d.list.sum(list, fn?)`

Returns the sum of the items, or of `fn(item)` when `fn` is given.

Every item must be a number, or `fn` must return a number. An empty list returns
`0`.

```lua
d.list.sum({ 1, 2, 3 })                    -- 6
d.list.sum({ { n = 2 }, { n = 3 } }, function(x) return x.n end) -- 5
d.list.sum({})                             -- 0
```
