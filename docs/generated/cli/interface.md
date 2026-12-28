# `datamile interface`

```text
datamile interface [NAME]
```

Runs one declared client launcher in this process.

## Arguments

| Argument | Meaning |
| --- | --- |
| `[NAME]` | The Interface name. Default: `default`. A `-` becomes `_`, so `my-ui` and `my_ui` name the same Interface. |

A `-` in the name becomes `_` before the lookup, because a declaration name
never carries a dash.

## What it does

1. Load the configuration only. An Interface needs no Entity index and no
   discovery.
2. Turn every `-` in the name into `_`, then look the Interface up by name.
3. Build the interface context from the `server` block.
4. Run the Interface's `run` function.
5. Exit `0` when the run succeeds.

The command takes no instance lock and needs no Daemon. It runs beside a live
Daemon without touching it.

While `run` runs, the execution working directory is the canonical
configuration directory. A relative `d.fs` path or a `d.system` child without
`cwd` resolves from it.

## The interface context

| Field | Value |
| --- | --- |
| `server.host` | `server.host` as written. |
| `server.port` | The resolved port, so `0` becomes `8000`. |
| `server.url` | `http://<authority>` |
| `server.ws_url` | `ws://<authority>/ws` |

`<authority>` is the address a client dials. A wildcard bind becomes loopback,
and an IPv6 literal is wrapped in brackets.

The Interface gets no Lock and no Entity list, because the command loads no
index.

## Errors

| Case | Result |
| --- | --- |
| the name is not declared | `Interface '<name>' is not declared in configuration.` |
| `run` raises an error | `Error: <message>` with the full context chain |
| the configuration does not load | `Error: <message>` |

Every error exits `1`. A parse error exits `2`.

## Examples

```sh
# The default Interface.
datamile interface

# One named Interface.
datamile interface player
```

A second Interface is a second launcher. See `../config/interfaces.md` for the
declaration and its context.

