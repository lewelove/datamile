# `d.interface`

```lua
d.interface("default", {
    label = "Web UI",
    description = "Open the web interface",
    run = function(ctx) ... end,
})
```

One named client launcher. `datamile interface [<name>]` runs it in the CLI
process, with no daemon and no discovery. The name defaults to `default`.

## The body

| Field | Default | Meaning |
| --- | --- | --- |
| `run` | required | The function the interface runs. |
| `label` | the interface name | The text a client can show. |
| `description` | none | A second line a client can show. |

A body that is not a table fails the load. A body without a `run` function also
fails the load. `label` falls back to the interface name when it is missing or
`false`. Any other value that is not text fails the load.

## The name

The name must match `[a-z0-9_]+` and must contain at least one letter or
underscore. An all-digit name is refused. A name outside this rule, such as
`My-Ui`, fails the load.

A name is unique. A second declaration with the same name fails the load.

`datamile interface` replaces `-` with `_` before the lookup, so
`datamile interface my-ui` runs a declaration named `my_ui`.

The lookup fails with `Interface '<name>' is not declared in configuration.`
when no declaration matches.

An action follows the same name rule. See [actions.md](actions.md).

## The run context

`run` receives one table with the server settings from `d.config`.

```lua
{
    server = {
        host = "127.0.0.1",
        port = 8000,
        url = "http://127.0.0.1:8000",
        ws_url = "ws://127.0.0.1:8000/ws",
    },
}
```

- `host` is `server.host` as written.
- `port` is the resolved port, so a configuration value of `0` becomes `8000`.
- `url` and `ws_url` use the address a client dials. A wildcard bind becomes
  loopback, and an IPv6 literal is wrapped in brackets.

The interface reads the settings and starts whatever it launches. It gets no
entity index and no lock, because the CLI loads the configuration only.

## What the CLI does

1. Finds the configuration directory.
2. Runs `init.lua` in a fresh VM.
3. Looks the interface up by name.
4. Builds the context from `server`.
5. Calls `run(ctx)`.

The whole step runs on one blocking thread, so the VM stays on one thread.

While `run` runs, the execution working directory is the canonical
configuration directory. A relative `d.fs` path or a `d.system` child without
`cwd` resolves from it.

## A full example

```lua
d.config({
    server = { host = "127.0.0.1", port = 8000 },
})

d.interface("default", {
    label = "Web UI",
    description = "Open the web interface in a browser",
    run = function(ctx)
        d.system({ "xdg-open", ctx.server.url }, { detach = true })
    end,
})
```

A second interface is a second launcher:

```lua
d.interface("player", {
    label = "Player",
    run = function(ctx)
        d.system({ "mpc", "clear" })
        d.system({ "alacritty", "--title", "MPD", "-e", "ncmpcpp" }, { detach = true })
    end,
})
```

Run it with `datamile interface player`. Run the first one with
`datamile interface` or `datamile interface default`.
