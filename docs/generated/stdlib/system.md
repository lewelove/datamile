# `d.system`

Runs a child process and reports its result.

```lua
d.system(cmd, opts?)
d.system.isatty(fd?)
```

## `d.system(cmd, opts?)`

`cmd` is one of these:

- A list of strings, such as `{ "echo", "hello" }`.
- A string, which runs through `sh -c`, such as `"ls | wc -l"`.

An empty command, an empty first argument, a nested table, or a non-string
argument raises an error.

### Options

Every key is optional. An unknown key raises an error.

| Key | Type | Default | Effect |
| --- | --- | --- | --- |
| `cwd` | string | the execution working directory | Run the child in this directory. A leading `~` expands and a relative value resolves against the execution working directory. |
| `env` | table | none | Add or replace variables for the child. |
| `clear_env` | boolean | `false` | Start with an empty environment. |
| `stdin` | string or list | none | Write this text to the child. The call joins a list with `\n`. |
| `stdin_mode` | mode | the `stdio` mode when set, else `"null"` | Set the standard input stream. |
| `stdio` | mode | `"pipe"` | Set the default for all three streams. |
| `stdout` | mode | `stdio` | Set the standard output stream. |
| `stderr` | mode | `stdio` | Set the standard error stream. |
| `timeout` | number | none | Start the child in its own process group and kill that group after this many milliseconds. |
| `detach` | boolean | `false` | Return at once and let the child run. |

A mode is `"pipe"`, `"inherit"`, or `"null"`. The value `true` means `"pipe"` and
`false` means `"null"`.

Data in `stdin` implies `"pipe"`. Data with an explicit mode that is not
`"pipe"` raises an error. A boolean `stdin` combined with `stdin_mode` also
raises an error.

When `detach` is true, the default for all three streams is `"null"`. `detach`
with a piped `stdout` or `stderr`, or with `timeout`, raises an error.

### Result

Without `detach`, the call waits for the child and returns a table:

| Field | Value |
| --- | --- |
| `code` | the exit code, or `nil` when a signal ended the child |
| `signal` | the signal number, or `nil` for a normal exit |
| `stdout` | the captured standard output, or `""` when the stream is not piped |
| `stderr` | the captured standard error, or `""` when the stream is not piped |
| `ok` | `true` when the exit code is zero |

A non-zero exit is a normal result. It does not raise an error.

The wait is blocking. The call does not poll the child.

A synchronous child without `timeout` stays in the caller's process group. It
keeps the terminal foreground and can read the terminal.

A synchronous child with `timeout` starts in its own process group. A command
that reads the terminal, from inherited stdin or `/dev/tty`, must omit
`timeout`. The timed child is in a background process group, so the kernel
stops a terminal read with `SIGTTIN` until the deadline kills the group. The
configuration owns this rule.

On a timeout, the call sends SIGKILL to the child's process group and waits for
the child to end. The result has `ok = false`, `code = nil`, and `signal` set to
the reported signal or `9`. The `stderr` field starts with
`Process timed out after <n>ms`.

With `detach = true`, the call returns `{ pid = <number>, ok = true }` at once.
The child starts in its own process group and keeps running. When `stdin` holds
data, the call writes it and closes the pipe.

```lua
local result = d.system({ "echo", "hello" })
result.ok        -- true
result.code      -- 0
result.stdout    -- "hello\n"

d.system("ls | wc -l")

d.system({ "cat" }, { stdin = "some text" }).stdout -- "some text"

d.system({ "sleep", "1" }, { timeout = 20 }).ok     -- false

d.system({ "alacritty" }, { detach = true, cwd = "~" }).pid
```

## `d.system.isatty(fd?)`

Returns `true` when the descriptor is a terminal.

`fd` is `0`, `1`, or `2`. It defaults to `0`. Any other descriptor raises an
error, because the library cannot know whether it points at a terminal.

```lua
d.system.isatty()    -- standard input
d.system.isatty(1)   -- standard output
d.system.isatty(9)   -- error
```
