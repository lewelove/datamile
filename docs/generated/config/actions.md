# `d.action`

```lua
d.action(name, {
    media = "album",
    label = "Open album",
    description = "Open a terminal in the album directory",
    run = function(ctx) ... end,
})
```

One named operation. A client calls it with `POST /api/x`, and the CLI calls it
with `datamile x`. Datamile ships no action of its own: every action is
declared by the configuration.

## The name

The name must be a non-empty string. A `-` becomes `_`, so `open-terminal` and
`open_terminal` name the same action.

A second declaration that lands on an existing canonical name fails the load.
The message names the canonical name and the spelling that needed changing,
whichever spelling came first.

A client can use either spelling. The daemon normalizes the requested name the
same way.

## The body

| Field | Default | Meaning |
| --- | --- | --- |
| `run` | required | The function the action runs. |
| `media` | none | The media types the action is scoped to. |
| `label` | the canonical name | The text a client shows. |
| `description` | none | A second line a client can show. |

A body without a `run` function fails the load. Any other field is ignored, so a
configuration can keep its own notes in the body.

### `media`

`nil` declares a generic action, which applies to every media type. A string or
a list of strings declares a scoped action, which applies only to the listed
types. A repeated name counts once.

```lua
d.action("open_folder", { run = ... })                  -- generic
d.action("open_album", { media = "album", run = ... })  -- scoped
```

An empty string, an empty list, a non-string entry and a media type that no
media root declares all fail the load.

### `label` and `description`

Each field is either static text or a function.

```lua
d.action("open-terminal", {
    media = { "album", "movie" },
    label = function(media)
        return media == "album" and "Open Album Terminal" or "Open Movie Terminal"
    end,
    run = function(ctx) ... end,
})
```

- A static value must be a non-empty string.
- A function receives the media type and must return a non-empty string.
- The engine calls a function once per declared media type, at configuration
  load.
- A function that raises an error, returns `nil`, or returns an empty string
  fails the load. The message names the action, the field and the media type.

The canonical name stands in when no label is declared.

## The action map

A client reads the declared actions as one map, keyed by canonical name.

A generic action keeps a flat pair:

```json
{ "label": "Open folder", "description": "Open the entity folder" }
```

A scoped action carries one pair per media type:

```json
{
  "label": "open_terminal",
  "media": {
    "album": { "label": "Open Album Terminal" },
    "movie": { "label": "Open Movie Terminal" }
  }
}
```

The top-level `label` of a scoped action is the canonical name. Its top-level
`description` is absent.

## The run context

`run` receives one table.

| Field | Value |
| --- | --- |
| `lock` | the parsed lock file, or `nil` when the run has no target |
| `media` | the resolved media type, or `nil` when the run has no target |
| `options` | the trailing arguments, as a list of strings |
| `isatty` | `true` when the caller has a terminal on standard input |

`lock` is the whole file, so the entity sits under its media type:

```lua
d.action("open_album", {
    media = "album",
    label = "Open album",
    run = function(ctx)
        local dir = ctx.lock.album.location.path
        d.system({ "alacritty" }, { cwd = dir, detach = true })
    end,
})
```

A targetless run has `lock = nil` and `media = nil`. A generic action runs
targetless when it is called with no directory, or with a directory that holds
no indexed entity.

## How a target is resolved

One request carries a name, a list of directories, an optional media type and
the options.

1. An explicit media type wins. A scoped action rejects a media type outside its
   scope before it resolves any target.
2. Without an explicit type, a directory with exactly one indexed media type
   gives that type and its lock.
3. Several indexed types at one directory are ambiguous, and the error asks for
   an explicit media type.
4. A directory with no indexed entity runs a generic action targetless. A
   scoped action reports the directory as unindexed or outside its scope.

A generic action called with no directory at all runs once, targetless. A
scoped action called with no directory is an error.

The request body and its status codes are documented in `../web/x.md`.

## Running a batch

- The daemon runs a whole batch of targets on one VM. `init.lua` is not
  evaluated again for each target.
- A failing target does not stop the rest. The caller gets one result per
  target, in request order.
- `datamile x` needs a running daemon that serves the same configuration. The
  daemon resolves the targets, then the CLI runs `run` in its own process, so
  an interactive action keeps the caller's terminal and working directory.

## Validation

| Check | When |
| --- | --- |
| the name is a non-empty string | declaration |
| the canonical name is unique | declaration |
| `run` is a function | declaration |
| `media` has the right shape | configuration load |
| a declared media type exists | configuration load |
| `label` and `description` have the right type | configuration load |
| a presentation function returns text | configuration load |

A declaration error stops `init.lua`. A load error stops the whole
configuration.
