# `d.fmt`

Display formatting for durations and byte counts.

```lua
d.fmt.duration(ms)
d.fmt.bytes(n)
```

Both functions accept only a finite number that is zero or more. A negative
number, `NaN`, an infinity, or a non-number raises an error. The error names the
bad input, so invalid math never becomes a string such as `-1:59`.

## `d.fmt.duration(ms)`

Formats a number of milliseconds as `M:SS`. Once the hour is not zero, the form
is `H:MM:SS`. The call rounds the seconds down.

```lua
d.fmt.duration(0)        -- "0:00"
d.fmt.duration(59_999)   -- "0:59"
d.fmt.duration(60_000)   -- "1:00"
d.fmt.duration(3_600_000) -- "1:00:00"
d.fmt.duration(3_723_000) -- "1:02:03"
d.fmt.duration(-1)       -- error
d.fmt.duration(0 / 0)    -- error
```

## `d.fmt.bytes(n)`

Formats a byte count with one of `B`, `KB`, `MB`, `GB`, or `TB`.

A count below 1024 is shown with `%d`, which truncates any fraction. A negative
or non-finite count raises an error. A count of 1024 or more is divided by 1024
and shown with one decimal. The unit stops at `TB`.

```lua
d.fmt.bytes(0)             -- "0 B"
d.fmt.bytes(512)           -- "512 B"
d.fmt.bytes(1023)          -- "1023 B"
d.fmt.bytes(1024)          -- "1.0 KB"
d.fmt.bytes(1_572_864)     -- "1.5 MB"
d.fmt.bytes(1_073_741_824) -- "1.0 GB"
d.fmt.bytes(math.huge)     -- error
```
