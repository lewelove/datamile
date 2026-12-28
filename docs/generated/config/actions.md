# `d.action`

```lua
d.action("play", {
    run = function(ctx) ... end,
})
```

One named operation. A client calls it with `POST /api/x`, and the CLI calls it
with `datamile x`. Datamile ships no action of its own: every action is declared
by the configuration.

## The name

The name must match `[a-z0-9_]+` and must contain at least one non-digit. An
all-digit name is refused. A name outside this rule, such as `Open-Terminal` or
`open.terminal`, fails the load.

A name is unique. A second declaration with the same name fails the load.

`d.action` stores the name as written, and the daemon looks it up with the same
spelling. `datamile x` replaces `-` with `_` before lookup, so
`datamile x open-terminal` runs `open_terminal`.

## The body

| Field | Default | Meaning |
| --- | --- | --- |
| `run` | required | The function the action runs. |

A body without a `run` function fails the load. A field outside `run` fails the
load. Display text belongs to a Preset whose `action` names this Action.

## The run context

`run` receives one table.

| Field | Value |
| --- | --- |
| `targets` | Every target, in request order. Empty for a targetless run. |
| `options` | The trailing arguments, as a list of strings. |
| `isatty` | `true` when a CLI caller has a terminal on standard input; `false` for `/api/x`. |

`run` is called once per request, with every target in one context. A batch
does not call `run` once per target.

A daemon Action runs with the canonical configuration directory as its
execution working directory. A CLI `datamile x` Action uses the CLI process
working directory.

### One target

Each entry in `ctx.targets` is one table.

| Field | Value |
| --- | --- |
| `media` | The Media type of the entity. |
| `id` | The Entity id. |
| `steps` | The optional steps inside the Entity. It is `nil` when the request omitted it, and an empty list when the request sent `[]`. |
| `lock` | The whole Lock envelope table, `{ [media] = EntityLock }`. |
| `value` | `d.get(lock[media], steps)`. |

Every target in one Entity shares one `lock` table. An omitted `steps` and
`steps: []` give the whole Entity object as `value`. A non-empty `steps` gives
the value at that path, or `nil` when the path does not land.

```lua
d.action("open_terminal", {
    run = function(ctx)
        for _, target in ipairs(ctx.targets) do
            local dir = target.value.location.path
            d.system({ "alacritty" }, { cwd = dir, detach = true })
        end
    end,
})
```

## Snapshot

`GET /api/init` and the socket `INIT` frame carry one sorted array of declared
Action names:

```json
{
  "actions": ["play", "queue"]
}
```

An action Preset carries the display text and names the Action:

```lua
d.preset({ "action", "play" }, {
    label = "Play",
    description = "Replace the queue with the chosen tracks",
    action = "play",
})
```

The client shows the Preset label and description and calls the Action by its
`action` field value.

## Playback Actions

Playback changes are ordinary Actions. They call `d.mpd` from the Action VM.
`d.mpd.session()` returns the current tagged Session, including the `disabled`
and `unavailable` states. Every other call goes to the active MPD service. A
disabled service raises `<function>: MPD is disabled`; an enabled service
before its first sample raises `<function>: MPD connection is down`. An Action
uses
`pcall` or checks `session.state` when it handles either case. The full
function set is in [mpd.md](mpd.md).

The web app calls nine Action names when the snapshot declares them:
`play_album`, `play_disc`, `play_track`, `queue_album`, `queue_disc`,
`toggle_pause`, `next`, `previous`, and `jump`. Album and disc Actions receive
one whole album target. The `play_track` Action receives one clicked track
target from a drawer row double-click. Disc Actions receive the track
`info.discnumber` value as a string in `options[0]`. The other Actions receive no targets, and `jump` receives the
queue item id in `options[0]`. The web playback contract is in
[../web/playback.md](../web/playback.md).

## Validation

| Check | When |
| --- | --- |
| the name matches `[a-z0-9_]+` and is not all digits | declaration |
| the name is unique | declaration |
| `run` is a function | declaration |
| no field other than `run` is present | declaration |

A declaration error stops `init.lua`.
