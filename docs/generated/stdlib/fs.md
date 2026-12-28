# `d.fs`

Path helpers, directory walks, and file readers.

```lua
d.fs.basename(file)
d.fs.dirname(file)
d.fs.normalize(path, opts?)
d.fs.joinpath(...)
d.fs.abspath(path, opts?)
d.fs.relpath(base, target)
d.fs.parents(start)

d.fs.roots(dir, marker, opts?)
d.fs.files(dir, opts?)
d.fs.dirs(dir, opts?)

d.fs.exists(path)
d.fs.read(path)
d.fs.read_lines(path)
d.fs.read_dotenv(path)
d.fs.read_json(path)
d.fs.read_toml(path)
```

A path argument must be a string. `d.fs.exists` and the readers also accept
`nil`, and treat it as a missing path. `d.fs.joinpath` skips a `nil` part.

## Execution working directory

Each Lua VM has one execution working directory. The host sets it for each
execution scope: the canonical configuration directory for configuration code,
Logic hooks, daemon Actions, and Interfaces; the canonical Init directory for a
Media root `select`; the canonical Entity dir for Compile hooks and Node
`select`; and the CLI process working directory for CLI `x` and `eval`. A new
VM uses the host process working directory until the host sets it.

A `d.fs` path argument resolves in this order:

1. Expand a leading `~` or `~/...` to the home directory. Only `~` and `~/...`
expand; `~user` stays as written.
2. Join a relative path to the execution working directory.
3. Normalize `.` and `..` lexically, so the result is an absolute path.
4. Canonicalize the longest existing prefix and append the missing suffix.

The resolved absolute path reaches the host read hook and the dependency list.
An existing path is canonical. A blank path takes each call's own blank rule.
`basename`, `dirname`, `joinpath`, `normalize`, and `relpath` are string tools
and do not read the execution working directory.

## Path helpers

### `d.fs.basename(file)`

Returns the last component of the path.

```lua
d.fs.basename("/music/01.flac") -- "01.flac"
d.fs.basename("/music/")        -- ""
d.fs.basename("/")              -- ""
d.fs.basename("")               -- ""
```

### `d.fs.dirname(file)`

Returns the directory part of the path.

```lua
d.fs.dirname("/music/01.flac") -- "/music"
d.fs.dirname("/music/")        -- "/music"
d.fs.dirname("/01.flac")       -- "/"
d.fs.dirname("/")              -- "/"
d.fs.dirname("01.flac")        -- "."
d.fs.dirname("")               -- "."
```

### `d.fs.normalize(path, opts?)`

Collapses `//`, `.`, and `..` in the path. The function does not touch the disk.

| Option | Default | Effect |
| --- | --- | --- |
| `expand_env` | `true` | Expand `$VAR`, `${VAR}`, and a leading `~`. |

The call drops a `..` at the root. A `..` in a relative path stays at the front.
The call keeps a UNC prefix such as `//server`.

A path that collapses to nothing becomes `.` for a relative path and `/` for an
absolute path. An empty input stays `""`.

An unknown option key or a value that is not a boolean raises an error.

```lua
d.fs.normalize("/a/b/../c/./d")                  -- "/a/c/d"
d.fs.normalize("/../../a")                       -- "/a"
d.fs.normalize("a/b/../c")                       -- "a/c"
d.fs.normalize("//server/share/../file.txt")     -- "//server/file.txt"
d.fs.normalize("/")                              -- "/"
d.fs.normalize("~/dir", { expand_env = false })  -- "~/dir"
d.fs.normalize("")                               -- ""
```

### `d.fs.joinpath(...)`

Joins the parts with one `/`. The call skips a `nil` or empty part and keeps a
UNC prefix.

The call returns `""` when every part is empty.

```lua
d.fs.joinpath("/music", "Artist", "01.flac")      -- "/music/Artist/01.flac"
d.fs.joinpath("/music/", "//Artist/", "/01.flac") -- "/music/Artist/01.flac"
d.fs.joinpath("//server", "share", "music")       -- "//server/share/music"
d.fs.joinpath("", nil, "")                        -- ""
```

### `d.fs.abspath(path, opts?)`

Returns an absolute path.

A relative path resolves against the execution working directory. An absolute
path is normalized (`/a/../b` becomes `/b`). The function expands `$VAR`,
`${VAR}`, and `~` before it decides.

| Option | Default | Effect |
| --- | --- | --- |
| `cwd` | the execution working directory | Resolve against this directory. A relative value resolves against the execution working directory first. |

An unknown option key or a value that is not a string raises an error. An empty
path and `"."` return the directory itself.

```lua
d.fs.abspath("01.flac")                      -- "<execution dir>/01.flac"
d.fs.abspath("01.flac", { cwd = "/music" })  -- "/music/01.flac"
d.fs.abspath("$HOME/music")                  -- "<home>/music"
d.fs.abspath("~")                            -- the home directory
```

### `d.fs.relpath(base, target)`

Returns the path of `target` below `base`.

The call returns `"."` when the two paths are equal. It returns `nil` when
`target` is outside `base` or when one path is relative and the other is
absolute. It never returns a `..` segment.

```lua
d.fs.relpath("/music/Artist", "/music/Artist/album/01.flac") -- "album/01.flac"
d.fs.relpath("/music/Artist", "/music/Artist")               -- "."
d.fs.relpath("/music/Artist", "/video/01.flac")              -- nil
d.fs.relpath("/music/Artist", "/music/Artist2/01.flac")      -- nil
```

### `d.fs.parents(start)`

Resolves `start` against the execution working directory and returns an
iterator over its absolute parent directories, from the nearest to the root.
The iterator stops before `"."` and at `/`.

```lua
for parent in d.fs.parents("/a/b/c/file.txt") do
  print(parent) -- "/a/b/c", "/a/b", "/a", "/"
end
```

## Traversal

Every walk resolves its `dir` through the execution working directory path rule
and returns absolute entry paths. `d.fs.files` and `d.fs.dirs` keep the lexical
path under the resolved directory, so a symlink entry keeps its link path.
`d.fs.roots` returns canonical directories with symlinks resolved.

Every walk follows symlinks. The engine can hide an entry from a walk. A hidden
entry does not appear, and a hidden directory hides its whole subtree. During a
compile the engine hides lock files this way.

A walk on a missing directory returns an empty result.

### `d.fs.roots(dir, marker, opts?)`

Returns the directories below `dir` that hold one of the markers.

`marker` is one relative path, or a flat list of relative paths. A marker names
an entry below the directory, such as `"album.toml"` or `"Info/meta.json"`. A
marker must not be empty, must not start with `/`, and must not hold a `.` or
`..` path segment.

A canonical path is absolute, with symlinks resolved. Natural order compares
digit runs as numbers, so `2` comes before `10`. The result holds canonical
paths in natural order, with no duplicates.

| Option | Default | Effect |
| --- | --- | --- |
| `prune` | `false` | Stop the walk below a matched directory. |

The call raises an error for an empty `dir`, an empty marker list, a marker that
is not a relative path, a marker list with a dict or sparse key, an unknown
option key, or a value that is not a boolean.

```lua
d.fs.roots("~/library", { "album.toml", "virtual.toml" })
d.fs.roots("~/library", "album.toml", { prune = true })
```

### `d.fs.files(dir, opts?)`

Returns the files below `dir` in natural order.

| Option | Default | Effect |
| --- | --- | --- |
| `recursive` | `false` | Walk subdirectories. |
| `ext` | all files | One extension or a flat list of extensions. The match ignores case. |
| `paths_only` | `false` | Return path strings instead of entry tables. |

Each entry is a table:

| Field | Value |
| --- | --- |
| `path` | the full path |
| `name` | the file name |
| `stem` | the name without the extension |
| `ext` | the extension without the dot |
| `mtime` | the modification time in seconds since the Unix epoch |
| `byte_size` | the size in bytes |

A file without an extension never matches an `ext` filter. An unknown option
key, a non-boolean flag, a dict `ext`, or a sparse `ext` raises an error.

An `mtime` of `0` means the platform did not report a modification time.

```lua
d.fs.files("~/music", { ext = { "flac", "mp3" }, recursive = true, paths_only = true })
d.fs.files("~/music", { ext = "jpg" })
```

### `d.fs.dirs(dir, opts?)`

Returns the subdirectories below `dir` in natural order. The walked directory is
not in the result.

| Option | Default | Effect |
| --- | --- | --- |
| `recursive` | `false` | Walk subdirectories. |
| `paths_only` | `false` | Return path strings instead of entry tables. |

Each entry holds `path`, `name`, and `mtime`.

```lua
d.fs.dirs("~/music")
d.fs.dirs("~/music", { recursive = true, paths_only = true })
```

## Readers

A reader resolves its path through the execution working directory and the
path rule above. A reader returns `nil` when the file is missing. A parse error
is loud. A path that exists but is not a readable file raises an error. During
a compile the engine can refuse a path, and that refusal raises an error too.

### `d.fs.exists(path)`

Returns `true` when the path exists. A `nil` or blank path returns `false`.

```lua
d.fs.exists("/music/01.flac") -- true
d.fs.exists("/missing")       -- false
d.fs.exists(nil)              -- false
```

### `d.fs.read(path)`

Returns the file contents as one string. A missing file returns `nil`. A path
that is not a readable file raises an error.

```lua
local text = d.fs.read("/music/notes.txt")
```

### `d.fs.read_lines(path)`

Returns a list of lines. The call trims each line and leaves out empty lines and
lines that start with `#`. A missing file returns an empty list.

The result is a plain list. A lookup by value needs `d.tbl.invert`, but that call
raises an error when a line repeats.

```lua
-- "first\n# comment\n\nsecond\n" becomes { "first", "second" }
local lines = d.fs.read_lines("/music/tracks.txt")
```

### `d.fs.read_dotenv(path)`

Returns a table of the variables in a dotenv file. A missing file returns `nil`.
A line that is not a valid assignment raises an error.

A line that starts with `#` is a comment. An `export KEY=value` line is
accepted. A value may be unquoted, single-quoted, or double-quoted, and a quoted
value may run over more than one line. A `$` stays as it is: the call does no
variable substitution.

```lua
local vars = d.fs.read_dotenv("~/.config/datamile/secrets.env")
local key = vars.API_KEY
```

### `d.fs.read_json(path)` and `d.fs.read_toml(path)`

Return the parsed object. The extension does not matter. A missing file returns
`nil`. Invalid text raises an error. A path that is not a file also raises an
error.

An empty object keeps the `empty_dict` marker, so a read then encode keeps `{}`
and `[]` apart.

```lua
local album = d.fs.read_toml(d.fs.joinpath(ctx.path, "album.toml")) or {}
local info = d.fs.read_json("/music/info.txt")
```
