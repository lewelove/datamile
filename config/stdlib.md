# Standard library

Owns: the d.* function set with argument and return contracts, the execution working directory, its four install seams, the per-VM read memo, the isolated environment runtime, and Lua-to-JSON value conversion.
Code homes: crates/datamile-stdlib

The standard library is the `d` table installed into every Lua VM. It
holds no Datamile knowledge: parsing, formatting, JSON and TOML
conversion, filesystem reads, and process execution.

## Install seams

A host uses any of four independent seams. The MPD host seam for `d.mpd`
is owned by `playback/playback.md`.

1. `build_table(lua)` builds a fresh `d` table. `install(lua)` also binds
   `_G.d` and `_G.datamile` to that same table. Module registration order
   is `fn`, `fmt`, `get`, `str`, `tbl`, `list`, `json`, `toml`, `fs`,
   `system`.
2. `set_fs_hooks(lua, hooks)` installs three hooks in the VM: `on_read`
   (called with the resolved absolute path before any read and before the memo),
   `allow_entry` (filters traversed entries and hides refused subtrees),
   and `read_object` (supplies a parsed value for an existing file instead
   of reading disk). Hooks are copied out before the call, so a hook may
   call Lua.
3. `install_isolated_env(lua, hooks)` installs the user environment and
   the `on_load` hook called for every loaded script path.
4. `set_working_dir(lua, dir)` sets the VM execution working directory.
   `dir` is an absolute canonical path. A new VM starts with the host
   process working directory. The host sets the directory for each
   execution scope and restores the previous value after a nested scope.

A VM without `install_isolated_env` fails `exec_in_env` with
`install_isolated_env has not run on this VM`.

### Isolated environment

Every configuration chunk runs in one environment table:

- Reads fall through to the current overlay, then to the configuration
  baseline, then to the real `_G`.
- Stores write into the current overlay. Forcing `rawset(_G, ...)` bypasses
  the environment.
- `promote_env_baseline` moves the current overlay into the baseline and
  clears the overlay.
- `reset_env_overlay` clears the overlay and removes the loaded modules
  recorded since the last promotion or reset.

`loadfile`, `dofile`, and `require` run chunk code in the environment and
record loaded file paths through `on_load`. `require` searches
`package.searchpath` and records loaded modules.

### Per-VM read memo

`enable_memo(lua)` installs a memo on the VM, `clear_memo(lua)` empties
it. Entries are keyed by `(kind, canonical path)` and hold a copy of the
Lua value. Kinds used by the library are `json`, `toml`, `audio`, and
`image`.

`read_memoized(lua, kind, path, compute)` resolves the path through the
`d.fs` path rule, calls `on_read` with the resolved absolute path, returns
the memo value on a hit, and otherwise computes, converts, and returns.
An existing file stores its result under its canonical path. A missing
file is never stored in the memo. The `on_read` hook runs before the memo
lookup so a compile guard can refuse a cached path. Without `enable_memo`,
nothing is stored and every read computes.

The memo belongs to one VM and dies with it. It is separate from the
`d.get` path memo described in `engine/runtime.md`.

## Value conversion

Lua values convert to a JSON-like tree and back:

- Lua `nil` is JSON null. Booleans, integers, floats, and strings map
  directly. Functions, threads, and userdata fail `cannot encode a <type>
  value`.
- A Lua table is an array when every key is an integer in `1..n` and the
  table holds exactly `n` pairs. Every other table is a map whose keys
  must be strings or integers; integers become decimal strings.
- A table marked by `d.tbl.empty_dict()` always becomes an object, even
  when empty. Any other empty table becomes an array.
- JSON null in an object field arrives as an absent Lua key. JSON null in
  an array arrives as a gap.
- Object keys sort in byte string order.
- Decoding a JSON or TOML object into Lua keeps the empty-object marker on
  empty objects, so an empty object stays distinguishable from an empty
  list.

Hook result shape validation runs before value conversion. The conversion
non-finite error applies to direct conversion callers such as `d.json.encode`
and TOML conversion, not to Info or object hook shape checks.

JSON rules: a number that fits `i64` becomes an integer, otherwise a
float. A non-finite float fails `cannot encode a non-finite number as
JSON`. Encoding emits compact text.

TOML rules: a TOML datetime becomes a string. The root must be an object,
else `cannot encode a list or scalar as a TOML root`. Null object fields
are omitted. Null inside an array fails `cannot encode null inside a TOML
array`.

## `d.get`

`d.get(target, [path])` reads a value from a table along locator steps.

- At most two arguments. More fail `d.get: expected at most 2 arguments
  (target, path?)`.
- An omitted, `nil`, or empty-list path returns `target`.
- A string path, or a list of keys and indexes, validates before any read:
  malformed input fails even when `target` is `nil`.
- A non-table value along the walk returns `nil`. A missing step returns
  `nil`. Metatable lookups apply because steps index the value.
- String path validation and index bounds follow `model/locator.md`.
- A list path validates each step on every call; a string `"1"` is a key
  and a number `1` is an index.
- A valid string path is remembered per VM, keyed by its exact text.

## `d.fmt`

| Call | Argument | Result |
| --- | --- | --- |
| `d.fmt.duration(ms)` | finite non-negative number of milliseconds | `M:SS` or `H:MM:SS` when hours > 0; sub-second part truncates |
| `d.fmt.bytes(n)` | finite non-negative number of bytes | `N B` below 1024 with `N` rounded to the nearest whole number, else one decimal with `KB`, `MB`, `GB`, or `TB` |

A wrong type, negative input, or non-finite input fails.

## `d.fn`

| Call | Result |
| --- | --- |
| `d.fn.present(v, [msg])` | Returns `v` unless it is blank: `nil`, whitespace-only string, or empty table. `false` and `0` are not blank. Blank fails with `msg` or `Value must be present and non-empty`. |
| `d.fn.coalesce(...)` | Returns the first non-blank argument, or `nil` when all are blank. Explicit `nil` arguments count. |
| `d.fn.check(v, kind)` | Validates `kind` first, so an unknown kind fails even for `nil` or `""`. `nil` and `""` return `nil`. Otherwise validates `kind` and returns `v`. An unknown kind fails `check: unknown kind ...`; a failed check names the expected kind. |

`kind` values: `string`, `number`, `float`, `integer`, `boolean`, `table`,
`list`/`array`, `dict`/`object`, `datetime`, `path`, `url`.
- `number` and `float` require a finite number; `integer` also requires
  `floor(v) == v`.
- `list`/`array` accept a contiguous 1-based table without the empty-object
  marker. `dict`/`object` accept a table that is not a non-empty list.
- `datetime` accepts `YYYY-MM-DD` or an RFC 3339 time with `T`, `t`, or
  space, optional fraction, required zone, and real calendar and clock
  bounds.
- `path` accepts a non-empty string without a NUL byte.
- `url` accepts a string without whitespace or controls that carries a
  scheme, `://`, and a non-empty authority, or the `file:///` form.

## `d.list`

A list argument must be a table, else `<name>: expected table, got
<type>`, and a contiguous 1-based table, else `<call>: expected a
contiguous 1-based list`.

| Call | Behavior |
| --- | --- |
| `d.list.extend(dst, src, [start], [finish])` | Appends the slice of `src` to `dst`; returns `dst`. |
| `d.list.slice(list, [start], [finish])` | Returns a new list of the slice. |
| `d.list.contains(list, value)` | True when an item equals `value`. |
| `d.list.filter(list, fn)` | Keeps items where `fn(item, index)` is truthy, in order. |
| `d.list.map(list, fn)` | Stores `fn(item, index)` at each index. A `nil` result fails `fn: returned nil for index N`. |
| `d.list.flatten(list)` | Recursively unrolls nested lists; other tables stay values; empty sublists vanish. |
| `d.list.unique(list, [key])` | Keeps the first item for each non-`nil` key. `key` is `nil` (the item), a string field name, or a function. |
| `d.list.sum(list, [fn])` | Sums the items, or `fn(item)` results. Every value must be a number, else `list: expected numbers, got <type>`. |

Slice bounds default to the full range. An out-of-range, reversed, or
non-integer bound fails. Explicit bounds on an empty list fail.

## `d.str`

| Call | Result |
| --- | --- |
| `d.str.startswith(s, prefix)`, `d.str.endswith(s, suffix)` | Case-sensitive comparison; an empty prefix or suffix matches. |
| `d.str.trim(s)` | Removes leading and trailing whitespace. |
| `d.str.pesc(s)` | Escapes Lua pattern specials with `%`. |
| `d.str.uri_encode(s)` | Percent-encodes every byte outside ASCII `A-Za-z0-9-._~`. |
| `d.str.word_count(s)` | Counts non-space runs. |
| `d.str.leading_int(s)` | Reads leading spaces and digits; `nil` when no digits follow. |
| `d.str.split(s, sep, [opts])` | Returns the segments as a list. |
| `d.str.gsplit(s, sep, [opts])` | Returns an iterator yielding the segments. |

`opts` accepts only `plain` and `trimempty` booleans; an unknown key or
wrong type fails. `plain = true` treats `sep` literally, otherwise as a
Lua pattern. `trimempty = true` drops empty segments. An empty separator
splits into single-byte segments. Splitting an empty string with a
non-empty separator yields one empty segment.

## `d.tbl`

| Call | Rule |
| --- | --- |
| `d.tbl.extend(behavior, ...)` | Shallow merge of non-`nil` table sources into a fresh table. |
| `d.tbl.deep_extend(behavior, ...)` | Same, recursing when both values are dicts. Lists replace. |
| `d.tbl.contains(tbl, value, [opts])` | Tests values for equality, or with `opts.predicate = true` calls `value` on each item. A non-table returns false. |
| `d.tbl.filter(tbl, fn)` | Keeps entries where `fn(value, key)` is truthy; preserves the empty-object marker. |
| `d.tbl.map(tbl, fn)` | Replaces values with `fn(value, key)`; a `nil` result removes the key. |
| `d.tbl.keys(tbl)`, `d.tbl.values(tbl)` | New lists of keys or values. |
| `d.tbl.count(tbl)` | Number of pairs. |
| `d.tbl.isempty(tbl)` | False for non-tables; true when the table has no pairs. |
| `d.tbl.islist(tbl)` | True for a contiguous 1-based table; `{}` is a list, the empty-object marker is not. |
| `d.tbl.empty_dict()` | A new empty table marked as an object. Adding a key clears the mark. |
| `d.tbl.invert(tbl)` | Swaps keys and values. A repeated value fails and names the value and keys. |
| `d.tbl.copy(tbl)` | Shallow copy, including the metatable. |
| `d.tbl.deepcopy(tbl, [noref])` | Recursive copy, copying metatables. It tracks visited pairs to keep cycles; `noref` disables tracking. |
| `d.tbl.deep_equal(a, b)` | Recursive equality with cycle tracking; a table and a non-table are unequal. |
| `d.tbl.spairs(tbl)` | Iterator over keys ordered number, then string, then boolean; `false` before `true`. Any other key type fails `spairs: cannot order a <type> key`. |

`behavior` is `"force"`, `"keep"`, `"error"`, or a function
`(key, existing, value) -> value`. `"error"` fails when a key already
holds a non-`nil` value; `"keep"` keeps the existing value; `"force"`
takes the new value.

## `d.json` and `d.toml`

| Call | Contract |
| --- | --- |
| `d.json.decode(text)` | Parses a JSON string; returns the Lua value. |
| `d.json.encode(value)` | Returns compact JSON text. |
| `d.toml.decode(text)` | Parses a TOML string; returns the Lua value. |
| `d.toml.encode(value)` | Returns pretty TOML text. |

Conversion and error rules are in "Value conversion" above.

## `d.fs`

Path functions:

| Call | Rule |
| --- | --- |
| `d.fs.basename(file)` | Last `/`-delimited component. |
| `d.fs.dirname(file)` | Drops the last component; a relative bare name returns `.`. |
| `d.fs.joinpath(...)` | Joins non-`nil` string parts with `/`, collapsing repeats; `nil` and `""` parts are skipped. All empty yields `""`. |
| `d.fs.normalize(path, [opts])` | `opts.expand_env` defaults true. Expands `$VAR`, `${VAR}`, and `~`, then applies `normalize_path` from `library/storage.md`. |
| `d.fs.abspath(path, [opts])` | Resolves `path` against the execution working directory; `opts.cwd` sets the base. |
| `d.fs.relpath(base, target)` | The relative path when `target` is under `base` (`.` for equal), else `nil`. Never returns `..`. |
| `d.fs.parents(start)` | Resolves `start` against the execution working directory and iterates its absolute parent directories up to the root. |

### Execution working directory

A Lua VM has one execution working directory. The host sets it through
`set_working_dir` for the current execution scope. Relative paths passed
to `d.fs` resolve against it, and the host process working directory is
not consulted after the host sets it.

A `d.fs` path argument resolves in this order:

1. Expand a leading `~` or `~/...` to the home directory. `~user` is not
   expanded.
2. Join a relative path to the execution working directory.
3. Apply `normalize_path` from `library/storage.md`, so the result is an
   absolute path.
4. Canonicalize the longest existing prefix and append the missing suffix.
   An existing path therefore resolves symlinks, and a missing path still
   has an absolute resolved path.

The resolved path is passed to `on_read` and recorded as a dependency path.
An existing path is canonical and is used as the memo key. A missing path
is never memoized and follows the call's missing rule: `exists` returns
false, readers return `nil`, and traversal returns an empty list. A blank
path is `nil`, an empty string, or a whitespace-only string. A blank path
does not enter these steps; the call applies its own absent or blank rule.
Any other relative path goes through the steps.

With working directory `/music/SAW 85-92`:

```lua
d.fs.read_audio("01.flac")            -- reads /music/SAW 85-92/01.flac
d.fs.exists("../covers/x.jpg")        -- resolves /music/covers/x.jpg
d.fs.files(".", { paths_only = true }) -- absolute entries under /music/SAW 85-92
d.fs.abspath("cover.png")             -- /music/SAW 85-92/cover.png
```

`d.fs.joinpath`, `basename`, `dirname`, `normalize`, and `relpath` are
string tools. They do not read the execution working directory. `abspath`
uses it when `opts.cwd` is absent. A relative `opts.cwd` resolves against
the execution working directory, and `opts.cwd` expands a leading `~` or
`~/...`.

### Traversal

Traversal functions share one result shape. `files(dir, [opts])` lists
files and `dirs(dir, [opts])` lists subdirectories. Options: `recursive`,
`paths_only`, and for files `ext` (a string or list of extensions).
Extensions match the file extension case-insensitively without a leading
dot; an empty list matches every file. A missing directory or a
non-directory returns an empty list. `files` and `dirs` resolve `dir`
through the `d.fs` path rule and return absolute entry paths. Entries sort
in natural string order. Entry `path` values are absolute lexical paths
under the resolved `dir`; a symlink entry keeps its link path. Without
`paths_only`, a file entry carries `path`, `name`, `mtime`, `stem`, `ext`,
`byte_size`; a directory entry carries `path`, `name`, `mtime`. Traversal
calls `allow_entry` on each entry; a refused directory hides its whole
subtree.

`roots(dir, marker, [opts])` resolves `dir` through the `d.fs` path rule
and returns the canonical directories below `dir` that hold `marker`. `marker` is a non-empty relative marker string or a
non-empty flat list; a leading `/` or a `.` or `..` part fails. Results
sort in natural string order and hold no repeats. `opts.prune = true` does
not walk below a matched directory. Marker comparison is exact.

### Domain readers

The domain adds two readers to the installed `d.fs` table after the
standard library installs: `d.fs.read_audio` and `d.fs.read_image`. Both
return `nil` for an absent path.

| Call | Rule |
| --- | --- |
| `d.fs.exists(path)` | Absent or blank returns false. Otherwise resolves the path through the execution working directory, calls `on_read` with the resolved path, and tests existence. |
| `d.fs.read(path)` | Absent or blank returns `nil`. Missing file returns `nil`. Other read errors propagate. |
| `d.fs.read_lines(path)` | Reads text, trims each line, drops empty lines and lines starting with `#`. Missing returns an empty list. |
| `d.fs.read_dotenv(path)` | Parses a `.env` file into a string map. Missing returns `nil`. |
| `d.fs.read_json(path)` | Memoized JSON object read under kind `json`. |
| `d.fs.read_toml(path)` | Memoized TOML object read under kind `toml`. |
| `d.fs.read_audio(path)` | Audio tag probe. It returns `{ path, tags, physics }` or `nil` for an absent path or a non-audio file; it uses the memo kind `audio`. Tag keys keep lowercase letters, digits, and underscores with runs collapsed. Tag values are non-empty strings or non-empty lists of non-empty strings. An empty tag value is skipped and a key with no remaining value is absent. Repeated values for one key deduplicate: the first stays a scalar and a second distinct value makes a list. A probe or metadata error propagates. |
| `d.fs.read_image(path)` | Image probe `{ width, height, format }` or `nil`; see `library/images.md`. |

For the object readers, an absent or blank path returns `nil`. A missing
file returns `nil`. `on_read` runs first; then the memo; then the host
`read_object` hook if set; otherwise the file is read and parsed. A parse
error propagates. A canonicalization failure on an existing path propagates. `read_json` and `read_toml` take only a path. A
function that takes an option table rejects an unknown key or a wrong
option type.

## `d.system`

`d.system(cmd, [opts])` runs a process. `cmd` is a string (run through
`sh -c`), or a non-empty list of strings (run with `args[0]` as the
program).

`opts` keys: `cwd`, `env`, `clear_env`, `stdin`, `stdin_mode`, `stdio`,
`stdout`, `stderr`, `timeout`, `detach`. An unknown key fails.

- `cwd` defaults to the execution working directory, expands `~`, and
  resolves a relative value against the execution working directory. `env` merges into the child environment;
  `clear_env = true` starts empty.
- `stdio`, `stdout`, and `stderr` accept `"pipe"`, `"inherit"`, `"null"`,
  or `true` (pipe) and `false` (null). Synchronous defaults: stdout and
  stderr pipe, stdin null. `stdio` sets the default for all three.
- `stdin` is data: a string, or a list of strings joined by newlines.
  `stdin = true` pipes it; `stdin = false` discards it. `stdin_mode` sets
  the mode explicitly. Data with a non-pipe mode fails. Combining a
  boolean `stdin` with `stdin_mode` fails `stdin: do not combine a boolean
  with stdin_mode`.
- A synchronous child without `timeout` stays in the caller's process
  group, so it keeps the terminal foreground and can read the terminal.
- `timeout` is milliseconds. A synchronous child with `timeout` starts in
  its own process group. On timeout the whole group is killed and stderr
  is prefixed `Process timed out after <ms>ms`.
- Configuration must not pass `timeout` to a command that reads the
  terminal, from inherited stdin or `/dev/tty`. A timed child is in a
  background process group, so the kernel stops a terminal read with
  `SIGTTIN` until the deadline kills the group. `d.system` cannot detect
  whether a command opens `/dev/tty`, so configuration owns this rule.
- `detach = true` starts the child in its own process group and returns
  immediately with `{ pid, ok = true }`. It cannot combine with `timeout`
  or piped stdout or stderr.

```lua
d.system({ "embed", "--track", path }, { stdio = "inherit" })
d.system({ "sleep", "10" }, { timeout = 1000 })
```

A synchronous result is `{ code, signal, stdout, stderr, ok }`:
- `code` is the exit code, or `nil` when a signal ended the process.
- `signal` is the signal number, or `nil` on a normal exit.
- `stdout` and `stderr` are strings with invalid bytes replaced.
- `ok` is true for a zero exit without a timeout. A non-zero exit is a
  result, not an error.

`d.system.isatty([fd])` accepts `0`, `1`, or `2` and returns a boolean.
Any other descriptor fails `isatty: unsupported descriptor N`.

## Boundaries

- `model/locator.md` owns locator syntax and step bounds.
- `engine/runtime.md` owns the `d.get` path memo on the VM.
- `config/config.md` owns `d.config` and the declaration functions on `d`.
- `library/storage.md` owns the disk object cache that sits behind the
  Rust readers.
- `library/images.md` owns `d.fs.read_image` and the image probe.
- `playback/playback.md` owns the `d.mpd` host seam.
- `playback/mpd.md` owns the MPD connection; `d.fs.read_audio` probes
audio tags locally and needs no MPD connection.
- `clients/web-app/view.md` shows how the browser consumes `d.*` values
  through the wire.
