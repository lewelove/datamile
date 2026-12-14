# `d.str`

String helpers. Every function raises an error when an argument is not a string.

```lua
d.str.startswith(s, prefix)
d.str.endswith(s, suffix)
d.str.trim(s)
d.str.pesc(s)
d.str.uri_encode(s)
d.str.gsplit(s, sep, opts?)
d.str.split(s, sep, opts?)
d.str.word_count(s)
d.str.leading_int(s)
```

## `d.str.startswith(s, prefix)`

Returns `true` when `s` starts with `prefix`. The comparison is exact and case
sensitive. An empty prefix matches every string.

```lua
d.str.startswith("Aphex Twin", "Aphex") -- true
d.str.startswith("Aphex Twin", "aphex") -- false
d.str.startswith("Artist", "")          -- true
```

## `d.str.endswith(s, suffix)`

Returns `true` when `s` ends with `suffix`. The comparison is exact and case
sensitive. An empty suffix matches every string.

```lua
d.str.endswith("track.flac", ".flac") -- true
d.str.endswith("track.FLAC", ".flac") -- false
```

## `d.str.trim(s)`

Removes leading and trailing whitespace. Inner runs stay as they are.

```lua
d.str.trim("  Aphex Twin  ")       -- "Aphex Twin"
d.str.trim("Multiple   spaces")    -- "Multiple   spaces"
d.str.trim("   ")                  -- ""
```

## `d.str.pesc(s)`

Escapes every Lua pattern special character with `%`. Use it before you put
literal text into a Lua pattern.

```lua
d.str.pesc("100% [FLAC] (2024)") -- "100%% %[FLAC%] %(2024%)"
```

## `d.str.uri_encode(s)`

Percent-encodes every byte outside the RFC 3986 unreserved set: `A-Z`, `a-z`,
`0-9`, `-`, `.`, `_`, and `~`.

The function works byte by byte. One multi-byte UTF-8 character becomes one
escape per byte.

```lua
d.str.uri_encode("Aphex Twin") -- "Aphex%20Twin"
d.str.uri_encode("AZaz09-._~") -- "AZaz09-._~"
d.str.uri_encode("‽")          -- "%E2%80%BD"
```

## `d.str.gsplit(s, sep, opts?)`

Returns an iterator that yields one segment per call.

`sep` is a Lua pattern. Set `opts.plain = true` to treat it as literal text.

| Option | Default | Effect |
| --- | --- | --- |
| `plain` | `false` | Treat `sep` as literal text. |
| `trimempty` | `false` | Drop empty segments instead of yielding them. |

An empty `sep` yields one byte per segment.

An unknown option key, a value that is not a boolean, or an `opts` that is not a
table raises an error.

```lua
for part in d.str.gsplit("a,b,c", ",") do
  print(part)
end

d.str.gsplit("a.b", ".", { plain = true }) -- yields "a", "b"
```

## `d.str.split(s, sep, opts?)`

Returns a list with every segment that `d.str.gsplit` yields. It takes the same
`opts`.

An empty string with a non-empty `sep` returns one empty segment. A separator
that does not occur returns the whole string.

```lua
d.str.split(":aa::b:", ":")                  -- { "", "aa", "", "b", "" }
d.str.split("|x|y|z|", "|", { trimempty = true }) -- { "x", "y", "z" }
d.str.split("abc", "")                       -- { "a", "b", "c" }
d.str.split("whole", ";")                    -- { "whole" }
```

## `d.str.word_count(s)`

Counts the whitespace-separated tokens in `s`.

```lua
d.str.word_count("Selected Ambient Works") -- 3
d.str.word_count("   ")                    -- 0
```

## `d.str.leading_int(s)`

Returns the integer at the start of `s`, after optional whitespace. Returns `nil`
when `s` does not start with a digit.

```lua
d.str.leading_int("03 - Title.flac") -- 3
d.str.leading_int("3/12")            -- 3
d.str.leading_int("  12abc")         -- 12
d.str.leading_int("disc2")           -- nil
```
