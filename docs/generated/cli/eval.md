# `datamile eval`

```text
datamile eval <CODE>
```

Runs one Lua statement chunk in the committed configuration through the daemon
control session.

## Arguments

| Argument | Meaning |
| --- | --- |
| `<CODE>` | Required. The Lua statement chunk to run. |

The chunk runs in the configuration VM with the promoted configuration globals
and the module path from the configuration load. It is compiled as one
statement chunk.

## What it does

1. Opens a control session with the daemon and checks the configuration digest.
2. Loads the configuration from the session path.
3. Installs the daemon MPD host for `d.mpd`.
4. Sets the execution working directory to the CLI process working directory
   and runs `CODE`.

The command itself prints nothing. `print()` writes to standard output. Return
values are discarded.

## Output and exit codes

| Code | When |
| --- | --- |
| `0` | The chunk ran without error. |
| `1` | The session, configuration load, or chunk failed. |
| `2` | The arguments did not parse. |

A failed chunk prints `error: <message>` to standard error.
