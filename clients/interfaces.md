# Interfaces

Owns: the interface declaration and launch contract, the context fields, the program contract, and the bundled web app as the reference interface.
Code homes: interfaces/web-app, crates/datamile

An interface is a configured program that presents the library to a
person. The configuration declares it and `datamile interface NAME` calls
it with one context. The program owns its own process, window, and user
interaction.

## Declaration

A configuration declares an interface with `d.interface(name, def)`:

```lua
d.interface("default", {
  label = "Default",
  run = function(ctx) ... end,
})
```

- `name` follows the shared declaration name rule in `config/config.md`
  and is unique among interfaces.
- `def` is a table with a `run` function. `label` is a string and defaults
  to `name`. `description` is an optional string.
- Extra fields are ignored. A non-string `label` or `description` fails.

## Launch

`datamile interface [--config <DIR>] [NAME]` calls one interface. `NAME`
defaults to `default`, and every `-` becomes `_` before lookup; see
`clients/cli.md`.

The declaration resolves from the configuration only: the launch loads the
configuration without discovery or an Entity index, takes no instance
lock, and needs no running daemon.

The launch builds one context table and calls `run(ctx)` synchronously.
While `run` runs, the execution working directory is the canonical
configuration directory.

```json
{
  "server": {
    "host": "127.0.0.1",
    "port": 8000,
    "url": "http://127.0.0.1:8000",
    "ws_url": "ws://127.0.0.1:8000/ws"
  }
}
```

- `host` is the configured `server.host`.
- `port` is the resolved port, so a configured `0` becomes `8000`.
- `url` and `ws_url` carry the client authority: a wildcard bind address
  becomes loopback (`0.0.0.0` to `127.0.0.1`, `::` to `[::1]`), and an
  IPv6 address is bracketed.

An interface error reports `Error executing interface '<name>'` and exits
1. The `run` function returns nothing the launch uses. The program gets
no other argument, no extra environment, and no lifecycle callback.

## Program contract

An interface program is an ordinary program the `run` function starts with
`d.system`. The configuration decides how:

- It passes the server addresses to the program. The reference example
  sets `DATAMILE_SERVER_URL` and `DATAMILE_WS_URL` from `ctx.server`.
- It decides the working directory, the argument list, and whether the
  process inherits stdio or runs detached.
- It may serve bundled files itself or open them in a browser window.

The daemon serves no interface files. The HTTP API the program reads is
`wire/http.md` and `wire/ws.md`.

## The bundled web app

`interfaces/web-app` is the reference interface. It is a Svelte
application built with Vite. Its data layer and View set are in
`clients/web-app/view.md`; its module layout, screens, saved UI state,
and styling are in `clients/web-app/ui.md`.

- The app talks to the daemon at the page origin: `/api/...` URLs are
  relative. The `/ws` socket host comes from `VITE_DATAMILE_HOST` when set,
  else `127.0.0.1:8000`.
- The app ships its own `config.json` with local presentation values; see
  `clients/web-app/ui.md`.
- The app has no server-side rendering and no URL routes.

The launch contract is the same as for any interface: the `run` function
starts the dev server or preview server and opens the page, or a later
launcher serves the built files.

## Boundaries

- `config/config.md` owns the declaration name rule and `d.interface`
  field checks.
- `clients/cli.md` owns the `datamile interface` command and its exit
  behavior.
- `config/stdlib.md` owns `d.system`, which programs use to launch the
  interface process.
- `wire/http.md` and `wire/ws.md` own the daemon side the program reads.
- `clients/web-app/view.md` owns the web app data layer, and
  `clients/web-app/ui.md` owns its modules, screens, saved UI state, and
  styling.
