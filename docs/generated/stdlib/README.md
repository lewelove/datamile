# The `d.*` standard library

The engine adds one table named `d` to every script. The name `datamile` points
to the same table, so both lines below do the same work:

```lua
d.str.trim("  Aphex Twin  ")
datamile.str.trim("  Aphex Twin  ")
```

Each page in this directory describes one module of the table.

## How to read these pages

Each page lists the functions of one module. The signature shows the arguments
in call order. A `?` marks an optional argument.

```lua
d.str.split(s, sep, opts?)
```

Each example is a real call. The comment shows the result or the error.

## Value rules

These rules hold in every module.

**A list** is a table whose keys are exactly `1..#table`. `{ 1, 2, 3 }` is a
list. `{}` is a list too. A table with a hole is not a list.

**A map** is a table that is not a list, or an empty table.
`{ genre = "ambient" }` and `{ [2] = "x" }` are maps. `{}` is both an empty
list and an empty map, so `d.fn.check({}, "dict")` passes. `{ 1, 2 }` is not a
map.

**An empty map** is a table from `d.tbl.empty_dict()`. A plain `{}` is a list,
so `d.json.encode` writes it as `[]`. The marker on a table from
`d.tbl.empty_dict()` makes `d.json.encode` and `d.toml.encode` write `{}`. See
[tbl.md](tbl.md).

**`nil` means "not set".** A reader returns `nil` when the file is missing. An
option you leave out takes its default.

**An unknown option key raises an error.** A typo can never fall back to a
default in silence.

**A bad argument raises an error.** The message names the argument and the type
it expected. A call never returns a guessed value.

## Path arguments

The functions that touch the disk expand a leading `~` to the home directory of
the current user. This covers `d.fs.files`, `d.fs.dirs`, `d.fs.roots`, and the
`d.fs` readers. `d.fs.normalize` and `d.fs.abspath` expand `~`, `$VAR`, and
`${VAR}` too.

The pure path helpers (`d.fs.basename`, `d.fs.dirname`, `d.fs.joinpath`,
`d.fs.relpath`, and `d.fs.parents`) work on the text as it is, so
`d.fs.dirname("~/music/01.flac")` returns `"~/music"`. See [fs.md](fs.md).

## The script environment

Scripts run in their own environment. Inside a script, `_G` names that
environment, not the real global table of the Lua VM.

- A script reads the globals the config wrote and the globals the running entity
  wrote.
- `require`, `dofile`, and `loadfile` run the loaded chunk in the same
  environment.
- A plain assignment writes to the running entity. The next entity does not see
  it.
- `rawset(_G, ...)` bypasses this tracking, so that key survives a reset.

The config lifecycle is described in `../config/README.md`.

## Engine extensions

The media engine adds two readers to `d.fs`: `read_audio` and `read_image`.
They read one media file and belong to the media engine, not to this library.
See `../config/media.md`.

## Modules

| Page | Module | Purpose |
| --- | --- | --- |
| [fmt.md](fmt.md) | `d.fmt` | Format a duration or a byte count for display. |
| [fn.md](fn.md) | `d.fn` | Test a value and check its kind. |
| [fs.md](fs.md) | `d.fs` | Work with paths, walks, and files. |
| [get.md](get.md) | `d.get` | Read a nested value with one path. |
| [json.md](json.md) | `d.json` | Read and write JSON text. |
| [list.md](list.md) | `d.list` | Work with lists. |
| [str.md](str.md) | `d.str` | Work with strings. |
| [system.md](system.md) | `d.system` | Run a child process. |
| [tbl.md](tbl.md) | `d.tbl` | Work with maps. |
| [toml.md](toml.md) | `d.toml` | Read and write TOML text. |
