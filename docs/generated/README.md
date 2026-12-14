# Datamile documentation

The reference for the whole system. Each page describes one public interface:
what you can call, what you get back, and which edge cases change the answer.

The pages describe interfaces, not the code behind them. Read the source when
you change a shape.

This tree replaces the older `docs/lua-api.md`, which put every layer in one
page.

## The tree

| Page | Covers | Start here to |
| --- | --- | --- |
| [philosophy.md](philosophy.md) | Why the system looks like this, and what it gives up. | understand the design |
| [stdlib/README.md](stdlib/README.md) | The `d.*` modules, one page each. | use a Lua helper |
| [config/README.md](config/README.md) | The configuration DSL, its lifecycle, and the Lock. | write an `init.lua` |
| [crates/README.md](crates/README.md) | Every library crate, the crate graph, and the layer rules. | call a crate from Rust |
| [cli/README.md](cli/README.md) | The `datamile` binary, its flags, its subcommands, and its exit codes. | run the command line |
| [web/README.md](web/README.md) | The HTTP routes and the WebSocket frames. | build a client |

A reader who is new to the system can go down the table. The layers build on
each other, so the Lua side comes before the Rust side, and the Rust side comes
before the two ways to drive a Daemon.

## The terms

`GLOSSARY.md` at the repository root defines the domain terms. It stays at the
root, outside this tree, so every reader finds it in the same place.

The pages use those terms as written. An Entity is one compiled instance of a
Media root. A Lock is its compiled JSON. A Compile turns one Entity dir into its
Lock. An Update pass runs Discovery and then an incremental Compile.

## The rule for these pages

Each page states a contract:

- a signature, a field, a default, or a status code,
- the rule that decides an edge case,
- the error a caller sees when the rule is broken.

A page does not walk the code. For the code, read the crate the page names.
